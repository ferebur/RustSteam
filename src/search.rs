//! Shared title and command search.

pub fn matches_query(title: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let title = title.to_lowercase();
    query.split_whitespace().all(|word| title.contains(word))
}

pub fn other_layout(query: &str) -> Option<String> {
    const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    if query.chars().filter(|c| c.is_alphabetic()).take(2).count() < 2 {
        return None;
    }
    let translated = query
        .chars()
        .map(|ch| {
            LATIN
                .chars()
                .zip(RUSSIAN.chars())
                .find_map(|(latin, russian)| {
                    if ch == latin {
                        Some(russian)
                    } else if ch == russian {
                        Some(latin)
                    } else {
                        None
                    }
                })
                .unwrap_or(ch)
        })
        .collect::<String>();
    (translated != query).then_some(translated)
}
