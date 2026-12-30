//! Upcoming updates from the public Steam announcement feed. All I/O in
//! this module must run on a worker. Nothing here starts the Steam client.
mod api;
mod classify;
mod date;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

pub use date::{checked_at, Date};

const INTERVAL: u64 = 6 * 60 * 60;
const CACHE_LIMIT: u64 = 2 * 1024 * 1024;

struct Post {
    gid: u64,
    title: String,
    body: String,
    published: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    gid: u64,
    pub article: u64,
    pub title: String,
    pub published: u64,
    pub date: Option<Date>,
}

#[derive(Default)]
struct Feed {
    checked: u64,
    updates: Vec<Update>,
}

type Cache = BTreeMap<u32, Feed>;

pub struct Snapshot {
    pub rows: Vec<(u32, Update, u64)>,
    pub last_check: Option<u64>,
    pub failed: usize,
    pub cache_error: bool,
    pub next_check_secs: u64,
}

impl Snapshot {
    fn from_cache(cache: &Cache, now: u64, failed: usize) -> Self {
        let today = Date::utc(now);
        let mut rows = Vec::new();
        let mut next = INTERVAL;
        let mut last = None;
        for (&id, feed) in cache {
            let elapsed = now.saturating_sub(feed.checked);
            if elapsed < INTERVAL {
                next = next.min(INTERVAL - elapsed);
            }
            last = Some(feed.checked.max(last.unwrap_or(0)));
            rows.extend(
                feed.updates
                    .iter()
                    .filter(|item| classify::relevant(item, now, today))
                    .map(|item| (id, item.clone(), feed.checked)),
            );
        }
        rows.sort_by_key(|(_, item, _)| {
            (
                item.date.is_none(),
                item.date,
                std::cmp::Reverse(item.published),
            )
        });
        Self {
            rows,
            last_check: last,
            failed,
            cache_error: false,
            next_check_secs: next,
        }
    }
}

fn decode(text: &str, now: u64) -> Option<Cache> {
    let mut cache = Cache::new();
    let mut lines = text.lines();
    if lines.next()? != "RustSteam-news-1" {
        return None;
    }
    for line in lines {
        let mut parts = line.split('\t');
        let id = parts.next()?.parse::<u32>().ok()?;
        let checked = parts.next()?.parse::<u64>().ok()?;
        if id == 0 || checked == 0 || checked > now {
            return None;
        }
        let entry = cache.entry(id).or_insert_with(|| Feed {
            checked,
            updates: Vec::new(),
        });
        if entry.checked != checked {
            return None;
        }
        if let Some(gid) = parts.next() {
            let gid = gid.parse().ok()?;
            let article = parts.next()?.parse().ok()?;
            let published = parts.next()?.parse().ok()?;
            let date = match parts.next()? {
                "-" => None,
                text => Some(Date::numeric(text)?),
            };
            let title = parts.next()?;
            if gid == 0
                || article == 0
                || published == 0
                || published > checked
                || title.is_empty()
                || title.len() > 1024
                || title.chars().any(char::is_control)
                || parts.next().is_some()
            {
                return None;
            }
            entry.updates.push(Update {
                gid,
                article,
                published,
                date,
                title: title.to_owned(),
            });
        }
    }
    Some(cache)
}

fn read_cache(path: &Path, now: u64) -> io::Result<Cache> {
    let mut text = String::new();
    fs::File::open(path)?
        .take(CACHE_LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > CACHE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    decode(&text, now).ok_or(io::ErrorKind::InvalidData.into())
}

fn save_cache(path: &Path, cache: &Cache) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = String::from("RustSteam-news-1\n");
    for (id, feed) in cache {
        let checked = feed.checked;
        if feed.updates.is_empty() {
            text.push_str(&format!("{id}\t{checked}\n"));
        }
        for item in &feed.updates {
            let date = item.date.map_or_else(|| "-".to_owned(), |d| d.to_string());
            text.push_str(&format!(
                "{id}\t{checked}\t{}\t{}\t{}\t{date}\t{}\n",
                item.gid, item.article, item.published, item.title
            ));
        }
    }
    if text.len() as u64 > CACHE_LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let temp = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let write = file.write_all(text.as_bytes());
    drop(file);
    let result = write.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// Deliver cached results before I/O on a cold network. One request at a time
/// bounds the load even for large libraries. Empty feeds also have a TTL.
pub fn check(
    path: &Path,
    apps: &[u32],
    now: u64,
    manual: bool,
    cached: impl FnOnce(Snapshot),
) -> Snapshot {
    let mut cache = read_cache(path, now).unwrap_or_default();
    cache.retain(|id, _| apps.contains(id));
    if !cache.is_empty() {
        cached(Snapshot::from_cache(&cache, now, 0));
    }
    let (failed, changed) = refresh(&mut cache, apps, now, manual, api::fetch);
    let mut snapshot = Snapshot::from_cache(&cache, now, failed);
    snapshot.cache_error = changed && save_cache(path, &cache).is_err();
    snapshot
}

fn refresh(
    cache: &mut Cache,
    apps: &[u32],
    now: u64,
    manual: bool,
    mut fetch: impl FnMut(u32, u64, &[Update]) -> io::Result<Vec<Update>>,
) -> (usize, bool) {
    let mut failed = 0;
    let mut changed = false;
    let mut disconnected = 0;
    for &id in apps {
        let old = cache.get(&id);
        if !manual && old.is_some_and(|f| now.saturating_sub(f.checked) < INTERVAL) {
            continue;
        }
        if disconnected >= 2 {
            failed += 1;
            continue;
        }
        match fetch(id, now, old.map_or(&[], |feed| &feed.updates)) {
            Ok(updates) => {
                cache.insert(
                    id,
                    Feed {
                        updates,
                        checked: now,
                    },
                );
                changed = true;
                disconnected = 0;
            }
            Err(err) => {
                failed += 1;
                if err.kind() == io::ErrorKind::NotConnected {
                    disconnected += 1;
                }
            }
        }
    }
    (failed, changed)
}

pub fn official_url(app: u32, article: u64) -> String {
    format!("https://steamcommunity.com/games/{app}/announcements/detail/{article}")
}

pub fn open_announcement(app: u32, article: u64) -> io::Result<()> {
    if app == 0 || article == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    return super::launch::open_url(&official_url(app, article));
    #[cfg(not(windows))]
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests;
