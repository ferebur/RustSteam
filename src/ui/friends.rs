//! On-demand friends list, using only documented read-only Steam endpoints.
//! Secrets are transient inputs; they are never part of argv, logs, files or URLs.
use super::{AppWindow, FriendRow};
use slint::{ComponentHandle, Model, ModelRc, SharedPixelBuffer, VecModel};
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const WORKER: &str = include_str!("friends_http.ps1");
const INPUT: &str = "Введи 17 цифр SteamID64 и 32 шестнадцатеричных символа личного ключа.";
const FAILURE: &str = "Не удалось получить ответ Steam. Проверь подключение и попробуй позже.";
const UNLOADED: &str = "Профиль ещё не загружен";
type Result<T> = std::result::Result<T, &'static str>;

fn valid_id(n: &str) -> bool {
    n.len() == 17
        && n.bytes().all(|b| b.is_ascii_digit())
        && n.parse::<u64>()
            .is_ok_and(|id| (76561197960265728..=76561202255233023).contains(&id))
}
fn valid_key(k: &str) -> bool {
    k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())
}
fn message(code: Option<i32>) -> &'static str {
    match code {
        Some(11) => {
            "Steam отказал в доступе (401). Список может быть приватным или ключ недействителен."
        }
        Some(12) => "Steam отклонил запрос (403). Проверь личный ключ и право доступа.",
        Some(13) => "Steam ограничил число запросов (429). Попробуй позже.",
        Some(14) => INPUT,
        _ => FAILURE,
    }
}
#[cfg(windows)]
fn worker_command(script: &str) -> Result<Command> {
    use std::os::windows::process::CommandExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(out: *mut u16, len: u32) -> u32;
    }
    let mut buf = [0u16; 512];
    // SAFETY: the OS receives a writable buffer and its real capacity.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(FAILURE);
    }
    let exe = std::path::PathBuf::from(String::from_utf16(&buf[..n]).map_err(|_| FAILURE)?)
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000).args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ]);
    Ok(cmd)
}
#[cfg(not(windows))]
fn worker_command(_script: &str) -> Result<Command> {
    Err(FAILURE)
}
fn transport(script: &str, input: &str) -> Result<String> {
    let mut child = worker_command(script)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILURE)?;
    let written = child
        .stdin
        .take()
        .ok_or(FAILURE)?
        .write_all(input.as_bytes());
    let out = child.wait_with_output().map_err(|_| FAILURE)?;
    if !out.status.success() {
        return Err(message(out.status.code()));
    }
    written.map_err(|_| FAILURE)?;
    if out.stdout.len() > 2_097_152 {
        return Err(FAILURE);
    }
    String::from_utf8(out.stdout).map_err(|_| FAILURE)
}
fn list_ids(text: &str) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in text.lines() {
        if !valid_id(id) || ids.len() >= 10000 {
            return Err(FAILURE);
        }
        if seen.insert(id) {
            ids.push(id.to_owned())
        }
    }
    Ok(ids)
}
fn hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| {
            let d = |x: u8| (x as char).to_digit(16).map(|v| v as u8);
            Some(d(p[0])? * 16 + d(p[1])?)
        })
        .collect()
}
struct Profile {
    name: String,
    state: &'static str,
    image: Option<image::RgbaImage>,
}
fn parse_profile(text: &str) -> Result<Profile> {
    if text.trim_end() == "PRIVATE" {
        return Ok(Profile {
            name: String::new(),
            state: "Профиль закрыт",
            image: None,
        });
    }
    let mut fields = text.trim_end_matches(['\r', '\n']).split('|');
    if fields.next() != Some("P") {
        return Err(FAILURE);
    }
    let name = fields
        .next()
        .filter(|s| s.len() <= 1024)
        .and_then(hex)
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or(FAILURE)?;
    let state = match fields.next() {
        Some("online") => "В сети",
        Some("offline") => "Не в сети",
        Some("in-game") => "В игре",
        Some("busy") => "Занят",
        Some("away" | "snooze") => "Отошёл",
        Some("looking to play") => "Ищет игру",
        Some("looking to trade") => "Ищет обмен",
        _ => "Статус недоступен",
    };
    let bytes = fields
        .next()
        .filter(|s| s.len() <= 131072)
        .and_then(hex)
        .ok_or(FAILURE)?;
    if fields.next().is_some() {
        return Err(FAILURE);
    }
    let image = if bytes.is_empty() {
        None
    } else {
        let dims =
            image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Jpeg)
                .into_dimensions();
        if matches!(dims, Ok((1..=184, 1..=184))) {
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                .ok()
                .map(|i| i.into_rgba8())
        } else {
            None
        }
    };
    Ok(Profile { name, state, image })
}
type Fetch = dyn Fn(&str) -> Result<String> + Send + Sync;
pub(super) fn wire(app: &AppWindow) {
    let script = format!("{}\nInvoke-FriendsTask", WORKER);
    wire_with(app, Arc::new(move |input| transport(&script, input)));
}
pub(super) fn wire_with(app: &AppWindow, fetch: Arc<Fetch>) {
    let generation = Arc::new(AtomicU64::new(0));
    let weak = app.as_weak();
    let state = generation.clone();
    let request = fetch.clone();
    app.on_load_friends(move |id, key| {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_friends_enabled() || !app.get_friends_open() || app.get_friends_loading() {
            return;
        }
        app.set_friend_rows(ModelRc::default());
        let id = id.trim();
        let key = key.trim();
        if !valid_id(id) || !valid_key(key) {
            app.set_friends_feedback(INPUT.into());
            return;
        }
        let input = format!("LIST\n{id}\n{key}\n");
        app.set_friends_loading(true);
        app.set_friends_feedback("Запрашиваю список у Steam…".into());
        let rev = state.fetch_add(1, Ordering::Relaxed) + 1;
        let weak = app.as_weak();
        let guard = state.clone();
        let fetch = request.clone();
        std::thread::spawn(move || {
            let result = fetch(&input).and_then(|s| list_ids(&s));
            let _ = weak.upgrade_in_event_loop(move |app| {
                if guard.load(Ordering::Relaxed) != rev
                    || !app.get_friends_enabled()
                    || !app.get_friends_open()
                {
                    return;
                }
                app.set_friends_loading(false);
                match result {
                    Ok(ids) => {
                        app.set_friends_feedback(if ids.is_empty() {
                            "Список друзей пуст.".into()
                        } else {
                            format!("Друзей: {}", ids.len()).into()
                        });
                        let rows: Vec<_> = ids
                            .into_iter()
                            .map(|id| FriendRow {
                                id: id.into(),
                                status: UNLOADED.into(),
                                ..Default::default()
                            })
                            .collect();
                        app.set_friend_rows(Rc::new(VecModel::from(rows)).into());
                    }
                    Err(err) => app.set_friends_feedback(err.into()),
                }
            });
        });
    });
    let weak = app.as_weak();
    let state = generation.clone();
    app.on_friend_profile(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let id = id.as_str();
        if app.get_friends_loading()
            || !app.get_friends_enabled()
            || !app.get_friends_open()
            || !valid_id(id)
        {
            return;
        }
        let rows = app.get_friend_rows();
        let Some(index) = rows.iter().position(|row| row.id == id) else {
            return;
        };
        let input = format!("PROFILE\n{id}\n");
        let id = id.to_owned();
        app.set_friends_loading(true);
        app.set_friends_feedback("Загружаю открытый профиль Steam…".into());
        let rev = state.fetch_add(1, Ordering::Relaxed) + 1;
        let guard = state.clone();
        let weak = app.as_weak();
        let fetch = fetch.clone();
        std::thread::spawn(move || {
            let result = fetch(&input).and_then(|s| parse_profile(&s));
            let _ = weak.upgrade_in_event_loop(move |app| {
                if guard.load(Ordering::Relaxed) != rev
                    || !app.get_friends_enabled()
                    || !app.get_friends_open()
                {
                    return;
                }
                app.set_friends_loading(false);
                let rows = app.get_friend_rows();
                let Some(mut row) = rows.row_data(index) else {
                    return;
                };
                if row.id.as_str() != id {
                    return;
                }
                match result {
                    Ok(p) => {
                        row.name = p.name.into();
                        row.status = p.state.into();
                        row.has_portrait = p.image.is_some();
                        row.portrait = p
                            .image
                            .map(|i| {
                                slint::Image::from_rgba8(
                                    SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                        i.as_raw(),
                                        i.width(),
                                        i.height(),
                                    ),
                                )
                            })
                            .unwrap_or_default();
                        rows.set_row_data(index, row);
                        app.set_friends_feedback(format!("Друзей: {}", rows.row_count()).into());
                    }
                    Err(err) => {
                        row.status = "Профиль недоступен".into();
                        rows.set_row_data(index, row);
                        app.set_friends_feedback(err.into())
                    }
                }
            });
        });
    });
    let weak = app.as_weak();
    app.on_forget_friends(move || {
        generation.fetch_add(1, Ordering::Relaxed);
        if let Some(app) = weak.upgrade() {
            app.set_friends_loading(false);
            app.set_friends_feedback("".into());
            app.set_friend_rows(ModelRc::default())
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protocol_and_input_are_restricted() {
        let id = "76561197960265742";
        assert!(valid_id(id));
        assert!(!valid_id("99999999999999999"));
        assert!(!valid_id("7656119796026574?"));
        assert!(!valid_key("secret"));
        assert!(valid_key(&"a".repeat(32)));
        assert_eq!(list_ids(&format!("{id}\r\n{id}\r\n")).unwrap(), [id]);
        assert!(list_ids("oops").is_err());
        assert_eq!(parse_profile("P|54657374|online|").unwrap().name, "Test");
        assert_eq!(parse_profile("PRIVATE").unwrap().state, "Профиль закрыт");
        assert!(parse_profile("<html>").is_err());
        assert_ne!(message(Some(11)), message(Some(13)));
    }
    #[cfg(windows)]
    #[test]
    fn actual_windows_worker_decodes_only_fixtures() {
        let script = format!(
            r#"{WORKER}
$doc='{{"friendslist":{{"friends":[{{"steamid":"76561197960265742","relationship":"friend"}},{{"steamid":"76561197960265742","relationship":"friend"}}]}}}}'
Convert-FriendList ([Text.Encoding]::UTF8.GetBytes($doc))
$xml='<profile><steamID64>76561197960265742</steamID64><privacyState>public</privacyState><steamID><![CDATA[Fixture]]></steamID><onlineState>online</onlineState></profile>'
Write-Profile ([Text.Encoding]::UTF8.GetBytes($xml)) '76561197960265742'
if ((Test-AvatarUri 'https://avatars.steamstatic.com.evil.test/a.jpg') -or (Test-AvatarUri 'http://avatars.steamstatic.com/a.jpg')) {{exit 90}}
if (-not (Test-AvatarUri ('https://avatars.steamstatic.com/' + ('a' * 40) + '.jpg'))) {{exit 91}}
"#
        );
        let got = transport(&script, "").unwrap();
        let lines: Vec<_> = got.lines().collect();
        assert_eq!(lines.first(), Some(&"76561197960265742"));
        assert_eq!(lines.len(), 2);
        assert_eq!(parse_profile(lines[1]).unwrap().name, "Fixture");
    }
}
