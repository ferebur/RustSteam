//! A close request is bound to one previously observed game and window.
//! No process search is used to infer Steam's running status. An ambiguous
//! window, a reused PID, an inaccessible process or a changed AppID fails shut.

use super::manifest::InstalledGame;
use std::path::{Path, PathBuf};

const UNAVAILABLE: &str = "Не удалось проверить окно игры. Выйдите через меню самой игры.";
const CHANGED: &str = "Игра или её окно изменились. Повторите запрос.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameProcess {
    source: Source,
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Local(u32),
    Steam(u32),
}

#[derive(Debug)]
pub struct GameWindow {
    identity: String,
    pub executable: String,
}

impl GameProcess {
    /// Capture the actual child PID and original path, independent of later
    /// edits to the shortcut or a game's direct launch preferences.
    pub fn local(pid: u32, exe: &str) -> Self {
        Self {
            source: Source::Local(pid),
            path: PathBuf::from(exe),
        }
    }

    /// Only consider a specific manifest that Steam itself identifies as live.
    pub fn steam(game: &InstalledGame, running: Option<u32>) -> Result<Self, &'static str> {
        if game.app_id == 0
            || running != Some(game.app_id)
            || !game.library.is_absolute()
            || game.install_dir.contains(':')
            || game.install_dir.split(['/', '\\']).any(|part| {
                part.is_empty() || part.ends_with(['.', ' ']) || part.chars().any(char::is_control)
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            source: Source::Steam(game.app_id),
            path: game
                .library
                .join("steamapps/common")
                .join(&game.install_dir),
        })
    }

    /// Resolve one visible main window before asking the user to confirm.
    pub fn window(&self) -> Result<GameWindow, &'static str> {
        let response = self.query(None)?;
        let mut lines = response.lines();
        let identity = lines.next().ok_or(UNAVAILABLE)?;
        let executable = lines.next().ok_or(UNAVAILABLE)?;
        if identity.split(':').count() != 3
            || !identity
                .split(':')
                .all(|part| part.parse::<u64>().is_ok_and(|v| v > 0))
            || executable.is_empty()
            || Path::new(executable).file_name() != Some(executable.as_ref())
            || executable.chars().any(char::is_control)
            || lines.next().is_some()
        {
            return Err(UNAVAILABLE);
        }
        Ok(GameWindow {
            identity: identity.to_owned(),
            executable: executable.to_owned(),
        })
    }

    /// Acknowledges a request only. The game may still ask to save or decline.
    pub fn request_exit(&self, window: &GameWindow) -> Result<(), &'static str> {
        self.query(Some(&window.identity)).map(drop)
    }

    #[cfg(windows)]
    fn query(&self, expected: Option<&str>) -> Result<String, &'static str> {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        let (source, id) = match self.source {
            Source::Steam(id) if super::processes::running_app_id() == Some(id) => ("steam", id),
            Source::Local(pid) if pid != 0 && pid != std::process::id() => ("local", pid),
            _ => return Err(CHANGED),
        };
        let path = self.path.to_str().ok_or(UNAVAILABLE)?;
        if !self.path.is_absolute() || path.chars().any(char::is_control) {
            return Err(UNAVAILABLE);
        }
        // Only run the fixed program on explicit exit. The path is data on
        // stdin and is never part of the command line or evaluated as code.
        let powershell = super::system32()
            .map_err(|_| UNAVAILABLE)?
            .join(r"WindowsPowerShell\v1.0\powershell.exe");
        let mut child = Command::new(powershell)
            .creation_flags(0x0800_0000)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("game_window.ps1"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let input = format!("{source}\n{id}\n{path}\n{}\n", expected.unwrap_or(""));
        let result = child
            .stdin
            .take()
            .ok_or(UNAVAILABLE)?
            .write_all(input.as_bytes());
        let output = child.wait_with_output().map_err(|_| UNAVAILABLE)?;
        result.map_err(|_| UNAVAILABLE)?;
        match output.status.code() {
            Some(0) => String::from_utf8(output.stdout).map_err(|_| UNAVAILABLE),
            Some(10) => Err("Не найдено главное окно игры. Выйдите через меню самой игры."),
            Some(11) => Err("У игры несколько окон. Выберите выход в меню самой игры."),
            Some(12) => Err(CHANGED),
            Some(13) => Err("Окно не принимает запрос. Проверьте диалоги в игре."),
            _ => Err(UNAVAILABLE),
        }
    }

    #[cfg(not(windows))]
    fn query(&self, _expected: Option<&str>) -> Result<String, &'static str> {
        Err(UNAVAILABLE)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn steam_exit_requires_current_game_and_safe_installation() {
        let mut game = InstalledGame {
            app_id: 42,
            library: PathBuf::from(r"D:\Games"),
            install_dir: "Example".into(),
            name: "Example".into(),
            state_flags: 4,
            size_on_disk: 0,
            bytes_to_download: 0,
            last_updated: 0,
            last_played: None,
        };
        assert!(GameProcess::steam(&game, None).is_err());
        assert!(GameProcess::steam(&game, Some(7)).is_err());
        assert!(GameProcess::steam(&game, Some(42)).is_ok());
        for invalid in [
            "", ".", "..", "A/..", r"..\App", r"C:\", "/A", "A/./B", "X\nY",
        ] {
            game.install_dir = invalid.into();
            assert!(GameProcess::steam(&game, Some(42)).is_err());
        }
    }

    #[test]
    fn invalid_local_process_never_reaches_window_dispatch() {
        for pid in [0, std::process::id()] {
            assert!(GameProcess::local(pid, r"C:\Game.exe").window().is_err());
        }
        for bad in ["Game.exe", "C:\\X\nY.exe"] {
            assert!(GameProcess::local(42, bad).window().is_err());
        }
    }

    #[test]
    #[ignore = "opens and gracefully closes a disposable WinForms window on Windows"]
    fn graceful_exit_of_test_window_checks_path_and_identity() {
        use std::io::{BufRead, BufReader};
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let exe = crate::steam::system32()
            .unwrap()
            .join(r"WindowsPowerShell\v1.0\powershell.exe");
        // The timer also closes the fixture if an assertion fails.
        let script = r#"
            Add-Type -AssemblyName System.Windows.Forms
            $form = [Windows.Forms.Form]::new()
            $form.Text = 'RustSteam close test'
            $form.StartPosition = 'Manual'
            $form.Location = [Drawing.Point]::new(-9000,-9000)
            $form.Add_Shown({[Console]::WriteLine('ready')})
            $timer = [Windows.Forms.Timer]::new()
            $timer.Interval = 12000
            $timer.Add_Tick({$form.Tag = 'expired'; $form.Close()})
            $timer.Start()
            [Windows.Forms.Application]::Run($form)
            if ($form.Tag -eq 'expired') { exit 14 }
        "#;
        let mut child = Command::new(&exe)
            .creation_flags(0x0800_0000)
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let target = GameProcess::local(child.id(), exe.to_str().unwrap());
        let stale = GameProcess::local(child.id(), r"C:\Other\powershell.exe");
        assert!(stale.window().is_err());
        let window = target.window().unwrap();
        assert!(window.executable.eq_ignore_ascii_case("powershell.exe"));
        assert_eq!(target.query(Some("1:2:3")), Err(CHANGED));
        assert!(child.try_wait().unwrap().is_none());
        target.request_exit(&window).unwrap();
        assert!(child.wait().unwrap().success());
    }
}
