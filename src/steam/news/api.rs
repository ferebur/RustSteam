//! Only the public Steam Web API and its own announcement redirects are used.
//! https://partner.steamgames.com/doc/webapi/ISteamNews#GetNewsForApp
use super::super::library::{parse_root, tokenize, Entries, Token, Value};
use super::{classify, Post, Update};
use std::io;

const FEED: &str = "steam_community_announcements";
const LIMIT: usize = 512 * 1024;

fn external_post(gid: u64) -> String {
    format!("https://steamstore-a.akamaihd.net/news/externalpost/{FEED}/{gid}")
}

fn article_id(app: u32, target: &str) -> Option<u64> {
    // A news GID isn't a Steam announcement ID. Verify the redirect without
    // following it, then construct the link from numeric IDs only.
    ["ogg", "games"].into_iter().find_map(|section| {
        target
            .trim()
            .strip_prefix(&format!(
                "https://steamcommunity.com/{section}/{app}/announcements/detail/"
            ))?
            .parse()
            .ok()
            .filter(|id| *id != 0)
    })
}

fn field<'a>(entries: &'a Entries<'_>, key: &str) -> Option<&'a str> {
    entries.iter().find(|(k, _)| *k == key)?.1.as_str()
}

fn official_post(app: u32, fields: &Entries<'_>) -> Option<Post> {
    let gid = field(fields, "gid")?.parse().ok()?;
    if gid == 0
        || field(fields, "appid")?.parse::<u32>().ok()? != app
        || field(fields, "feedname")? != FEED
        || field(fields, "feed_type")? != "1"
        || field(fields, "url")? != external_post(gid)
    {
        return None;
    }
    let title = field(fields, "title")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() || title.len() > 1024 || title.chars().any(char::is_control) {
        return None;
    }
    Some(Post {
        gid,
        published: field(fields, "date")?.parse().ok()?,
        title,
        body: field(fields, "contents")?.to_owned(),
    })
}

fn parse(app: u32, text: &str) -> io::Result<Vec<Post>> {
    let invalid = io::ErrorKind::InvalidData;
    if text.len() > LIMIT {
        return Err(invalid.into());
    }
    let tokens = tokenize(text).map_err(|_| invalid)?;
    // Bound nesting before reusing the library's recursive VDF reader.
    let mut depth = 0_i32;
    for token in &tokens {
        match token {
            Token::OpenBrace => depth += 1,
            Token::CloseBrace => depth -= 1,
            _ => {}
        }
        if !(0..=8).contains(&depth) {
            return Err(invalid.into());
        }
    }
    let root = parse_root(&tokens).map_err(|_| invalid)?;
    let [("appnews", Value::Obj(news))] = root.as_slice() else {
        return Err(invalid.into());
    };
    if field(news, "appid").and_then(|id| id.parse().ok()) != Some(app) {
        return Err(invalid.into());
    }
    let Some((_, Value::Obj(items))) = news.iter().find(|(k, _)| *k == "newsitems") else {
        return Err(invalid.into());
    };
    Ok(items
        .iter()
        .filter_map(|(_, item)| {
            let Value::Obj(fields) = item else {
                return None;
            };
            official_post(app, fields)
        })
        .collect())
}

#[cfg(windows)]
fn request(url: &str, redirect: bool) -> io::Result<String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(super::super::system32()?.join("curl.exe"));
    // -q must be first: ignore local curl configuration. Never send cookies,
    // account information or a key, and never follow an arbitrary URL.
    cmd.creation_flags(0x0800_0000)
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "9",
            "--max-filesize",
        ])
        .arg(LIMIT.to_string());
    if redirect {
        cmd.args([
            "--head",
            "--output",
            "NUL",
            "--write-out",
            "%{redirect_url}",
        ]);
    }
    let out = cmd.arg("--").arg(url).output()?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(6 | 7 | 28) => io::ErrorKind::NotConnected.into(),
            _ => io::Error::other("Steam news request failed"),
        });
    }
    String::from_utf8(out.stdout).map_err(|_| io::ErrorKind::InvalidData.into())
}

#[cfg(not(windows))]
fn request(_: &str, _: bool) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn fetch(app: u32, now: u64, cached: &[Update]) -> io::Result<Vec<Update>> {
    // Limit both response length and post count. Steam removes markup when
    // maxlength is supplied, making the lead text suitable for local rules.
    let feed = request(&format!(
        "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={app}&feeds={FEED}&count=30&maxlength=3600&format=vdf"
    ), false)?;
    let mut posts = classify::upcoming(parse(app, &feed)?, now);
    for post in &mut posts {
        post.article = if let Some(known) = cached.iter().find(|old| old.gid == post.gid) {
            known.article
        } else {
            let target = request(&external_post(post.gid), true)?;
            article_id(app, &target).ok_or(io::ErrorKind::InvalidData)?
        };
    }
    Ok(posts)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FEED_SAMPLE: &str = r#""appnews" { "appid" "42" "newsitems"
        { "0" { "appid" "42" "title" "Snow update coming soon" "date" "1700000000"
        "contents" "Lorem ipsum" "feedname" "steam_community_announcements"
        "feed_type" "1" "gid" "871" "url" "https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/871" } } }"#;

    #[test]
    fn third_party_and_cross_game_posts_cannot_confirm_an_update() {
        assert_eq!(parse(42, FEED_SAMPLE).unwrap().len(), 1);
        for fake in [
            FEED_SAMPLE.replace("steam_community_announcements", "pcgamer"),
            FEED_SAMPLE.replace("akamaihd.net", "akamaihd.net.example.org"),
            FEED_SAMPLE.replace(r#""0" { "appid" "42""#, r#""0" { "appid" "66""#),
            FEED_SAMPLE.replace(r#""feed_type" "1""#, r#""feed_type" "0""#),
        ] {
            assert!(parse(42, &fake).unwrap().is_empty());
        }
        assert!(parse(43, FEED_SAMPLE).is_err());
        assert!(parse(42, "offline").is_err());
        assert!(parse(42, &"{".repeat(1000)).is_err());
    }

    #[test]
    fn redirect_must_land_on_same_steam_game() {
        let target = "https://steamcommunity.com/ogg/42/announcements/detail/123";
        assert_eq!(article_id(42, target), Some(123));
        assert_eq!(article_id(99, target), None);
        assert_eq!(article_id(42, &format!("{target}&x=y")), None);
        assert_eq!(
            article_id(42, &target.replace(".com", ".com.example.com")),
            None
        );
    }
}
