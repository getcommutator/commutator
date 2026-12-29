//! What a phone's connection goes through: the OS leaves it a socket that is
//! dead without saying so, or dials fail for a while. Coming back to the app
//! must recover in seconds, as a relaunch would. The real server and engine,
//! with a proxy in front of the phone that can freeze or refuse connections.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use commutator_client::events::NullListener;
use commutator_client::{Client, ClientConfig, ConnectivityState, Credentials, SyncPhase};
use commutator_engine::account::Account;
use commutator_engine::{Engine, EngineConfig, HarnessId};
use commutator_server::{App, Config, Kind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    start.elapsed()
}

/// A TCP proxy to the server. Direct pairing (`/preview/ws`) never passes, so
/// the phone stays on the relay.
#[derive(Default)]
struct Proxy {
    /// Bumped to freeze every connection made so far: open, and silent.
    frozen_before: AtomicUsize,
    made: AtomicUsize,
    /// Of those, the relay's sockets to the engine (signaling keeps trying
    /// `/preview/ws` on its own clock).
    relays: AtomicUsize,
    refusing: AtomicBool,
    open: Mutex<JoinSet<()>>,
}

impl Proxy {
    async fn serve(self: Arc<Self>, listener: TcpListener, server: std::net::SocketAddr) {
        loop {
            let (phone, _) = listener.accept().await.unwrap();
            if self.refusing.load(Ordering::SeqCst) {
                continue;
            }
            let id = self.made.fetch_add(1, Ordering::SeqCst);
            let proxy = self.clone();
            self.open.lock().unwrap().spawn(async move {
                let _ = proxy.carry(id, phone, server).await;
            });
        }
    }

    async fn carry(&self, id: usize, mut phone: TcpStream, server: std::net::SocketAddr) -> std::io::Result<()> {
        let mut upstream = TcpStream::connect(server).await?;
        let (mut from_phone, mut from_server) = ([0u8; 16384], [0u8; 16384]);
        loop {
            let (n, up) = tokio::select! {
                n = phone.read(&mut from_phone) => (n?, true),
                n = upstream.read(&mut from_server) => (n?, false),
            };
            if self.frozen_before.load(Ordering::SeqCst) > id {
                std::future::pending::<()>().await;
            }
            if n == 0 || up && from_phone[..n].starts_with(b"GET /preview/ws") {
                return Ok(());
            }
            if up {
                if from_phone[..n].starts_with(b"GET /device/") {
                    self.relays.fetch_add(1, Ordering::SeqCst);
                }
                upstream.write_all(&from_phone[..n]).await?;
            } else {
                phone.write_all(&from_server[..n]).await?;
            }
        }
    }

    fn freeze(&self) {
        self.frozen_before.store(self.made.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    /// Every connection ends, and no new one gets through.
    fn cut(&self) {
        self.refusing.store(true, Ordering::SeqCst);
        self.open.lock().unwrap().abort_all();
    }
}

#[test]
fn coming_back_to_the_app_recovers_a_dead_connection_in_seconds() {
    let server_dir = tempfile::tempdir().unwrap();
    let engine_dir = tempfile::tempdir().unwrap();
    let client_dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let app = App::open(
        Config {
            public_url: "http://unused".into(),
            google_client_id: "unused".into(),
            google_client_secret: "unused".into(),
            ice_servers: Vec::new(),
            apple: None,
        },
        &server_dir.path().join("db"),
    )
    .unwrap();
    let proxy = Arc::new(Proxy::default());
    let (server_url, phone_url) = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = listener.local_addr().unwrap();
        tokio::spawn(axum::serve(listener, commutator_server::router(app.clone())).into_future());
        let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let phone = front.local_addr().unwrap();
        tokio::spawn(proxy.clone().serve(front, server));
        (format!("http://{server}"), format!("http://{phone}"))
    });
    let me = app.upsert_user("sub-me", "me@example.com", None).unwrap();
    let machine = commutator_engine::device_id(engine_dir.path()).unwrap();
    let (_, machine_token) = app
        .create_device(&me, "laptop", Kind::Machine, Some(&machine))
        .unwrap();
    let (phone, phone_token) = app.create_device(&me, "phone", Kind::Client, None).unwrap();
    Account {
        server_url,
        token: machine_token,
        device_id: machine.clone(),
        email: "me@example.com".into(),
        name: None,
        picture: None,
    }
    .save(engine_dir.path())
    .unwrap();
    let engine = rt.spawn(
        Engine::new(EngineConfig {
            data_dir: engine_dir.path().to_path_buf(),
            ipc_port: port,
            default_harness: HarnessId::Mock,
        })
        .run(),
    );

    let mut config = ClientConfig::new(client_dir.path());
    config.device_id = phone;
    let client = Client::new(
        config,
        Credentials::Remote {
            server_url: phone_url,
            token: phone_token,
            host_device_id: machine.clone(),
        },
        Arc::new(NullListener),
    )
    .unwrap();
    let current = || {
        let c = client.connectivity();
        c.state == ConnectivityState::Connected && c.sync == SyncPhase::Current
    };
    wait_for("the engine's device", Duration::from_secs(40), || {
        client.workspace().devices.iter().any(|d| d.id == machine && d.online) && current()
    });

    // A connection that still works is kept.
    let relays = proxy.relays.load(Ordering::SeqCst);
    assert!(relays > 0, "the phone is on the relay");
    client.on_foreground();
    std::thread::sleep(Duration::from_secs(2));
    assert!(current(), "{:?}", client.connectivity());
    assert_eq!(proxy.relays.load(Ordering::SeqCst), relays, "a healthy connection isn't dialed again");

    // Suspended: the socket is open and silent. The title says so while it's
    // found out, and a new connection takes over (silence alone: 20-25 s).
    proxy.freeze();
    client.on_foreground();
    wait_for("the title to say it's updating", Duration::from_secs(3), || {
        client.connectivity().sync == SyncPhase::Updating
    });
    let took = wait_for("a fresh connection", Duration::from_secs(12), current);
    println!("recovered from a silent socket in {took:?}");

    // No way through for a while: dials fail until they're held back for
    // seconds. With the way back, returning to the app dials at once.
    proxy.cut();
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(client.connectivity().sync, SyncPhase::Connecting);
    proxy.refusing.store(false, Ordering::SeqCst);
    client.on_foreground();
    let took = wait_for("a dial right away", Duration::from_secs(3), current);
    println!("recovered from failed dials in {took:?}");

    client.shutdown();
    engine.abort();
    rt.shutdown_timeout(Duration::from_secs(1));
}
