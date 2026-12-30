#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
const CLIPBOARD_CMD_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(target_os = "linux")]
const CLIPBOARD_POLL_STEP: Duration = Duration::from_millis(10);

#[cfg(target_os = "linux")]
static LINUX_CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

#[cfg(not(target_os = "linux"))]
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|e| format!("Failed to open system clipboard: {e}"))?;
    clipboard
        .set_text(text.to_owned())
        .map_err(|e| format!("Failed to write to system clipboard: {e}"))
}

#[cfg(target_os = "linux")]
pub(crate) fn try_copy_via_command(program: &str, args: &[&str], text: &str) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn {program}: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(text.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Failed writing to {program} stdin: {e}"));
        }
    }

    let deadline = Instant::now() + CLIPBOARD_CMD_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(format!("{program} exited with status {status}"));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} timed out"));
                }
                thread::sleep(CLIPBOARD_POLL_STEP);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Failed waiting for {program}: {e}"));
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn has_nonempty_env(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
pub fn copy_text(text: &str) -> Result<(), String> {
    if has_nonempty_env("WAYLAND_DISPLAY") && try_copy_via_command("wl-copy", &[], text).is_ok() {
        return Ok(());
    }

    if has_nonempty_env("DISPLAY") {
        if try_copy_via_command("xclip", &["-selection", "clipboard"], text).is_ok() {
            return Ok(());
        }
        if try_copy_via_command("xsel", &["--clipboard", "--input"], text).is_ok() {
            return Ok(());
        }
    }

    let lock = LINUX_CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if guard.is_none() {
        if let Ok(cb) = arboard::Clipboard::new() {
            *guard = Some(cb);
        }
    }
    if let Some(cb) = guard.as_mut() {
        if cb.set_text(text.to_owned()).is_ok() {
            return Ok(());
        }
    }

    Err(
        "Could not access system clipboard; please select and copy the URL directly from the text box."
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::try_copy_via_command;

    #[test]
    #[cfg(target_os = "linux")]
    fn try_copy_via_command_handles_missing_binary_and_piped_stdin() {
        let missing = try_copy_via_command("definitely-nonexistent-clipboard-bin-xyz", &[], "hi");
        assert!(missing.is_err());

        let ok = try_copy_via_command("cat", &[], "http://127.0.0.1:8080/overlay");
        assert!(ok.is_ok());
    }
}
