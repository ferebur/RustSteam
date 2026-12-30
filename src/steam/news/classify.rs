//! Conservative, deterministic rules for English and Russian Steam announcements.
//! A date in a store promotion, dev diary or list of changes is not release evidence.

use super::{date, Date, Post, Update};

const DAY: u64 = 86_400;
const MAX_UNDATED_AGE: u64 = 90 * DAY;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Announced,
    Delayed,
    Withdrawn,
    Released,
}

fn any(s: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| s.contains(p))
}

fn refers_to_update(s: &str) -> bool {
    s.split(|c: char| !c.is_alphanumeric()).any(|w| {
        matches!(w, "update" | "patch" | "hotfix")
            || w.starts_with("обновлени")
            || w.starts_with("патч")
    })
}

fn uncertain(s: &str) -> bool {
    any(
        s,
        &[
            "rumor",
            "rumour",
            "speculat",
            "unconfirmed",
            "might ",
            "may be ",
            "possibly",
            "we hope",
            "hope to",
            "aiming",
            "tentative",
            "could ",
            "subject to change",
            "not confirmed",
            "no plans",
            "not coming",
            "not scheduled",
            "not yet announced",
            "no release planned",
            "would you like",
            "what if",
            "coming soon?",
            "когда выйдет",
            "не планируется",
            "beta",
            "test branch",
            "testing branch",
            "test server",
            "public test",
            "playtest",
            "experimental",
            "unstable",
            "pre-release",
            "release candidate",
            "preview branch",
            "early access branch",
            "console only",
            "coming to console",
            "coming to mobile",
            "giveaway",
            "livestream",
            "предполож",
            "возможно",
            "слух",
            "ориентировоч",
            "надеемся",
            "тестов",
            "бета",
            "не подтвержд",
            "экспериментал",
            "розыгрыш",
        ],
    )
}

fn transition(s: &str) -> Option<(Change, usize)> {
    let first = |phrases: &[&str]| phrases.iter().filter_map(|p| s.find(p)).min();
    if let Some(i) = first(&[
        "cancelled",
        "canceled",
        "cancellation",
        "scrapped",
        "will not release",
        "отмен",
        "не выйдет",
    ]) {
        return Some((Change::Withdrawn, i));
    }
    if let Some(i) = first(&[
        "postponed",
        "delayed",
        "rescheduled",
        "pushed back",
        "перенос",
        "перенес",
        "отложен",
    ]) {
        return Some((Change::Delayed, i));
    }
    if let Some(i) = first(&[
        "out now",
        "is live",
        "now live",
        "went live",
        "available now",
        "now available",
        "launches today",
        "releases today",
        "has launched",
        "was released",
        "has been released",
        "dropped today",
        "is available today",
        "is now out",
        "выпущен",
        "состоялся релиз",
        "вышло",
        "вышел",
        "уже доступ",
        "уже в игре",
    ]) {
        return Some((Change::Released, i));
    }
    if let Some(i) = first(&[
        "coming",
        "launches",
        "arrives",
        "goes live",
        "releases on",
        "will release",
        "will be released",
        "will arrive",
        "will launch",
        "will go live",
        "will be available",
        "scheduled for",
        "set to release",
        "announcing ",
        "announces ",
        "announced",
        "upcoming update",
        "upcoming patch",
        "выйдет",
        "выпустим",
        "запланирован",
        "появится",
        "анонсирован",
        "анонсируем",
        "релиз состоится",
        "скоро выйдет",
    ]) {
        if !any(
            &s[i..],
            &[
                "coming together",
                "coming back",
                "announcement of",
                "announcement about",
            ],
        ) {
            return Some((Change::Announced, i));
        }
    }
    first(&[
        "patch notes",
        "released",
        "stable release",
        "список изменений",
    ])
    .map(|i| (Change::Released, i))
}

fn version(s: &str) -> Option<&str> {
    s.split(|c: char| !c.is_alphanumeric() && c != '.')
        .find_map(|word| {
            let v = word.trim_end_matches('.').trim_start_matches('v');
            if !v.as_bytes().first().is_some_and(u8::is_ascii_digit)
                || !v.contains('.')
                || Date::numeric(v).is_some()
            {
                return None;
            }
            let numbers = v.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            numbers
                .split('.')
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then_some(v)
        })
}

fn update_key(label: &str) -> String {
    if let Some(v) = version(label) {
        return v.to_owned();
    }
    let mut words = label.split(|c: char| !c.is_alphanumeric()).filter(|w| {
        !w.is_empty()
            && !refers_to_update(w)
            && !matches!(
                *w,
                "developer"
                    | "the"
                    | "a"
                    | "an"
                    | "our"
                    | "game"
                    | "major"
                    | "new"
                    | "next"
                    | "is"
                    | "are"
                    | "has"
                    | "been"
                    | "was"
                    | "will"
                    | "be"
                    | "of"
                    | "for"
                    | "релиз"
                    | "выход"
                    | "новое"
                    | "следующее"
                    | "предстоящее"
                    | "был"
                    | "было"
            )
    });
    let mut key = words.next().unwrap_or_default().to_owned();
    for word in words.take(4) {
        key.push(' ');
        key.push_str(word);
    }
    key
}

fn sentence(text: &str) -> &str {
    text.split(['!', '?', '\n'])
        .next()
        .unwrap_or_default()
        .split(". ")
        .next()
        .unwrap_or_default()
}

fn event(post: &Post) -> Option<(String, Change, Option<Date>)> {
    let title = post.title.to_lowercase().replace('ё', "е");
    if uncertain(&title) {
        return None;
    }
    let body = post.body.to_lowercase().replace('ё', "е");
    let intro = sentence(&body);
    let mut text = title.as_str();
    let mut action = transition(text);
    if !refers_to_update(text) && version(text).is_none() {
        if !refers_to_update(intro) {
            return None;
        }
        text = intro;
        action = transition(text);
    }
    if action.is_none() && refers_to_update(intro) {
        text = intro;
        action = transition(text);
    }
    let (change, marker) = action?;
    let label = &text[..marker];
    let mut key = update_key(label);
    if let Some(v) = version(&title) {
        key = v.to_owned();
    }
    if change == Change::Announced {
        if uncertain(text)
            || title.ends_with('?')
            || (refers_to_update(intro)
                && (uncertain(intro)
                    || transition(intro).is_some_and(|(kind, _)| {
                        matches!(kind, Change::Released | Change::Withdrawn)
                    })))
            || !refers_to_update(text) && !refers_to_update(&title)
            || any(
                &title,
                &[
                    "patch notes",
                    "sale",
                    "roadmap",
                    "patch preview",
                    "stream schedule",
                ],
            )
        {
            return None;
        }
        // "Developer Update" can describe a blog post, not a game update.
        if title.starts_with("developer update")
            && (key.is_empty() || !body.contains(&format!("{key} update")))
        {
            return None;
        }
    }
    let mut when = &text[marker..];
    if change == Change::Delayed {
        for separator in [" to ", " until ", " на ", " до "] {
            if let Some((_, target)) = when.rsplit_once(separator) {
                when = target;
            }
        }
        if any(when, &["from ", " с "]) {
            when = "";
        }
    }
    let published = Date::utc(post.published);
    let mut date = date::announced(when, published);
    if date.is_none()
        && text != intro
        && refers_to_update(intro)
        && !uncertain(intro)
        && transition(intro).is_some_and(|(kind, _)| kind == change)
    {
        date = date::announced(intro, published);
    }
    Some((key, change, date))
}

pub(super) fn upcoming(mut posts: Vec<Post>, now: u64) -> Vec<Update> {
    posts.sort_by_key(|p| (p.published, p.gid));
    let mut active: Vec<(String, Update)> = Vec::new();
    let today = Date::utc(now);
    for post in posts {
        if post.published == 0 || post.published > now {
            continue;
        }
        let Some((mut key, change, mut date)) = event(&post) else {
            continue;
        };
        if key.is_empty() && change != Change::Announced && active.len() == 1 {
            key.clone_from(&active[0].0);
        }
        if let Some(i) = active.iter().position(|(id, _)| *id == key) {
            let (_, old) = active.swap_remove(i);
            if change == Change::Announced && date.is_none() {
                date = old.date;
            }
        }
        if change == Change::Withdrawn || change == Change::Released {
            if change == Change::Released {
                active.retain(|(id, _)| !id.is_empty());
            }
            continue;
        }
        let update = Update {
            title: post.title,
            published: post.published,
            gid: post.gid,
            article: 0,
            date,
        };
        if relevant(&update, now, today) {
            active.push((key, update));
        }
    }
    active.into_iter().map(|(_, u)| u).collect()
}

pub(super) fn relevant(update: &Update, now: u64, today: Date) -> bool {
    update.date.map_or_else(
        || now.saturating_sub(update.published) <= MAX_UNDATED_AGE,
        |day| day > today,
    )
}
