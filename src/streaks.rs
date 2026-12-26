//! Consecutive local play dates confirmed by Steam, independent of launch requests.
use crate::steam::manifest::InstalledGame;
use std::{collections::BTreeMap, fs, io, path::Path, sync::Mutex};

type History = BTreeMap<u32, (u32, u32)>;

/// Only visible streaks are needed by the UI.
pub type Streaks = BTreeMap<u32, u32>;

fn record(history: &mut History, id: u32, day: u32) {
    let (last, count) = history.entry(id).or_default();
    if day > *last {
        *count = if day - *last == 1 { *count + 1 } else { 1 };
        *last = day;
    }
}

fn update(
    history: &mut History,
    games: &[InstalledGame],
    running: Option<u32>,
    now: u64,
) -> io::Result<Streaks> {
    let today = local_day(now).ok_or_else(|| io::Error::other("invalid local date"))?;
    for game in games {
        // A launch older than yesterday cannot sustain an active streak.
        if let Some(time) = game
            .last_played
            .filter(|&t| t > 0 && t <= now && now - t < 3 * 86400)
        {
            if let Some(day) = local_day(time).filter(|d| d.abs_diff(today) <= 1 && *d <= today) {
                record(history, game.app_id, day);
            }
        }
        if running == Some(game.app_id) {
            record(history, game.app_id, today);
        }
    }
    history.retain(|_, (last, _)| *last <= today && today - *last <= 1);
    Ok(history
        .iter()
        .filter_map(|(&id, &(_, count))| (count >= 3).then_some((id, count)))
        .collect())
}

/// Serialize overlapping scans, replacing the file only when a date changes.
pub fn refresh(
    path: &Path,
    games: &[InstalledGame],
    running: Option<u32>,
    now: u64,
) -> io::Result<Streaks> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if now == 0 {
        return Err(io::Error::other("system clock unavailable"));
    }
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut history = History::new();
    for line in data.lines() {
        let mut fields = line.split_whitespace().map(str::parse::<u32>);
        if let (Some(Ok(id)), Some(Ok(day)), Some(Ok(count)), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        {
            if count > 0 && count <= day {
                history.insert(id, (day, count));
            }
        }
    }
    let active = update(&mut history, games, running, now)?;
    let mut out = String::new();
    for (id, (day, count)) in history {
        out.push_str(&format!("{id} {day} {count}\n"));
    }
    if out != data {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_added_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, out)?;
        fs::rename(tmp, path)?;
    }
    Ok(active)
}

// Rust's standard library has no local calendar conversion. Use Windows' time
// zone rules for each timestamp, including dates on opposite sides of DST.
#[cfg(windows)]
fn local_day(unix: u64) -> Option<u32> {
    type FileTime = [u32; 2];
    type SystemTime = [u16; 8];
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(file: *const FileTime, utc: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            zone: *const std::ffi::c_void,
            utc: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
        fn SystemTimeToFileTime(local: *const SystemTime, file: *mut FileTime) -> i32;
    }
    let ticks = unix.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let input = [ticks as u32, (ticks >> 32) as u32];
    let mut utc = [0; 8];
    let mut local = [0; 8];
    let mut output = [0; 2];
    // SAFETY: FILETIME is two DWORDs and SYSTEMTIME eight WORDs. Buffers
    // are distinct and valid throughout each call. Null selects the system zone.
    unsafe {
        if FileTimeToSystemTime(&input, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut output) == 0
        {
            return None;
        }
    }
    Some(((u64::from(output[1]) << 32 | u64::from(output[0])) / 864_000_000_000) as u32)
}

#[cfg(not(windows))]
fn local_day(unix: u64) -> Option<u32> {
    (unix / 86_400).try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_distinct_days_and_expires_after_a_missed_day() {
        let path =
            std::env::temp_dir().join(format!("ruststeam-streak-{}.txt", std::process::id()));
        let start = 1_735_732_800;
        let mut game = InstalledGame {
            app_id: 5,
            name: String::new(),
            install_dir: String::new(),
            size_on_disk: 0,
            last_played: None,
            library: Default::default(),
            bytes_to_download: 0,
            state_flags: 4,
            last_updated: 0,
        };
        let scan = |g: &InstalledGame, day, running| {
            refresh(
                &path,
                std::slice::from_ref(g),
                running,
                start + day * 86400u64,
            )
            .unwrap()
        };
        game.last_played = Some(start);
        assert!(scan(&game, 0u64, None).is_empty());
        assert!(scan(&game, 0, None).is_empty());
        assert!(scan(&game, 1, Some(5)).is_empty());
        game.last_played = Some(start + 2 * 86400);
        assert_eq!(scan(&game, 2, None)[&5], 3);
        assert_eq!(scan(&game, 3, None)[&5], 3);
        assert!(scan(&game, 4, None).is_empty());
        assert!(scan(&game, 4, Some(5)).is_empty());
        fs::remove_file(path).unwrap();
    }
}
