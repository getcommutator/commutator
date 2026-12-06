//! The site's desktop screenshot: the real app on the demo workspace, rendered to a PNG.
//!
//!   cargo run -p commutator-client --example seed_desktop_demo -- /tmp/cdemo
//!   COMMUTATOR_CAPTURE_WINDOW=/tmp/shot.png COMMUTATOR_CAPTURE_SIZE=1200x800 \
//!     COMMUTATOR_OPEN_CHAT=chat-veil \
//!     cargo run -p commutator-ui --features appshots-fixture --example site-shot -- /tmp/cdemo
//!
//! The capture has no traffic lights (they're native); the site's copy has them drawn in at
//! (14, 14) pt. Set `"holidayTree": false` in ui-settings.json in December.

fn main() {
    let dir = std::env::args().nth(1).expect("usage: site-shot <demo data dir>");
    // Embed the engine: the background one re-runs this binary, which has no
    // engine mode, so each "engine" opened another window that started another.
    // SAFETY: set before any thread starts.
    unsafe { std::env::set_var("COMMUTATOR_EMBED_ENGINE", "1") };
    commutator_ui::run_app(commutator_ui::UiConfig {
        data_dir: dir.into(),
        ipc_port: 27799,
        default_harness: commutator_proto::HarnessId::ClaudeCode,
        initial_url: None,
    });
}
