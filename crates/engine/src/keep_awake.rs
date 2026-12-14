//! "Keep this device awake while agents work" (Settings → Devices, this
//! device's [`crate::keep_running::BackgroundSettings`], on by default):
//! while an agent's turn runs here, or its background work lives on after
//! the turn, the machine doesn't go to sleep on its own. The display still
//! sleeps, and closing a laptop's lid still sleeps it.
//!
//! Held by a child process the OS knows as a sleep inhibitor, as T3 Code
//! does: `caffeinate -i` on macOS, `systemd-inhibit` on Linux, and
//! `SetThreadExecutionState` in PowerShell on Windows. Each also watches the
//! engine's pid, so a crashed engine never leaves the machine awake.

use std::path::PathBuf;
use std::time::Duration;

use tokio::process::{Child, Command};

/// How often the setting and background work are looked at again (a turn
/// starting or ending is seen at once).
const RECHECK: Duration = Duration::from_secs(30);

/// The inhibitor for this OS, holding until the engine `pid` exits.
fn inhibitor(pid: u32) -> Option<Command> {
    #[cfg(target_os = "macos")]
    let command = {
        let mut command = Command::new("/usr/bin/caffeinate");
        command.args(["-i", "-w", &pid.to_string()]);
        command
    };
    #[cfg(target_os = "linux")]
    let command = {
        let mut command = Command::new("systemd-inhibit");
        command.args([
            "--what=sleep",
            "--who=Commutator",
            "--why=Agents are working",
            "--mode=block",
            "tail",
            &format!("--pid={pid}"),
            "-f",
            "/dev/null",
        ]);
        command
    };
    #[cfg(windows)]
    let command = {
        // ES_CONTINUOUS | ES_SYSTEM_REQUIRED, held by this thread until it ends.
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$t = Add-Type -Name Power -Namespace Commutator -PassThru -MemberDefinition '[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint f);'; [void]$t::SetThreadExecutionState([uint32]2147483649); Wait-Process -Id {pid}"
            ),
        ]);
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    return None;
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    {
        let mut command = command;
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        // Its own group, so releasing it ends what it started too
        // (systemd-inhibit's `tail`).
        #[cfg(unix)]
        command.process_group(0);
        // No console window flashing up.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        Some(command)
    }
}

fn hold() -> std::io::Result<Child> {
    inhibitor(std::process::id())
        .ok_or_else(|| std::io::Error::other("no sleep inhibitor on this OS"))?
        .spawn()
}

fn release(mut child: Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: a plain signal to the group the inhibitor leads.
        unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
    }
    let _ = child.start_kill();
}

/// Hold the inhibitor while `working()` and the setting say so, for as long
/// as this runs (aborting it drops, and so kills, the inhibitor). A device
/// whose inhibitor won't start (no `systemd-inhibit` on a minimal server)
/// says so once and tries again only after the work ends.
pub async fn hold_while_working(
    data_dir: PathBuf,
    mut changed: tokio::sync::watch::Receiver<Vec<commutator_proto::Session>>,
    working: impl Fn() -> bool,
) {
    let mut held: Option<Child> = None;
    let mut gave_up = false;
    let mut tick = tokio::time::interval(RECHECK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let want = working() && crate::keep_running::load(&data_dir).keep_awake_while_working;
        if let Some(child) = held.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            tracing::warn!(%status, "keep-awake: the sleep inhibitor ended on its own");
            held = None;
            gave_up = true;
        }
        if want && held.is_none() && !gave_up {
            match hold() {
                Ok(child) => {
                    tracing::info!("keep-awake: agents are working, holding off sleep");
                    held = Some(child);
                }
                Err(error) => {
                    tracing::warn!(%error, "keep-awake: couldn't hold off sleep");
                    gave_up = true;
                }
            }
        }
        if !want {
            gave_up = false;
            if let Some(child) = held.take() {
                tracing::info!("keep-awake: no agent is working, sleep allowed again");
                release(child);
            }
        }
        tokio::select! {
            result = changed.changed() => if result.is_err() { break },
            _ = tick.tick() => {}
        }
    }
    if let Some(child) = held.take() {
        release(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Holds while work runs, lets go when it ends, and not at all when
    /// the setting is off.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn the_inhibitor_lives_exactly_as_long_as_the_work() {
        if cfg!(target_os = "linux")
            && std::process::Command::new("systemd-inhibit").arg("--version").output().is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let working = Arc::new(AtomicBool::new(true));
        let (tx, rx) = tokio::sync::watch::channel(Vec::new());
        let task = {
            let (dir, working) = (dir.path().to_path_buf(), working.clone());
            tokio::spawn(hold_while_working(dir, rx, move || working.load(Ordering::SeqCst)))
        };
        let holding = || async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            inhibitors()
        };
        assert_eq!(holding().await, 1, "held while working");
        working.store(false, Ordering::SeqCst);
        tx.send_replace(Vec::new());
        assert_eq!(holding().await, 0, "released when the work ended");
        crate::keep_running::save(
            dir.path(),
            &crate::keep_running::BackgroundSettings {
                keep_awake_while_working: false,
                ..Default::default()
            },
        )
        .unwrap();
        working.store(true, Ordering::SeqCst);
        tx.send_replace(Vec::new());
        assert_eq!(holding().await, 0, "never held with the setting off");
        task.abort();
    }

    /// This process's inhibitors (children watching its pid).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn inhibitors() -> usize {
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("pgrep")
            .args(["-P", &pid])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|child| {
                std::process::Command::new("ps")
                    .args(["-o", "command=", "-p", child])
                    .output()
                    .is_ok_and(|o| {
                        let command = String::from_utf8_lossy(&o.stdout);
                        (command.contains("caffeinate") || command.contains("systemd-inhibit"))
                            && command.contains(&pid)
                    })
            })
            .count()
    }

    #[cfg(target_os = "linux")]
    fn which(name: &str) -> Option<()> {
        std::process::Command::new("sh")
            .args(["-c", &format!("command -v {name}")])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|_| ())
    }
}
