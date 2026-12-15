//! A guest link's browser, met directly (the engine's `GuestRtc`): it offers
//! one DataChannel through the guest relay, this answers, and the channel
//! then carries the JSON-RPC text the relay would, end to end encrypted and
//! past the server. Each text goes as pieces of at most [`PIECE`] bytes, the
//! first byte of each saying whether more follow (`+`) or it is the last
//! (`.`): browsers and this stack disagree on the largest message.
use crate::peer::{GATHER_BUDGET, setting_engine};
use anyhow::Context;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent},
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
        RTCIceCandidateType, RTCIceGatheringState, RTCIceServer, RTCPeerConnectionIceEvent,
        RTCPeerConnectionState, RTCSessionDescription,
    },
};

pub const PIECE: usize = 16 * 1024;
/// The longest text a guest sends (the relay's own cap).
const MAX_TEXT: usize = 64 * 1024;
/// Direct guests this engine holds at once (the relay takes 8 per machine).
const MAX_PEERS: usize = 8;
/// How long an answered offer waits for its channel.
const OPEN_BUDGET: Duration = Duration::from_secs(30);
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// The channel's texts, whole: what the guest sent, and what to send it.
/// Dropping `outgoing` closes the connection.
pub struct GuestChannel {
    pub incoming: mpsc::Receiver<String>,
    pub outgoing: mpsc::Sender<String>,
}

/// Answers a browser's offer (all its candidates in it). The answer carries
/// ours, so the browser needs nothing trickled.
pub async fn answer(offer: &str) -> anyhow::Result<(String, GuestChannel)> {
    // ponytail: public STUN, as the devices' default; TURN from the
    // signaling server when guests need it.
    let stun = RTCIceServer {
        urls: vec!["stun:stun.l.google.com:19302".into(), "stun:stun1.l.google.com:19302".into()],
        ..Default::default()
    };
    answer_on(offer, vec!["0.0.0.0:0".to_owned()], vec![stun]).await
}

async fn answer_on(
    offer: &str,
    udp_addrs: Vec<String>,
    ice_servers: Vec<RTCIceServer>,
) -> anyhow::Result<(String, GuestChannel)> {
    anyhow::ensure!(offer.len() <= 64 * 1024, "offer too large");
    let slot = Slot::take().context("too many direct guests")?;
    let (gathered_tx, mut gathered) = watch::channel(false);
    let (channel_tx, channel_rx) = oneshot::channel();
    let stop = CancellationToken::new();
    let handler = Arc::new(Handler {
        gathered: gathered_tx,
        channel: Mutex::new(Some(channel_tx)),
        stop: stop.clone(),
    });
    let pc: Arc<dyn PeerConnection> = Arc::new(
        PeerConnectionBuilder::new()
            .with_runtime(crate::runtime::runtime())
            .with_setting_engine(setting_engine())
            .with_configuration(RTCConfigurationBuilder::new().with_ice_servers(ice_servers).build())
            .with_handler(handler)
            .with_udp_addrs(udp_addrs)
            .with_data_channel_send_buffer_limit(256 * 1024)
            .with_sctp_receive_buffer_size(512 * 1024)
            .build()
            .await?,
    );
    let described = async {
        pc.set_remote_description(RTCSessionDescription::offer(offer.to_owned())?).await?;
        let answer = pc.create_answer(None).await?;
        pc.set_local_description(answer).await?;
        let _ = tokio::time::timeout(GATHER_BUDGET, gathered.wait_for(|done| *done)).await;
        let sdp = pc.local_description().await.context("no local description")?.sdp;
        anyhow::ensure!(sdp.contains("a=candidate:"), "no connection candidates");
        Ok(sdp)
    }
    .await;
    let sdp = match described {
        Ok(sdp) => sdp,
        Err(error) => {
            let _ = pc.close().await;
            return Err(error);
        }
    };
    let (in_tx, incoming) = mpsc::channel(256);
    let (outgoing, out_rx) = mpsc::channel(256);
    tokio::spawn(run(pc, channel_rx, stop, in_tx, out_rx, slot));
    Ok((sdp, GuestChannel { incoming, outgoing }))
}

async fn run(
    pc: Arc<dyn PeerConnection>,
    channel: oneshot::Receiver<Arc<dyn DataChannel>>,
    stop: CancellationToken,
    in_tx: mpsc::Sender<String>,
    mut out_rx: mpsc::Receiver<String>,
    _slot: Slot,
) {
    let channel = tokio::select! {
        _ = stop.cancelled() => None,
        _ = tokio::time::sleep(OPEN_BUDGET) => None,
        channel = channel => channel.ok(),
    };
    if let Some(channel) = channel {
        let reader = async {
            let mut text = String::new();
            while let Some(event) = channel.poll().await {
                match event {
                    DataChannelEvent::OnMessage(message) => {
                        let Ok(piece) = std::str::from_utf8(&message.data) else { return };
                        let Some(last) = joined(&mut text, piece) else { return };
                        if last && in_tx.send(std::mem::take(&mut text)).await.is_err() {
                            return;
                        }
                    }
                    DataChannelEvent::OnClose => return,
                    _ => {}
                }
            }
        };
        let writer = async {
            while let Some(text) = out_rx.recv().await {
                for piece in pieces(&text) {
                    if channel.send_text(&piece).await.is_err() {
                        return;
                    }
                }
            }
        };
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = reader => {}
            _ = writer => {}
        }
        let _ = channel.close().await;
    }
    let _ = pc.close().await;
}

/// `text` split into marked pieces of at most [`PIECE`] bytes of it, on
/// character boundaries.
fn pieces(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let mut end = rest.len().min(PIECE);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (head, tail) = rest.split_at(end);
        out.push(format!("{}{head}", if tail.is_empty() { '.' } else { '+' }));
        if tail.is_empty() {
            return out;
        }
        rest = tail;
    }
}

/// Adds a piece to `text`: whether it was the last, or `None` for a piece
/// that isn't one or a text over [`MAX_TEXT`].
fn joined(text: &mut String, piece: &str) -> Option<bool> {
    let last = match piece.as_bytes().first()? {
        b'.' => true,
        b'+' => false,
        _ => return None,
    };
    let body = &piece[1..];
    if text.len() + body.len() > MAX_TEXT {
        return None;
    }
    text.push_str(body);
    Some(last)
}

struct Slot;
impl Slot {
    fn take() -> Option<Self> {
        OPEN.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_PEERS).then_some(n + 1))
            .ok()
            .map(|_| Slot)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Handler {
    gathered: watch::Sender<bool>,
    channel: Mutex<Option<oneshot::Sender<Arc<dyn DataChannel>>>>,
    stop: CancellationToken,
}
#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.gathered.send_replace(true);
        }
    }
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if event.candidate.typ == RTCIceCandidateType::Srflx {
            self.gathered.send_replace(true);
        }
    }
    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        if matches!(
            state,
            RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed | RTCPeerConnectionState::Disconnected
        ) {
            self.stop.cancel();
        }
    }
    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        // One channel per guest connection; another is closed.
        match self.channel.lock().unwrap().take() {
            Some(first) => {
                let _ = first.send(channel);
            }
            None => {
                tokio::spawn(async move {
                    let _ = channel.close().await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_comes_back_whole_from_its_pieces() {
        let text = "ж".repeat(PIECE) + "end";
        let pieces = pieces(&text);
        assert_eq!(pieces.len(), 3, "two bytes a letter: two full pieces and the rest");
        let mut whole = String::new();
        let ends: Vec<bool> = pieces.iter().map(|p| joined(&mut whole, p).unwrap()).collect();
        assert_eq!(ends, [false, false, true]);
        assert_eq!(whole, text);
        assert_eq!(super::pieces(""), ["."]);
        assert_eq!(joined(&mut String::new(), "x"), None, "unmarked");
        assert_eq!(joined(&mut "a".repeat(MAX_TEXT), ".b"), None, "too long");
    }

    struct Browser(watch::Sender<bool>);
    #[async_trait::async_trait]
    impl PeerConnectionEventHandler for Browser {
        async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
            if state == RTCIceGatheringState::Complete {
                self.0.send_replace(true);
            }
        }
    }

    /// The browser's side, played by this stack over loopback: an offer
    /// with its candidates, the answer, then a long text each way.
    #[tokio::test]
    async fn a_guest_offer_opens_a_channel_that_carries_whole_texts() {
        let (gathered_tx, mut gathered) = watch::channel(false);
        let browser: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_runtime(crate::runtime::runtime())
                .with_configuration(RTCConfigurationBuilder::new().build())
                .with_handler(Arc::new(Browser(gathered_tx)))
                .with_udp_addrs(vec!["127.0.0.1:0".to_owned()])
                .build()
                .await
                .unwrap(),
        );
        let channel = browser.create_data_channel("commutator-guest", None).await.unwrap();
        let offer = browser.create_offer(None).await.unwrap();
        browser.set_local_description(offer).await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), gathered.wait_for(|done| *done)).await;
        let offer = browser.local_description().await.unwrap().sdp;
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            let (sdp, mut guest) = answer_on(&offer, vec!["127.0.0.1:0".to_owned()], Vec::new()).await.unwrap();
            browser.set_remote_description(RTCSessionDescription::answer(sdp).unwrap()).await.unwrap();
            while !matches!(channel.poll().await, Some(DataChannelEvent::OnOpen)) {}
            let long = "й".repeat(20_000);
            for piece in pieces(&long) {
                channel.send_text(&piece).await.unwrap();
            }
            assert_eq!(guest.incoming.recv().await.unwrap(), long);
            guest.outgoing.send(long.clone()).await.unwrap();
            let mut text = String::new();
            loop {
                if let Some(DataChannelEvent::OnMessage(message)) = channel.poll().await {
                    if joined(&mut text, std::str::from_utf8(&message.data).unwrap()).unwrap() {
                        break;
                    }
                }
            }
            assert_eq!(text, long);
        })
        .await;
        let _ = browser.close().await;
        result.expect("the channel never carried the texts");
    }
}
