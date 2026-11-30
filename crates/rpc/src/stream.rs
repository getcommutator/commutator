//! RPC over one ordered byte stream: a direct link's stream between two of
//! the account's devices, the same envelopes the relay carries without the
//! server in between. Frames are `u32 len ‖ payload` (big-endian), each
//! payload [packed](crate::binary) both ways: both ends are new.

use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::{RpcClient, RpcService, binary, serve_connection};

/// The engine's RPC as a direct link's stream service. (Not `engine-rpc`:
/// engines that served that name read no window and would cut the link.)
pub const SERVICE: &str = "commutator-rpc";
/// The window a client asks for (`commutator_preview::mux::windowed`): the
/// default 64 KiB caps a stream at 64 KiB per round trip, under 1 MB/s on
/// a cellular RTT.
pub const WINDOW: usize = 4 << 20;
/// A runaway frame ends the stream; a long chat's transcript fits.
const MAX_FRAME: usize = 512 << 20;

/// A client over `io`. It closes when the stream ends.
pub fn client<S>(io: S) -> RpcClient
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (out_tx, out_rx) = mpsc::channel::<String>(256);
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    tokio::spawn(pump(io, out_rx, in_tx));
    RpcClient::new(out_tx, in_rx)
}

/// Serve `service` over `io` until the stream ends.
pub fn serve<S>(service: Arc<dyn RpcService>, io: S)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (out_tx, out_rx) = mpsc::channel::<String>(256);
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    tokio::spawn(serve_connection(service, out_tx, in_rx));
    tokio::spawn(pump(io, out_rx, in_tx));
}

async fn pump<S>(io: S, mut outgoing: mpsc::Receiver<String>, incoming: mpsc::Sender<String>)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut read, mut write) = tokio::io::split(io);
    let writing = async {
        while let Some(text) = outgoing.recv().await {
            let payload = binary::pack(text);
            write.write_u32(payload.len() as u32).await?;
            write.write_all(&payload).await?;
        }
        write.shutdown().await
    };
    let reading = async {
        loop {
            let len = read.read_u32().await? as usize;
            if len > MAX_FRAME {
                return Err(std::io::Error::other("rpc frame too large"));
            }
            let mut payload = vec![0; len];
            read.read_exact(&mut payload).await?;
            let text = binary::unpack(payload).map_err(std::io::Error::other)?;
            if incoming.send(text).await.is_err() {
                return Ok(());
            }
        }
    };
    // Either side ending ends both: the client's calls fail Closed, the
    // server's dispatch loop stops.
    tokio::select! {
        _ = writing => {}
        _ = reading => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RpcError, RpcReply};

    struct Image;

    #[async_trait::async_trait]
    impl RpcService for Image {
        async fn handle(&self, _: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(serde_json::json!({ "data": params["data"], "done": true })))
        }
    }

    #[tokio::test]
    async fn calls_round_trip_with_binary_data_both_ways() {
        use base64::Engine as _;
        let (a, b) = tokio::io::duplex(4096);
        serve(Arc::new(Image), b);
        let client = client(a);
        let data = base64::engine::general_purpose::STANDARD.encode(vec![7u8; 100_000]);
        let reply = client
            .call("ReadImage", serde_json::json!({ "data": data }))
            .await
            .unwrap();
        assert_eq!(reply["data"], data);
        assert_eq!(reply["done"], true);
    }
}
