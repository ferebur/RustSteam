use super::*;

const NOW: u64 = 1_798_761_600; // 2027-01-01 UTC

fn posts(titles: &[&str]) -> Vec<Update> {
    let articles = titles
        .iter()
        .enumerate()
        .rev()
        .map(|(i, title)| Post {
            gid: i as u64 + 1,
            published: NOW - 600 + i as u64,
            title: (*title).to_owned(),
            body: String::new(),
        })
        .collect();
    classify::upcoming(articles, NOW)
}

#[test]
fn future_release_uses_announced_date_not_publication() {
    for title in [
        "Update 2.5 will be released on February 4, 2027",
        "Patch 2.5 arrives February 4th!",
        "Обновление 2.5 выйдет 4 февраля 2027",
        "The winter update launches 2027-02-04",
    ] {
        let rows = posts(&[title]);
        assert_eq!(rows.len(), 1, "{title}");
        assert_eq!(rows[0].date.unwrap().to_string(), "04.02.2027");
        assert_eq!(rows[0].published, NOW - 600);
    }
}

#[test]
fn confirmed_without_a_specific_day_is_undated() {
    let rows = posts(&["The Winter Update is coming soon!"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].date, None);
    let post = Post {
        gid: 4,
        title: "Developer Update: Bandits Are Coming in Early 2027".to_owned(),
        body: "Our Bandits update is in development.".to_owned(),
        published: NOW - 500,
    };
    let rows = classify::upcoming(vec![post], NOW);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].date, None);
}

#[test]
fn excludes_released_patches_rumors_previews_and_sales() {
    for title in [
        "Update 2.1 is live",
        "Update 2.1 announcement",
        "Is update 3.0 coming on March 7?",
        "Когда выйдет обновление 3.1?",
        "Upcoming patch is available today",
        "Patch 3.0 is available now",
        "Вышло обновление 2.0",
        "The Anniversary Update Launches December 16th!",
        "Experimental update arrives January 4",
        "Patch 3.0 coming to the beta branch on January 4",
        "Rumor: update coming in January",
        "Новый патч, возможно, выйдет 4 января",
        "We hope to release an update on February 9",
        "Sale coming soon",
        "Update roadmap coming soon",
        "Developer Update: New outfits are coming",
        "2027 awards coming in March",
    ] {
        assert!(posts(&[title]).is_empty(), "{title}");
    }
    assert!(posts(&["Patch 5.1 coming soon", "Patch 5.1 released"]).is_empty());
}

#[test]
fn contradictory_or_test_only_leads_are_not_confirmations() {
    for body in [
        "This update is only on the experimental branch.",
        "This update is now available on Steam.",
        "The patch has been cancelled.",
    ] {
        let post = Post {
            gid: 10,
            title: "Update 4.0 coming soon".into(),
            body: body.into(),
            published: NOW - 300,
        };
        assert!(classify::upcoming(vec![post], NOW).is_empty());
    }
}

#[test]
fn postponement_overrides_old_release_even_without_a_new_date() {
    let first = "Update 3.0 will launch on March 7, 2027";
    let rows = posts(&[first, "Update 3.0 delayed from March 7 to March 18, 2027"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].date.unwrap().to_string(), "18.03.2027");
    assert_eq!(rows[0].gid, 2);
    assert_eq!(
        posts(&[first, "Update 3.0 postponed indefinitely"])[0].date,
        None
    );
}

#[test]
fn cancellation_does_not_remove_an_unrelated_version() {
    let rows = posts(&[
        "Update 3.0 arriving soon",
        "Update 3.1 will arrive March 7",
        "Update 3.0 cancelled",
        "Update 3.2 coming soon",
        "Патч 3.2 отменён",
    ]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].gid, 2);
    assert!(posts(&["Update 2.0 coming soon", "Update 2.0 canceled"]).is_empty());
}

#[test]
fn duplicate_announcements_keep_the_latest_source() {
    let rows = posts(&["Patch 2.0 launches on 04.02.2027", "Update 2.0 coming soon"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].gid, 2);
    assert_eq!(rows[0].date.unwrap().to_string(), "04.02.2027");
}

#[test]
fn offline_retains_previous_success_and_limits_connection_attempts() {
    let mut cache = Cache::new();
    let mut calls = 0;
    let mut rows = posts(&["Patch 2.0 launches on 04.02.2027"]);
    rows[0].article = 32;
    cache.insert(
        42,
        Feed {
            updates: rows,
            checked: NOW,
        },
    );
    let later = NOW + INTERVAL;
    let result = refresh(&mut cache, &[42, 99, 12, 88], later, false, |_, _, _| {
        calls += 1;
        Err(io::ErrorKind::NotConnected.into())
    });
    assert_eq!(calls, 2);
    assert_eq!(result, (4, false));
    let stale = Snapshot::from_cache(&cache, later, result.0);
    assert_eq!(stale.last_check, Some(NOW));
    assert_eq!(stale.rows[0].1.article, 32);
    assert!(Snapshot::from_cache(&cache, later + 40 * 86400, result.0)
        .rows
        .is_empty());
}

#[test]
fn negative_results_are_cached_six_hours_and_manual_refresh_bypasses_ttl() {
    let mut cache = Cache::new();
    let mut calls = 0;
    let mut fetch = |_: u32, _: u64, _: &[Update]| {
        calls += 1;
        Ok(Vec::new())
    };
    assert_eq!(
        refresh(&mut cache, &[42], NOW, false, &mut fetch),
        (0, true)
    );
    assert_eq!(
        refresh(&mut cache, &[42], NOW + INTERVAL - 1, false, &mut fetch),
        (0, false)
    );
    assert_eq!(
        refresh(&mut cache, &[42], NOW + INTERVAL, false, &mut fetch),
        (0, true)
    );
    assert_eq!(
        refresh(&mut cache, &[42], NOW + INTERVAL + 1, true, &mut fetch),
        (0, true)
    );
    assert_eq!(calls, 3);
}

#[test]
fn cache_round_trip_preserves_source_but_cannot_inject_a_url() {
    let path = std::env::temp_dir().join(format!("ruststeam-news-{}.tsv", std::process::id()));
    let mut rows = posts(&["Patch 2.0 launches on 04.02.2027", "Patch 3.0 coming soon"]);
    rows[0].article = 32;
    rows[1].article = 33;
    let cache = Cache::from([
        (
            42,
            Feed {
                checked: NOW,
                updates: rows,
            },
        ),
        (
            99,
            Feed {
                checked: NOW,
                updates: Vec::new(),
            },
        ),
    ]);
    save_cache(&path, &cache).unwrap();
    let loaded = read_cache(&path, NOW).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(cache[&42].updates, loaded[&42].updates);
    assert!(loaded[&99].updates.is_empty());
    assert!(decode(
        "RustSteam-news-1\n42\t10\t1\thttps://bad.example\t1\t-\tTitle\n",
        NOW
    )
    .is_none());
    assert_eq!(
        official_url(42, 32),
        "https://steamcommunity.com/games/42/announcements/detail/32"
    );
}
