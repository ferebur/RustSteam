//! Calendar dates in announcements are civil dates. Only publication/check
//! timestamps are Unix seconds, displayed explicitly in UTC.

use std::fmt;

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const RU_MONTHS: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub struct Date {
    year: u32,
    month: u32,
    day: u32,
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}.{:02}.{}", self.day, self.month, self.year)
    }
}

fn month_length(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(400) || year.is_multiple_of(4) && !year.is_multiple_of(100) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Date {
    fn new(year: u32, month: u32, day: u32) -> Option<Self> {
        ((1970..=2200).contains(&year)
            && (1..=12).contains(&month)
            && (1..=month_length(year, month)).contains(&day))
        .then_some(Self { year, month, day })
    }

    pub(super) fn utc(unix: u64) -> Self {
        // Steam's timestamp range is that of an unsigned 32-bit integer.
        let mut days = unix.min(u64::from(u32::MAX)) as u32 / 86_400;
        let mut year = 1970;
        let mut month = 1;
        while days >= 337 + month_length(year, 2) {
            days -= 337 + month_length(year, 2);
            year += 1;
        }
        while days >= month_length(year, month) {
            days -= month_length(year, month);
            month += 1;
        }
        Self {
            year,
            month,
            day: days + 1,
        }
    }

    pub(super) fn numeric(text: &str) -> Option<Self> {
        let (left, middle, right) = if let Some((year, rest)) = text.split_once('-') {
            let (month, day) = rest.split_once('-')?;
            (year, month, day)
        } else {
            let (day, rest) = text.split_once('.')?;
            let (month, year) = rest.split_once('.')?;
            (year, month, day)
        };
        if left.len() != 4 {
            return None;
        }
        Self::new(
            left.parse().ok()?,
            middle.parse().ok()?,
            right.parse().ok()?,
        )
    }
}

fn day_number(word: &str) -> Option<u32> {
    ["st", "nd", "rd", "th"]
        .into_iter()
        .find_map(|s| word.strip_suffix(s))
        .unwrap_or(word)
        .parse()
        .ok()
        .filter(|d| (1..=31).contains(d))
}

fn month_number(word: &str) -> Option<u32> {
    MONTHS
        .iter()
        .enumerate()
        .position(|(i, &m)| {
            word == m || word == &m[..3] || word == RU_MONTHS[i] || word == "sept" && i == 8
        })
        .map(|i| i as u32 + 1)
}

/// No locale guessing for ambiguous numeric dates (03/04). An omitted year
/// belongs to the publication year, including the December/January boundary.
pub(super) fn announced(text: &str, publication: Date) -> Option<Date> {
    let words = text
        .split_whitespace()
        .map(|s| s.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|s| !s.is_empty() && *s != "of")
        .collect::<Vec<_>>();
    for (i, word) in words.iter().enumerate() {
        if let Some(date) = Date::numeric(word) {
            return Some(date);
        }
        let Some(month) = month_number(word) else {
            continue;
        };
        let (day, next) = if let Some(day) = words.get(i + 1).and_then(|w| day_number(w)) {
            (day, i + 2)
        } else if let Some(day) = i.checked_sub(1).and_then(|j| day_number(words[j])) {
            (day, i + 1)
        } else {
            continue;
        };
        let year = words
            .get(next)
            .filter(|s| s.len() == 4)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(publication.year + u32::from(publication.month >= 10 && month <= 3));
        return Date::new(year, month, day);
    }
    None
}

pub fn checked_at(time: u64) -> String {
    format!(
        "{} {:02}:{:02} UTC",
        Date::utc(time),
        time / 3600 % 24,
        time / 60 % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_real_calendar_dates_without_guessing_ambiguous_numbers() {
        let published = Date::utc(1_798_761_600);
        assert_eq!(published.to_string(), "01.01.2027");
        for (text, expected) in [
            ("5 февраля 2027", "05.02.2027"),
            ("february 29th, 2028", "29.02.2028"),
            ("17th of may", "17.05.2027"),
            ("2027-11-01", "01.11.2027"),
            ("10.12.2027", "10.12.2027"),
        ] {
            assert_eq!(announced(text, published).unwrap().to_string(), expected);
        }
        for text in [
            "29 february 2027",
            "03/04/2027",
            "update 12.9.0",
            "early 2027",
        ] {
            assert_eq!(announced(text, published), None);
        }
        assert_eq!(
            announced("january 5", Date::utc(1_798_761_599))
                .unwrap()
                .to_string(),
            "05.01.2027"
        );
    }
}
