//! Local library personalization, stored separately from Steam path settings.
//! The versioned UTF-8 format uses tab-separated fields and an end marker.
//! A damaged or newer file must not be replaced with an empty profile.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const HEADER: &str = "RustSteam/1";
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NAME: usize = 48;

/// Per-user preferences and game metadata, keyed by Steam app ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub accent: u8,
    pub theme: u8,
    pub layout: u8,
    pub sort: u8,
    pub show_hero: bool,
    pub show_art: bool,
    pub favorites: BTreeSet<u32>,
    pub hidden: BTreeSet<u32>,
    pub collections: BTreeMap<String, BTreeSet<u32>>,
    pub notes: BTreeMap<u32, String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            accent: 0,
            theme: 0,
            layout: 0,
            sort: 0,
            show_hero: true,
            show_art: true,
            favorites: BTreeSet::new(),
            hidden: BTreeSet::new(),
            collections: BTreeMap::new(),
            notes: BTreeMap::new(),
        }
    }
}

impl Profile {
    /// Return the exact key to use for future membership changes.
    pub fn create_collection(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        validate_name(name)?;
        let key = name.to_lowercase();
        if self
            .collections
            .keys()
            .any(|item| item.to_lowercase() == key)
        {
            return Err("Коллекция с таким названием уже есть.".into());
        }
        self.collections.insert(name.to_owned(), BTreeSet::new());
        Ok(name.to_owned())
    }

    /// Keep indentation and line breaks. Clearing the editor removes the note.
    pub fn set_note(&mut self, id: u32, note: &str) {
        if note.trim().is_empty() {
            self.notes.remove(&id);
        } else {
            self.notes.insert(id, note.to_owned());
        }
    }

    /// Only a missing profile means first use. Propagate read and format errors.
    pub fn load(path: &Path) -> io::Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut data = String::new();
        file.take(MAX_BYTES + 1).read_to_string(&mut data)?;
        check_size(data.len() as u64)?;
        Self::parse(&data)
    }

    /// Write to a new sibling, then replace the previous file in one rename.
    /// A failed write or rename leaves the last saved version in place.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let (temporary, file) = loop {
            let id = SERIAL.fetch_add(1, Ordering::Relaxed);
            let temporary = path.with_added_extension(format!("{}.{id}.tmp", std::process::id()));
            match File::create_new(&temporary) {
                Ok(file) => break (temporary, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let result = self
            .write_file(file)
            .and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    fn write_file(&self, file: File) -> io::Result<()> {
        let mut out = BufWriter::new(file);
        writeln!(
            out,
            "{HEADER}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.accent, self.theme, self.layout, self.sort, self.show_hero, self.show_art
        )?;
        write!(out, "favorites")?;
        write_ids(&mut out, &self.favorites)?;
        write!(out, "hidden")?;
        write_ids(&mut out, &self.hidden)?;
        for (name, ids) in &self.collections {
            write!(out, "collection\t{name}")?;
            write_ids(&mut out, ids)?;
        }
        for (id, note) in &self.notes {
            write!(out, "note\t{id}\t")?;
            write_note(&mut out, note)?;
        }
        writeln!(out, "end")?;
        out.flush()?;
        check_size(out.get_ref().metadata()?.len())?;
        out.get_ref().sync_all()
    }

    fn parse(data: &str) -> io::Result<Self> {
        let mut lines = data.lines();
        if lines.next_back() != Some("end") {
            return Err(invalid());
        }
        let mut prefs = lines.next().ok_or_else(invalid)?.split('\t');
        if prefs.next() != Some(HEADER) {
            return Err(invalid());
        }
        let ("favorites", favorites) = parse_group(lines.next().ok_or_else(invalid)?)? else {
            return Err(invalid());
        };
        let ("hidden", hidden) = parse_group(lines.next().ok_or_else(invalid)?)? else {
            return Err(invalid());
        };
        let mut next = || prefs.next().ok_or_else(invalid);
        let mut profile = Self {
            accent: next()?.parse().map_err(|_| invalid())?,
            theme: next()?.parse().map_err(|_| invalid())?,
            layout: next()?.parse().map_err(|_| invalid())?,
            sort: next()?.parse().map_err(|_| invalid())?,
            show_hero: next()?.parse().map_err(|_| invalid())?,
            show_art: next()?.parse().map_err(|_| invalid())?,
            favorites,
            hidden,
            ..Self::default()
        };
        if prefs.next().is_some() {
            return Err(invalid());
        }
        for line in lines {
            let (kind, rest) = line.split_once('\t').ok_or_else(invalid)?;
            match kind {
                "collection" => {
                    let (name, ids) = parse_group(rest)?;
                    if profile.collections.insert(name.into(), ids).is_some() {
                        return Err(invalid());
                    }
                }
                "note" => {
                    let (id, text) = rest.split_once('\t').ok_or_else(invalid)?;
                    let id = id.parse().map_err(|_| invalid())?;
                    if profile.notes.insert(id, unescape(text)?).is_some() {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> io::Result<()> {
        if self.accent > 5
            || self.theme > 2
            || self.layout > 2
            || self.sort > 3
            || self.favorites.contains(&0)
            || self.hidden.contains(&0)
            || self.notes.contains_key(&0)
        {
            return Err(invalid());
        }
        let mut names = BTreeSet::new();
        for (name, ids) in &self.collections {
            if validate_name(name).is_err()
                || !names.insert(name.to_lowercase())
                || ids.contains(&0)
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Введите название коллекции.".into());
    }
    if name != name.trim() || name.chars().any(char::is_control) {
        return Err("Введите название в одну строку без управляющих символов.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!(
            "Название коллекции не должно превышать {MAX_NAME} символов."
        ));
    }
    Ok(())
}

fn write_ids(out: &mut impl Write, ids: &BTreeSet<u32>) -> io::Result<()> {
    for id in ids {
        write!(out, "\t{id}")?;
    }
    writeln!(out)
}

fn parse_group(line: &str) -> io::Result<(&str, BTreeSet<u32>)> {
    let mut parts = line.split('\t');
    let name = parts.next().ok_or_else(invalid)?;
    let mut ids = BTreeSet::new();
    for part in parts {
        if !ids.insert(part.parse().map_err(|_| invalid())?) {
            return Err(invalid());
        }
    }
    Ok((name, ids))
}

// Stream unescaped runs directly instead of allocating copies of long notes.
fn write_note(out: &mut impl Write, note: &str) -> io::Result<()> {
    let mut start = 0;
    for (offset, marker) in note.match_indices(['\\', '\r', '\n']) {
        out.write_all(&note.as_bytes()[start..offset])?;
        out.write_all(match marker {
            "\r" => b"\\r",
            "\n" => b"\\n",
            _ => b"\\\\",
        })?;
        start = offset + 1;
    }
    out.write_all(&note.as_bytes()[start..])?;
    writeln!(out)
}

fn unescape(text: &str) -> io::Result<String> {
    let mut note = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        note.push(if ch == '\\' {
            match chars.next() {
                Some('\\') => '\\',
                Some('r') => '\r',
                Some('n') => '\n',
                _ => return Err(invalid()),
            }
        } else {
            ch
        });
    }
    Ok(note)
}

fn check_size(size: u64) -> io::Result<()> {
    if size > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "размер профиля превышает 8 МБ",
        ));
    }
    Ok(())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "профиль повреждён или создан другой версией RustSteam",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("ruststeam-profile-{}-{id}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> PathBuf {
            self.0.join("RustSteam").join("profile.txt")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_profile_uses_defaults_and_saved_profile_can_be_replaced() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile::load(&path).unwrap();
        assert_eq!(profile, Profile::default());
        assert!(profile.show_art && profile.show_hero);
        assert!(!path.exists());
        profile.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), profile);

        profile.favorites.extend([500, 60]);
        profile.hidden.insert(50);
        profile.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), profile);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn preferences_empty_and_populated_collections_and_multiline_notes_roundtrip() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile {
            accent: 5,
            theme: 2,
            layout: 2,
            sort: 3,
            show_hero: false,
            show_art: false,
            ..Profile::default()
        };
        let key = profile
            .create_collection("  На потом 🎮 = 10, #1 \\ ")
            .unwrap();
        assert_eq!(key, "На потом 🎮 = 10, #1 \\");
        profile
            .collections
            .get_mut(&key)
            .unwrap()
            .extend([5, 400, u32::MAX]);
        profile.create_collection("Пустая").unwrap();
        profile.set_note(400, "   Главное\tзадание\r\nend\n\\n C:\\new\\rust\\ \r");
        profile.set_note(5, "  🎮\ncollection\t=,Юникод\n");
        profile.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), profile);
        profile.set_note(400, " \t\n");
        assert!(!profile.notes.contains_key(&400));
        assert_eq!(profile.notes.len(), 1);
    }

    #[test]
    fn invalid_or_duplicate_names_do_not_replace_existing_collection() {
        let mut profile = Profile::default();
        profile.create_collection("Кооп").unwrap();
        profile.collections.get_mut("Кооп").unwrap().insert(42);
        let original = profile.clone();
        for invalid in [
            " ",
            "КООП",
            " кооп ",
            "А\nБ",
            "А\tБ",
            &"ю".repeat(MAX_NAME + 1),
        ] {
            assert!(profile.create_collection(invalid).is_err());
        }
        assert_eq!(profile, original);
        assert!(profile.create_collection(&"ю".repeat(MAX_NAME)).is_ok());
    }

    #[test]
    fn malformed_or_unsupported_files_do_not_load_as_empty_profiles() {
        let fixture = Fixture::new();
        let path = fixture.path();
        Profile::default().save(&path).unwrap();
        let valid = fs::read_to_string(&path).unwrap();
        for damaged in [
            String::new(),
            valid.replace("RustSteam/1", "RustSteam/2"),
            valid.replace("RustSteam/1\t0", "RustSteam/1\t255"),
            valid.replace("favorites", "favorites\tbad"),
            valid.replace("favorites", "favorites\t123\t123"),
            valid.replace("hidden", "hidden\t0"),
            valid.replace("end", "note\t2\t\\q\nend"),
            valid.replace("end", "collection\tТест\ncollection\tтест\nend"),
            valid.replace("end", "note\t2\tA\nnote\t2\tB\nend"),
            valid.replace("end", ""),
        ] {
            fs::write(&path, &damaged).unwrap();
            assert_eq!(
                Profile::load(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        }
    }

    #[test]
    fn failed_save_preserves_previous_data_and_cleans_temporary_file() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile::default();
        profile.set_note(42, "Самое важное");
        profile.save(&path).unwrap();
        let previous = fs::read(&path).unwrap();

        profile.notes.insert(42, "x".repeat(MAX_BYTES as usize));
        assert_eq!(
            profile.save(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), previous);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn locked_destination_keeps_previous_profile_intact() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile::default();
        profile.save(&path).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();

        profile.set_note(5, "Новый текст");
        assert!(profile.save(&path).is_err());
        drop(lock);
        assert_eq!(Profile::load(&path).unwrap(), Profile::default());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        profile.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), profile);
    }
}
