//! Detection of the game Steam itself reports as running.
//!
//! [`running_app_id`] reads the `RunningAppID` DWORD that Steam keeps under
//! `HKCU\Software\Valve\Steam`. It is a one-shot read, no polling, no
//! background work: 0 or a missing key means "nothing is running". This is
//! Steam's own answer to "what is running", so no process snapshot or
//! executable-path matching is needed.

/// The app id of the game Steam currently reports as running.
///
/// Reads the `RunningAppID` DWORD from `HKCU\Software\Valve\Steam`, which
/// Steam writes itself. One-shot read: no polling, no background work.
/// `None` means nothing is running — the key or value is missing, the value
/// is 0, or the platform is not Windows.
pub fn running_app_id() -> Option<u32> {
    #[cfg(windows)]
    {
        registry_running_app_id()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Turns the raw `RunningAppID` DWORD into an app id.
///
/// Steam writes 0 when no game is running, so 0 means "nothing running" and
/// maps to `None`; any other value is the app id.
fn parse_running_app_id(raw: u32) -> Option<u32> {
    (raw != 0).then_some(raw)
}

/// Reads `RunningAppID` from the Steam registry key. Any registry problem
/// (missing key, missing value, access denied) simply means "nothing is
/// running".
#[cfg(windows)]
fn registry_running_app_id() -> Option<u32> {
    let key = winreg::HKCU.open_subkey(r"Software\Valve\Steam").ok()?;
    let raw: u32 = key.get_value("RunningAppID").ok()?;
    parse_running_app_id(raw)
}

#[cfg(test)]
mod tests {
    use super::parse_running_app_id;

    #[test]
    fn running_app_id_zero_means_not_running() {
        assert_eq!(parse_running_app_id(0), None);
    }

    #[test]
    fn running_app_id_nonzero_is_the_app_id() {
        assert_eq!(parse_running_app_id(570), Some(570));
    }
}
