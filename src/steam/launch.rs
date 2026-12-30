//! Dispatch Steam protocol requests through the registered Windows handler.
//! User-selected standalone executables use the separate local launcher.

use std::fmt;

/// The URL scheme Steam registers to run a game.
const STEAM_RUN_SCHEME: &str = "steam://run/";

/// What went wrong while launching a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// The app id cannot be launched through the protocol.
    InvalidAppId(u32),
    /// The current process cannot update the existing Steam user key.
    RegistryDenied,
    /// The OS could not dispatch the launch request.
    Open(String),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::InvalidAppId(id) => write!(f, "недопустимый app id: {id}"),
            LaunchError::RegistryDenied => f.write_str(
                "Нет доступа к записи в реестр Steam. Откройте Steam отдельно и запустите игру из его библиотеки.",
            ),
            LaunchError::Open(err) => write!(f, "не удалось открыть ссылку Steam: {err}"),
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
pub fn launch_with<F>(app_id: u32, open: F) -> Result<(), LaunchError>
where
    F: FnMut(&str) -> std::io::Result<()>,
{
    checked_run(app_id, || Ok(()), open)
}

// A missing key (e.g. first launch) is inconclusive. Only block an explicit
// denial. Never repair permissions, create a key or launch an elevated helper.
fn checked_run(
    app_id: u32,
    access: impl FnOnce() -> std::io::Result<()>,
    open: impl FnOnce(&str) -> std::io::Result<()>,
) -> Result<(), LaunchError> {
    let url = run_url(app_id)?;
    if access().is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) {
        return Err(LaunchError::RegistryDenied);
    }
    open(&url).map_err(|e| LaunchError::Open(e.to_string()))
}

/// Check access from this process before handing a Steam URL to Windows.
/// A successful hand-off is not evidence that a game actually started.
#[cfg(windows)]
pub fn launch(app_id: u32) -> Result<(), LaunchError> {
    checked_run(
        app_id,
        || {
            winreg::HKCU
                .open_subkey_with_flags(r"Software\Valve\Steam", winreg::enums::KEY_SET_VALUE)
                .map(drop)
        },
        open_url,
    )
}

/// Open the game's library page so the user can update without launching.
#[cfg(windows)]
pub fn open_game_details(app_id: u32) -> Result<(), LaunchError> {
    open_steam_url(&details_url(app_id)?).map_err(|err| LaunchError::Open(err.to_string()))
}

/// Open the download manager once. The user controls the queue in Steam.
#[cfg(windows)]
pub fn open_downloads() -> Result<(), LaunchError> {
    open_downloads_with(open_steam_url)
}

fn open_downloads_with(open: impl FnOnce(&str) -> std::io::Result<()>) -> Result<(), LaunchError> {
    open("steam://open/downloads").map_err(|err| LaunchError::Open(err.to_string()))
}

fn details_url(app_id: u32) -> Result<String, LaunchError> {
    if app_id == 0 {
        return Err(LaunchError::InvalidAppId(app_id));
    }
    Ok(format!("steam://nav/games/details/{app_id}"))
}

/// Start RustSteam with the Friends panel open.
pub const CHAT_MODE: &str = "--friends";

// Opening an existing key with KEY_SET_VALUE checks permissions without
// writing anything. Never repair ACLs or request elevated execution here.
#[cfg(any(windows, test))]
fn dispatch_steam_url_with(
    url: &str,
    access: impl FnOnce() -> std::io::Result<()>,
    open: impl FnOnce(&str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match access() {
        Ok(()) => {}
        // Steam may not have created its user key yet.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Запуск ограничен Windows. Откройте установленный RustSteam через Пуск, а не из папки разработки.",
            ));
        }
        Err(err) => return Err(err),
    }
    open(url)
}

#[cfg(windows)]
fn open_steam_url(url: &str) -> std::io::Result<()> {
    dispatch_steam_url_with(
        url,
        || {
            winreg::HKCU
                .open_subkey_with_flags(r"Software\Valve\Steam", winreg::enums::KEY_SET_VALUE)
                .map(drop)
        },
        open_url,
    )
}

// Only fixed URLs and numeric app IDs may reach the shell.
#[cfg(windows)]
pub(super) fn open_url(url: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new("cmd.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/d", "/c", "start", "", url])
        .status()?;
    // Wait for the short-lived URL dispatcher on the worker, never the game.
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "Windows не приняла ссылку. Проверьте установку Steam.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{launch, launch_with, run_url, LaunchError};

    #[test]
    fn denied_registry_access_never_hands_off_to_steam() {
        let mut seen = Vec::new();
        let url = "steam://run/361420";
        let result = super::dispatch_steam_url_with(
            url,
            || Err(std::io::ErrorKind::PermissionDenied.into()),
            |url| {
                seen.push(url.to_owned());
                Ok(())
            },
        );
        assert!(
            seen.is_empty(),
            "restricted process dispatched a Steam request: {seen:?}"
        );
        let error = result.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn allowed_or_missing_registry_dispatches_once() {
        for access in [Ok(()), Err(std::io::ErrorKind::NotFound.into())] {
            let mut seen = Vec::new();
            super::dispatch_steam_url_with(
                "steam://run/361420",
                || access,
                |url| {
                    seen.push(url.to_owned());
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen, ["steam://run/361420"]);
        }
    }

    #[test]
    fn allowed_registry_preserves_dispatcher_errors() {
        let error = super::dispatch_steam_url_with(
            "steam://open/downloads",
            || Ok(()),
            |_| Err(std::io::Error::other("handler failed")),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "handler failed");
    }

    #[test]
    fn bulk_update_only_navigates_to_downloads() {
        let mut seen = Vec::new();
        super::open_downloads_with(|url| {
            seen.push(url.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["steam://open/downloads"]);
        assert_eq!(
            super::open_downloads_with(|_| Err(std::io::Error::other("no handler"))),
            Err(LaunchError::Open("no handler".into()))
        );
    }

    #[test]
    fn update_opens_the_selected_game_without_running_it() {
        assert_eq!(
            super::details_url(440).unwrap(),
            "steam://nav/games/details/440"
        );
        assert_eq!(super::details_url(0), Err(LaunchError::InvalidAppId(0)));
    }

    #[test]
    fn astroneer_registry_denial_stops_before_dispatch() {
        let denied = super::checked_run(
            361420,
            || Err(std::io::ErrorKind::PermissionDenied.into()),
            |_| panic!("must not dispatch from a restricted process"),
        );
        assert_eq!(denied, Err(LaunchError::RegistryDenied));
        assert!(denied.unwrap_err().to_string().contains("реестр Steam"));
    }

    #[test]
    fn astroneer_handoff_is_once_and_never_assumes_the_game_started() {
        use std::io::ErrorKind;
        for probe in [Ok(()), Err(ErrorKind::NotFound.into())] {
            let mut requests = Vec::new();
            super::checked_run(
                361420,
                || probe,
                |url| {
                    requests.push(url.to_owned());
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(requests, ["steam://run/361420"]);
        }
        let failure = super::checked_run(361420, || Ok(()), |_| Err(ErrorKind::NotFound.into()));
        assert!(matches!(failure, Err(LaunchError::Open(_))));
        assert_eq!(
            super::checked_run(0, || panic!(), |_| panic!()),
            Err(LaunchError::InvalidAppId(0))
        );
    }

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
