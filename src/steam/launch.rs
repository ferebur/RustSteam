//! Launching installed games through the official `steam://` protocol.
//!
//! Steam registers the `steam://run/<app_id>` URL scheme; handing that URL
//! to the OS default handler is the only supported way to start a game from
//! a third-party client.

use std::fmt;

/// The URL scheme Steam registers to run a game.
const STEAM_RUN_SCHEME: &str = "steam://run/";

/// What went wrong while launching a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// The app id cannot be launched through the protocol.
    InvalidAppId(u32),
    /// The OS could not dispatch the launch request.
    Open(String),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::InvalidAppId(id) => write!(f, "недопустимый app id: {id}"),
            LaunchError::Open(err) => write!(f, "не удалось открыть ссылку запуска: {err}"),
        }
    }
}

impl std::error::Error for LaunchError {}

/// Builds the `steam://run/<app_id>` URL of a game.
///
/// App id `0` is reserved and rejected.
pub fn run_url(app_id: u32) -> Result<String, LaunchError> {
    if app_id == 0 {
        return Err(LaunchError::InvalidAppId(app_id));
    }
    Ok(format!("{STEAM_RUN_SCHEME}{app_id}"))
}

/// Launches a game, dispatching its URL through `open`.
///
/// `open` is injected so the wiring can be tested without touching the OS;
/// [`launch`] plugs in the real Windows handler.
pub fn launch_with<F>(app_id: u32, mut open: F) -> Result<(), LaunchError>
where
    F: FnMut(&str) -> std::io::Result<()>,
{
    let url = run_url(app_id)?;
    open(&url).map_err(|err| LaunchError::Open(err.to_string()))
}

/// Launches a game through the handler registered for the `steam://` scheme.
///
/// The request is fire-and-forget: it returns as soon as the OS accepted the
/// URL, not when Steam finishes anything. If no handler is registered the
/// error surfaces only later, from Steam's own dialog.
#[cfg(windows)]
pub fn launch(app_id: u32) -> Result<(), LaunchError> {
    launch_with(app_id, |url| {
        // `start` with an empty title hands the URL to the default handler
        // (protocol dispatch via ShellExecute) and returns immediately, so
        // the UI thread is never blocked. The URL contains only `steam://`
        // and decimal digits, which are safe for the shell.
        std::process::Command::new("cmd")
            .args(["/c", "start", ""])
            .arg(url)
            .spawn()
            .map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::{launch, launch_with, run_url, LaunchError};

    #[test]
    fn builds_run_url() {
        assert_eq!(run_url(440).unwrap(), "steam://run/440");
        assert_eq!(run_url(730).unwrap(), "steam://run/730");
        assert_eq!(run_url(0), Err(LaunchError::InvalidAppId(0)));
    }

    #[test]
    fn launch_with_forwards_url_and_errors() {
        let mut seen = Vec::new();
        let ok = launch_with(440, |url| {
            seen.push(url.to_string());
            Ok(())
        });
        assert_eq!(ok, Ok(()));
        assert_eq!(seen, vec!["steam://run/440".to_string()]);

        // An invalid app id never reaches the opener.
        seen.clear();
        let invalid = launch_with(0, |url| {
            seen.push(url.to_string());
            Ok(())
        });
        assert_eq!(invalid, Err(LaunchError::InvalidAppId(0)));
        assert!(seen.is_empty());

        // A failing opener is reported as LaunchError::Open.
        let failed = launch_with(440, |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no handler",
            ))
        });
        assert_eq!(failed, Err(LaunchError::Open("no handler".to_string())));
    }

    #[cfg(windows)]
    #[test]
    fn launch_rejects_invalid_app_id() {
        // App id 0 must fail before any process is spawned.
        assert_eq!(launch(0), Err(LaunchError::InvalidAppId(0)));
    }
}
