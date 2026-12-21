//! Minimal error log written to a file.
//!
//! The binary is built with `#![windows_subsystem = "windows"]`, so there is
//! no console and `eprintln!` output is lost. Errors that would otherwise
//! vanish are appended here as plain-text lines, one event per line:
//!
//! ```text
//! 1796211563 UI failed to start: ...
//! ```
//!
//! The default location is `%APPDATA%\RustSteam\ruststeam.log`, next to the
//! settings file. Logging is best-effort: if the file cannot be created or
//! written, the failure is silently dropped — a broken log must never break
//! the app. No new dependencies: timestamps are Unix seconds, because
//! converting them to local time would need a Windows API binding.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Name of the log file inside the RustSteam data directory.
const LOG_FILE_NAME: &str = "ruststeam.log";

/// Builds the log file path from an `APPDATA`-style directory.
pub fn log_path_in(appdata: &Path) -> PathBuf {
    appdata.join("RustSteam").join(LOG_FILE_NAME)
}

/// Default log file location: `%APPDATA%\RustSteam\ruststeam.log`.
///
/// `None` when `APPDATA` is not set; the app then simply does not log.
pub fn default_log_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").filter(|value| !value.is_empty())?;
    Some(log_path_in(Path::new(&appdata)))
}

/// Formats one log line: `<unix seconds> <message>` followed by a newline.
///
/// Newlines and carriage returns inside `message` are replaced with spaces so
/// one event always stays exactly one line.
pub fn format_line(now_unix: u64, message: &str) -> String {
    format!("{} {}\n", now_unix, message.replace(['\n', '\r'], " "))
}

/// Appends one formatted line to the log file at `path`, creating parent
/// directories as needed.
///
/// `now_unix` is passed in so the output stays deterministic in tests.
pub fn append(path: &Path, now_unix: u64, message: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(format_line(now_unix, message).as_bytes())
}

/// Appends `message` to the default log file, timestamped with the current
/// Unix time.
///
/// Best-effort: a missing `APPDATA`, an unwritable file or any other failure
/// is silently ignored, because logging must never break the app.
pub fn log_error(message: &str) {
    let Some(path) = default_log_path() else {
        return;
    };
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_secs())
        .unwrap_or(0);
    let _ = append(&path, now_unix, message);
}

#[cfg(test)]
mod tests {
    use super::{append, format_line, log_path_in};
    use std::fs;
    use std::path::Path;

    #[test]
    fn formats_one_line_with_timestamp() {
        assert_eq!(
            format_line(1_796_211_563, "Steam installation not found"),
            "1796211563 Steam installation not found\n"
        );
    }

    #[test]
    fn newlines_inside_message_stay_inside_one_line() {
        // Every newline character becomes one space, so `\r\n` yields two
        // spaces; the point is that the event stays on a single line.
        assert_eq!(
            format_line(7, "line1\nline2\r\nline3"),
            "7 line1 line2  line3\n"
        );
    }

    #[test]
    fn log_path_points_into_the_ruststeam_directory() {
        assert_eq!(
            log_path_in(Path::new(r"C:\Users\test\AppData\Roaming")),
            Path::new(r"C:\Users\test\AppData\Roaming\RustSteam\ruststeam.log")
        );
    }

    #[test]
    fn append_creates_parents_and_keeps_every_line() {
        let root = std::env::temp_dir().join("ruststeam-log-append");
        let _ = fs::remove_dir_all(&root);
        let path = root.join("nested").join("ruststeam.log");

        append(&path, 100, "first").unwrap();
        append(&path, 200, "second").unwrap();

        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content, "100 first\n200 second\n");

        let _ = fs::remove_dir_all(&root);
    }
}
