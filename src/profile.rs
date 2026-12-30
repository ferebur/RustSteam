//! Local library personalization, stored separately from Steam path settings.
//! The versioned UTF-8 format uses tab-separated fields and an end marker.
//! A damaged or newer file must not be replaced with an empty profile.

use crate::home::HomeLayout;
use crate::local::LocalGame;
use crate::theme::CustomTheme;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const HEADER: &str = "RustSteam/1";
const DIRECT_HEADER: &str = "RustSteamDirect/1";
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NAME: usize = 48;

/// Portable visual preferences. No external resources or game data.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub font: u8,
    pub background: u8,
    pub spacing: u8,
    pub density: u8,
}

impl Style {
    fn validate(self) -> io::Result<()> {
        if self.font > 7
            || [self.background, self.spacing, self.density]
                .into_iter()
                .any(|v| v > 2)
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn encode(self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.font, self.background, self.spacing, self.density
        )
    }

    fn parse(data: &str) -> io::Result<Self> {
        let mut fields = data.split('\t');
        let mut number = || {
            fields
                .next()
                .ok_or_else(invalid)?
                .parse::<u8>()
                .map_err(|_| invalid())
        };
        let style = Self {
            font: number()?,
            background: number()?,
            spacing: number()?,
            density: number()?,
        };
        if fields.next().is_some() {
            return Err(invalid());
        }
        style.validate()?;
        Ok(style)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePreset {
    pub accent: u8,
    pub palette: u8,
    pub style: Style,
    pub custom: CustomTheme,
}

impl ThemePreset {
    fn validate(&self) -> io::Result<()> {
        if self.accent > 5 || self.palette > 2 {
            return Err(invalid());
        }
        self.custom.validate().map_err(|_| invalid())?;
        self.style.validate()
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create_new(path)?;
        let plain = self.custom == CustomTheme::default();
        let version = if plain { 1 } else { 2 };
        write!(
            file,
            "RustSteamTheme/{version}\t{}\t{}\t{}",
            self.accent,
            self.palette,
            self.style.encode()
        )?;
        if !plain {
            write!(file, "\t{}", self.custom.encode())?;
        }
        writeln!(file)?;
        file.sync_all()
    }

    /// Create a fresh file on every export. create_new handles races without
    /// overwriting the user's earlier theme, even across multiple clients.
    pub fn export_next(&self, path: &Path) -> io::Result<std::path::PathBuf> {
        for n in 1..=999 {
            let next = if n == 1 {
                path.to_owned()
            } else {
                path.with_file_name(format!("theme-{n}.txt"))
            };
            match self.export(&next) {
                Ok(()) => return Ok(next),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub fn import(path: &Path) -> io::Result<Self> {
        let mut data = String::new();
        File::open(path)?.take(257).read_to_string(&mut data)?;
        if data.len() > 256 || data.lines().count() != 1 {
            return Err(invalid());
        }
        let fields: Vec<_> = data
            .lines()
            .next()
            .ok_or_else(invalid)?
            .split('\t')
            .collect();
        let custom = match (fields.first(), fields.len()) {
            (Some(&"RustSteamTheme/1"), 7) => CustomTheme::default(),
            (Some(&"RustSteamTheme/2"), 10) => CustomTheme::decode(&fields[7..].join("\t"))?,
            _ => return Err(invalid()),
        };
        let preset = Self {
            accent: fields[1].parse().map_err(|_| invalid())?,
            palette: fields[2].parse().map_err(|_| invalid())?,
            style: Style::parse(&fields[3..7].join("\t"))?,
            custom,
        };
        preset.validate()?;
        Ok(preset)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Design {
    pub title: String,
    pub cover: String,
    pub banner: String,
    pub avatar: String,
    pub logo: String,
}

impl Design {
    pub fn fields(&self) -> [&str; 5] {
        [
            &self.title,
            &self.cover,
            &self.banner,
            &self.avatar,
            &self.logo,
        ]
    }
}

/// One Apply action. A bad field must not poison unrelated autosaves.
#[derive(Debug)]
pub enum AppearanceChange {
    Game(u32, Design),
    Brand { name: String, icon: String },
    Wallpaper(String),
}

fn invalid_field(field: &str) -> bool {
    field.len() > 4096 || field.chars().any(char::is_control)
}

impl AppearanceChange {
    /// Validate only newly selected files. A moved image must not prevent
    /// renaming a game or clearing another field. No disk access here.
    pub fn changed_images(
        &self,
        profile: &Profile,
    ) -> Result<Vec<(&'static str, String)>, &'static str> {
        let mut images = Vec::new();
        let mut add = |label, next: &str, old: &str| {
            if !next.is_empty() && next != old {
                images.push((label, next.to_owned()));
            }
        };
        match self {
            Self::Game(id, d) => {
                if *id == 0 || d.fields().into_iter().any(invalid_field) {
                    return Err("Проверьте длину полей и уберите управляющие символы.");
                }
                let empty = Design::default();
                let old = profile.designs.get(id).unwrap_or(&empty);
                add("Обложка", &d.cover, &old.cover);
                add("Аватар", &d.avatar, &old.avatar);
                add("Фон игры", &d.banner, &old.banner);
                add("Логотип игры", &d.logo, &old.logo);
            }
            Self::Brand { name, icon } => {
                if invalid_field(name) || name.chars().count() > 40 {
                    return Err("Укажите название клиента в одну строку до 40 символов.");
                }
                if invalid_field(icon) {
                    return Err("Проверьте длину и символы в пути к логотипу.");
                }
                add("Логотип клиента", icon, &profile.brand_icon);
            }
            Self::Wallpaper(path) => {
                if invalid_field(path) {
                    return Err("Проверьте длину и символы в пути к фону.");
                }
                add("Фон клиента", path, &profile.wallpaper);
            }
        }
        Ok(images)
    }

    pub fn apply(self, profile: &mut Profile) {
        match self {
            Self::Game(id, design) if design == Design::default() => {
                profile.designs.remove(&id);
            }
            Self::Game(id, design) => {
                profile.designs.insert(id, design);
            }
            Self::Brand { name, icon } => {
                profile.brand = name;
                profile.brand_icon = icon;
            }
            Self::Wallpaper(path) => profile.wallpaper = path,
        }
    }
}

/// Per-user preferences and game metadata, keyed by Steam app ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub accent: u8,
    pub theme: u8,
    pub style: Style,
    pub custom: CustomTheme,
    pub layout: u8,
    pub sort: u8,
    pub show_hero: bool,
    pub show_art: bool,
    pub home: HomeLayout,
    pub favorites: BTreeSet<u32>,
    pub hidden: BTreeSet<u32>,
    pub collections: BTreeMap<String, BTreeSet<u32>>,
    pub notes: BTreeMap<u32, String>,
    pub completed_notes: BTreeSet<u32>,
    pub designs: BTreeMap<u32, Design>,
    pub local_games: BTreeMap<u32, LocalGame>,
    /// Opt-in EXEs for existing Steam entries, never extra library rows.
    pub direct_games: BTreeMap<u32, LocalGame>,
    pub wallpaper: String,
    pub brand: String,
    pub brand_icon: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            accent: 0,
            theme: 0,
            style: Style::default(),
            custom: CustomTheme::default(),
            layout: 0,
            sort: 0,
            show_hero: true,
            show_art: true,
            home: HomeLayout::default(),
            favorites: BTreeSet::new(),
            hidden: BTreeSet::new(),
            collections: BTreeMap::new(),
            notes: BTreeMap::new(),
            completed_notes: BTreeSet::new(),
            designs: BTreeMap::new(),
            local_games: BTreeMap::new(),
            direct_games: BTreeMap::new(),
            wallpaper: String::new(),
            brand: String::new(),
            brand_icon: String::new(),
        }
    }
}

impl Profile {
    pub fn preset(&self) -> ThemePreset {
        ThemePreset {
            accent: self.accent,
            palette: self.theme,
            style: self.style,
            custom: self.custom.clone(),
        }
    }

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

    /// Deleting a pinned collection must not attach a future namesake to Home.
    pub fn remove_collection(&mut self, name: &str) {
        self.collections.remove(name);
        if self.home.pinned.as_deref() == Some(name) {
            self.home.pinned = None;
        }
    }

    /// Keep indentation and line breaks. Clearing the editor removes the note.
    pub fn set_note(&mut self, id: u32, note: &str) {
        if note.trim().is_empty() {
            self.notes.remove(&id);
            self.completed_notes.remove(&id);
        } else {
            self.notes.insert(id, note.to_owned());
        }
    }

    /// Completion belongs to an existing note, never to a game by itself.
    pub fn toggle_note(&mut self, id: u32) {
        if self.notes.contains_key(&id) && !self.completed_notes.remove(&id) {
            self.completed_notes.insert(id);
        }
    }

    /// Only a missing profile means first use. Propagate read and format errors.
    pub fn load(path: &Path) -> io::Result<Self> {
        let Some(data) = read_text(path)? else {
            return Ok(Self::default());
        };
        let mut profile = Self::parse(&data)?;
        if let Some(data) = read_text(&path.with_added_extension("direct"))? {
            profile.direct_games = parse_direct(&data)?;
            profile.validate()?;
        }
        Ok(profile)
    }

    /// Each file is replaced atomically. Older clients only read profile.txt.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.save_to(path, false)
    }

    pub(crate) fn save_new(&self, path: &Path) -> io::Result<()> {
        self.save_to(path, true)
    }

    fn save_to(&self, path: &Path, create_only: bool) -> io::Result<()> {
        self.validate()?;
        // Never change the strict RustSteam/1 format or silently overwrite an
        // unknown companion file. Most saves do not change the launch paths.
        let sidecar = path.with_added_extension("direct");
        let previous = read_text(&sidecar)?
            .as_deref()
            .map(parse_direct)
            .transpose()?;
        if previous.is_some() && (create_only || !path.try_exists()?) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Self::write_atomic(path, create_only, |file| self.write_file(file))?;
        let new_file = previous.is_none();
        if previous.unwrap_or_default() == self.direct_games {
            return Ok(());
        }
        if self.direct_games.is_empty() {
            return fs::remove_file(sidecar);
        }
        Self::write_atomic(&sidecar, new_file, |file| {
            let mut out = BufWriter::new(file);
            writeln!(out, "{DIRECT_HEADER}")?;
            for (id, game) in &self.direct_games {
                writeln!(out, "{id}\t{}\t{}", game.last_played, game.path)?;
            }
            writeln!(out, "end")?;
            out.flush()?;
            check_size(out.get_ref().metadata()?.len())?;
            out.get_ref().sync_all()
        })
    }

    pub(crate) fn write_atomic(
        path: &Path,
        create_only: bool,
        write: impl FnOnce(File) -> io::Result<()>,
    ) -> io::Result<()> {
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
        let result = write(file).and_then(|()| {
            if create_only {
                // Publish only a complete profile, without clobbering a
                // recovery copy another instance created after startup.
                fs::hard_link(&temporary, path)
            } else {
                fs::rename(&temporary, path)
            }
        });
        if create_only || result.is_err() {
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
        if self.style != Style::default() {
            writeln!(out, "style\t{}", self.style.encode())?;
        }
        if self.custom != CustomTheme::default() {
            writeln!(out, "custom\t{}", self.custom.encode())?;
        }
        if self.home != HomeLayout::default() {
            write!(out, "home\t{}", self.home.open_on_start)?;
            for &(block, shown) in self.home.blocks() {
                write!(out, "\t{}{}", if shown { "" } else { "-" }, block.key())?;
            }
            writeln!(out, "\t{}", self.home.pinned.as_deref().unwrap_or_default())?;
        }
        for (name, ids) in &self.collections {
            write!(out, "collection\t{name}")?;
            write_ids(&mut out, ids)?;
        }
        if !self.wallpaper.is_empty() {
            writeln!(out, "wallpaper\t{}", self.wallpaper)?;
        }
        if !self.brand.is_empty() || !self.brand_icon.is_empty() {
            writeln!(out, "brand\t{}\t{}", self.brand, self.brand_icon)?;
        }
        for (id, design) in &self.designs {
            writeln!(out, "design\t{id}\t{}", design.fields().join("\t"))?;
        }
        for (id, game) in &self.local_games {
            if game.size_on_disk == 0 {
                writeln!(out, "local\t{id}\t{}\t{}", game.last_played, game.path)?;
            } else {
                writeln!(
                    out,
                    "local-scan\t{id}\t{}\t{}\t{}",
                    game.last_played, game.size_on_disk, game.path
                )?;
            }
        }
        for (id, note) in &self.notes {
            let kind = if self.completed_notes.contains(id) {
                "note-done"
            } else {
                "note"
            };
            write!(out, "{kind}\t{id}\t")?;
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
        let mut has_style = false;
        let mut has_custom = false;
        let mut has_home = false;
        for line in lines {
            let (kind, rest) = line.split_once('\t').ok_or_else(invalid)?;
            match kind {
                "local" | "local-scan" => {
                    let (id, data) = rest.split_once('\t').ok_or_else(invalid)?;
                    let (time, path) = data.split_once('\t').ok_or_else(invalid)?;
                    let id = id.parse().map_err(|_| invalid())?;
                    let (size_on_disk, path) = if kind == "local-scan" {
                        let (bytes, path) = path.split_once('\t').ok_or_else(invalid)?;
                        (bytes.parse().map_err(|_| invalid())?, path)
                    } else {
                        (0, path)
                    };
                    let game = LocalGame {
                        size_on_disk,
                        path: path.to_owned(),
                        last_played: time.parse().map_err(|_| invalid())?,
                    };
                    if profile.local_games.insert(id, game).is_some() {
                        return Err(invalid());
                    }
                }
                "wallpaper" if profile.wallpaper.is_empty() && !rest.is_empty() => {
                    profile.wallpaper = rest.to_owned();
                }
                "brand" if profile.brand.is_empty() && profile.brand_icon.is_empty() => {
                    let (name, icon) = rest.split_once('\t').ok_or_else(invalid)?;
                    profile.brand = name.into();
                    profile.brand_icon = icon.into();
                }
                "design" => {
                    let mut fields = rest.split('\t');
                    let id = fields
                        .next()
                        .ok_or_else(invalid)?
                        .parse()
                        .map_err(|_| invalid())?;
                    let mut field = || fields.next().map(str::to_owned).ok_or_else(invalid);
                    let design = Design {
                        title: field()?,
                        cover: field()?,
                        banner: field()?,
                        avatar: field()?,
                        logo: field()?,
                    };
                    if fields.next().is_some() || profile.designs.insert(id, design).is_some() {
                        return Err(invalid());
                    }
                }
                "custom" if !has_custom => {
                    profile.custom = CustomTheme::decode(rest)?;
                    has_custom = true;
                }
                "style" if !has_style => {
                    profile.style = Style::parse(rest)?;
                    has_style = true;
                }
                "home" if !has_home => {
                    profile.home = HomeLayout::parse(rest).ok_or_else(invalid)?;
                    has_home = true;
                }
                "collection" => {
                    let (name, ids) = parse_group(rest)?;
                    if profile.collections.insert(name.into(), ids).is_some() {
                        return Err(invalid());
                    }
                }
                "note" | "note-done" => {
                    let (id, text) = rest.split_once('\t').ok_or_else(invalid)?;
                    let id = id.parse().map_err(|_| invalid())?;
                    if kind == "note-done" {
                        profile.completed_notes.insert(id);
                    }
                    if profile.notes.insert(id, unescape(text)?).is_some() {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        if let Some(name) = &profile.home.pinned {
            validate_name(name).map_err(|_| invalid())?;
            if !profile.collections.contains_key(name) {
                profile.home.pinned = None;
            }
        }
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> io::Result<()> {
        self.preset().validate()?;
        if self.layout > 3
            || self
                .local_games
                .iter()
                .any(|(&id, game)| !game.valid_record(id))
            || self.direct_games.iter().any(|(&id, game)| {
                id == 0 || self.local_games.contains_key(&id) || !game.valid_path()
            })
            || self.designs.contains_key(&0)
            || self
                .designs
                .values()
                .flat_map(Design::fields)
                .chain([self.wallpaper.as_str(), &self.brand, &self.brand_icon])
                .any(invalid_field)
            || self.sort > 3
            || self.favorites.contains(&0)
            || self.hidden.contains(&0)
            || self.notes.contains_key(&0)
            || self
                .completed_notes
                .iter()
                .any(|id| self.notes.get(id).is_none_or(|text| text.trim().is_empty()))
            || self
                .home
                .pinned
                .as_ref()
                .is_some_and(|name| !self.collections.contains_key(name))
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

pub(crate) fn read_text(path: &Path) -> io::Result<Option<String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut data = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut data)?;
    check_size(data.len() as u64)?;
    Ok(Some(data))
}

fn parse_exe(data: &str) -> io::Result<(u32, LocalGame)> {
    let (id, data) = data.split_once('\t').ok_or_else(invalid)?;
    let (time, path) = data.split_once('\t').ok_or_else(invalid)?;
    let game = LocalGame {
        size_on_disk: 0,
        path: path.to_owned(),
        last_played: time.parse().map_err(|_| invalid())?,
    };
    Ok((id.parse().map_err(|_| invalid())?, game))
}

fn parse_direct(data: &str) -> io::Result<BTreeMap<u32, LocalGame>> {
    let mut lines = data.lines();
    if lines.next() != Some(DIRECT_HEADER) || lines.next_back() != Some("end") {
        return Err(invalid());
    }
    let mut games = BTreeMap::new();
    for line in lines {
        let (id, game) = parse_exe(line)?;
        if id == 0 || !game.valid_path() || games.insert(id, game).is_some() {
            return Err(invalid());
        }
    }
    Ok(games)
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

pub(crate) fn check_size(size: u64) -> io::Result<()> {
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
    fn local_launch_history_survives_a_missing_executable_and_preserves_membership() {
        let fixture = Fixture::new();
        let mut p = Profile::default();
        let game = LocalGame {
            path: fixture.0.join("Missing Game.exe").to_str().unwrap().into(),
            last_played: 1234,
            size_on_disk: 0,
        };
        let id = p.add_local(game, &[]).unwrap();
        p.favorites.insert(id);
        p.collections.insert("Local".into(), [id].into());
        p.set_note(id, "Checkpoint");
        p.save(&fixture.path()).unwrap();
        let loaded = Profile::load(&fixture.path()).unwrap();
        let local = &loaded.local_games[&id];
        assert!(local.launch().is_err());
        assert_eq!(local.entry(id).last_played, Some(1234));
        assert_eq!(p, loaded);
    }

    #[test]
    fn direct_exe_survives_restart_without_creating_a_second_game() {
        let fixture = Fixture::new();
        let exe = fixture.0.join("Игра & friends.exe");
        fs::write(&exe, []).unwrap();
        let mut profile = Profile::default();
        let target = LocalGame::from_file(exe.to_str().unwrap().to_owned()).unwrap();
        profile.direct_games.insert(42, target);
        profile.save(&fixture.path()).unwrap();
        fs::remove_file(&exe).unwrap();
        let loaded = Profile::load(&fixture.path()).unwrap();
        assert_eq!(loaded, profile);
        assert!(loaded.local_games.is_empty());
        assert_eq!(
            loaded.direct_games[&42].launch().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn direct_exe_keeps_legacy_profile_bytes_and_survives_an_older_client_save() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile::default();
        profile.set_note(42, "Legacy note");
        profile.save(&path).unwrap();
        let legacy = fs::read_to_string(&path).unwrap();
        profile.direct_games.insert(
            42,
            LocalGame {
                size_on_disk: 0,
                path: r"D:\Games\One.exe".into(),
                last_played: 10,
            },
        );
        profile.save(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
        let mut old = Profile::parse(&legacy).unwrap();
        assert!(old.direct_games.is_empty());
        old.favorites.insert(42);
        Profile::write_atomic(&path, false, |file| old.write_file(file)).unwrap();
        let mut loaded = Profile::load(&path).unwrap();
        assert_eq!(loaded.direct_games, profile.direct_games);
        assert!(loaded.favorites.contains(&42));
        loaded.direct_games.clear();
        loaded.save(&path).unwrap();
        assert!(!path.with_added_extension("direct").exists());
        assert_eq!(Profile::load(&path).unwrap(), old);
    }

    #[test]
    fn direct_exe_rejects_ambiguous_ids_and_unsafe_profile_records() {
        let parse = |rows: &str| parse_direct(&format!("{DIRECT_HEADER}\n{rows}end\n"));
        let valid = "42\t0\tD:\\Game.exe\n";
        assert!(parse(valid).is_ok());
        for bad in [
            valid.repeat(2),
            valid.replace("42", "0"),
            valid.replace("D:\\Game.exe", "game.exe"),
            valid.replace("Game.exe", "Game.cmd"),
            valid.replace("Game.exe", "Game.exe -launch"),
            valid.replace("Game.exe", "Game.exe\tmore.exe"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn damaged_direct_file_is_never_replaced_or_applied() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let sidecar = path.with_added_extension("direct");
        let mut profile = Profile::default();
        profile.save(&path).unwrap();
        let original = fs::read(&path).unwrap();
        fs::write(&sidecar, b"unknown").unwrap();
        assert!(Profile::load(&path).is_err());
        profile.favorites.insert(1);
        assert!(profile.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&sidecar).unwrap(), b"unknown");
    }

    #[test]
    fn a_scan_keeps_its_size_without_remeasuring_a_missing_installation() {
        let fixture = Fixture::new();
        let mut p = Profile::default();
        let game = LocalGame {
            path: r"D:\Игры\Путь.exe".into(),
            last_played: 9,
            size_on_disk: 9876543210,
        };
        let id = p.add_local(game, &[]).unwrap();
        p.save(&fixture.path()).unwrap();
        let loaded = Profile::load(&fixture.path()).unwrap();
        assert_eq!(loaded.local_games[&id].entry(id).size_on_disk, 9876543210);
        assert_eq!(p, loaded);
    }

    #[test]
    fn custom_design_roundtrips_without_allowing_extra_records() {
        let fixture = Fixture::new();
        let mut p = Profile {
            wallpaper: r"D:\Фон.png".into(),
            brand: "Моя библиотека".into(),
            brand_icon: r"D:\Значок.png".into(),
            ..Default::default()
        };
        p.designs.insert(
            42,
            super::Design {
                title: "Игра".into(),
                avatar: "a".into(),
                logo: "b".into(),
                banner: "c".into(),
                cover: "d".into(),
            },
        );
        p.save(&fixture.path()).unwrap();
        assert_eq!(Profile::load(&fixture.path()).unwrap(), p);
        p.wallpaper.push_str("\nhidden\t5");
        assert!(p.save(&fixture.path()).is_err());
        assert_eq!(Profile::load(&fixture.path()).unwrap().designs, p.designs);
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
            style: Style {
                font: 1,
                background: 2,
                spacing: 1,
                density: 2,
            },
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
    fn note_completion_is_local_persistent_and_cleared_on_deletion() {
        let dir = Fixture::new();
        let path = dir.path();
        let mut profile = Profile::default();
        profile.set_note(1, "Первая\nстрока");
        profile.set_note(2, "Keep");
        profile.toggle_note(404);
        profile.save(&path).unwrap();
        let mut old = Profile::load(&path).unwrap();
        assert!(old.completed_notes.is_empty());
        old.toggle_note(1);
        old.save(&path).unwrap();
        let mut saved = Profile::load(&path).unwrap();
        assert_eq!(saved.completed_notes, [1].into());
        assert_eq!(saved.notes, profile.notes);
        saved.toggle_note(1);
        assert_eq!(saved, profile);
        saved.toggle_note(1);
        saved.set_note(1, "  \n ");
        saved.set_note(1, "New");
        assert!(saved.completed_notes.is_empty());
        assert_eq!(saved.notes[&2], "Keep");
    }

    #[test]
    fn home_layout_roundtrips_and_removing_a_collection_clears_the_pin() {
        let fixture = Fixture::new();
        let path = fixture.path();
        let mut profile = Profile::default();
        let name = profile.create_collection("Вечер 🎮").unwrap();
        profile.home.pinned = Some(name.clone());
        profile.home.open_on_start = true;
        profile.home.toggle(1);
        profile.home.move_by(1, -1);
        profile.save(&path).unwrap();
        let mut loaded = Profile::load(&path).unwrap();
        assert_eq!(loaded, profile);
        assert_eq!(
            loaded.home.blocks()[0],
            (crate::home::Block::Downloads, false)
        );

        loaded.remove_collection(&name);
        loaded.create_collection(&name).unwrap();
        assert_eq!(loaded.home.pinned, None);
        loaded.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), loaded);
    }

    #[test]
    fn home_accepts_legacy_profiles_but_rejects_malformed_layouts() {
        let parse = |extra: &str| {
            Profile::parse(&format!(
                "RustSteam/1\t0\t0\t0\t0\ttrue\ttrue\nfavorites\nhidden\n{extra}end\n"
            ))
        };
        assert_eq!(parse("").unwrap().home, HomeLayout::default());
        let row = "home\tfalse\trecent\tfriends\tnotes\tcollection\tdownloads\tMissing\n";
        assert_eq!(parse(row).unwrap().home.pinned, None);
        for bad in [
            row.repeat(2),
            row.replace("false", "invalid"),
            row.replace("notes", "friends"),
            row.replace("friends", "unknown"),
            row.replace("friends\t", ""),
            row.replace("Missing", "two\tnames"),
        ] {
            assert!(parse(&bad).is_err());
        }
    }

    #[test]
    fn couch_view_roundtrips_and_unknown_views_are_rejected() {
        let fixture = Fixture::new();
        let mut profile = Profile {
            layout: 3,
            ..Default::default()
        };
        profile.save(&fixture.path()).unwrap();
        assert_eq!(Profile::load(&fixture.path()).unwrap(), profile);
        profile.layout = 4;
        assert!(profile.save(&fixture.path()).is_err());
        assert_eq!(Profile::load(&fixture.path()).unwrap().layout, 3);
    }

    #[test]
    fn portable_theme_roundtrips_across_profiles_and_never_exports_private_fields() {
        let f = Fixture::new();
        let path = f.path().with_file_name("theme.txt");
        let mut p = Profile {
            custom: CustomTheme::from_fields("Segoe UI Semibold", "#99DDAA", "#111827").unwrap(),
            wallpaper: "private_image".into(),
            brand: "private_name".into(),
            ..Default::default()
        };
        p.set_note(123, "private_note");
        p.save(&f.path()).unwrap();
        assert_eq!(Profile::load(&f.path()).unwrap(), p);
        let preset = p.preset();
        assert_eq!(preset.export_next(&path).unwrap(), path);
        assert_eq!(ThemePreset::import(&path).unwrap(), preset);
        assert!(!fs::read_to_string(&path).unwrap().contains("private"));
        let next = Profile::default().preset().export_next(&path).unwrap();
        assert_eq!(next, path.with_file_name("theme-2.txt"));
        assert_eq!(ThemePreset::import(&path).unwrap(), preset);
        assert_eq!(
            ThemePreset::import(&next).unwrap(),
            Profile::default().preset()
        );
        for invalid in [
            "RustSteamTheme/2\t1\t1\t2\t1\t1\t1\tC:\\Font\t#FFCCAA\t#19181A",
            "RustSteamTheme/2\t1\t1\t2\t1\t1\t1\tFont\t#000000\t#19181A",
            "RustSteamTheme/2\t1\t1\t2\t1\t1\t1\tFont\t#FFCCAA\t#eeeeee",
            "RustSteamTheme/2\t1\t1\t2\t1\t1\t1\tFont\t#FFCCAA\t#19181A\textra",
        ] {
            fs::write(&next, invalid).unwrap();
            assert!(ThemePreset::import(&next).is_err());
        }
    }

    #[test]
    fn theme_transfer_and_legacy_preferences() {
        let legacy =
            Profile::parse("RustSteam/1\t5\t2\t1\t0\ttrue\tfalse\nfavorites\t42\nhidden\nend\n")
                .unwrap();
        assert_eq!(legacy.style, Style::default());
        assert!(legacy.favorites.contains(&42));
        let fixture = Fixture::new();
        let path = fixture.path().with_file_name("theme.txt");
        let preset = ThemePreset {
            style: Style {
                font: 7,
                background: 1,
                spacing: 2,
                density: 1,
            },
            ..legacy.preset()
        };
        preset.export(&path).unwrap();
        assert_eq!(
            legacy.preset().export(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(ThemePreset::import(&path).unwrap(), preset);
        for bad in [
            "RustSteamTheme/2\t1\t0\t0\t0\t0\t0",
            "RustSteamTheme/1\t6\t0\t0\t0\t0\t0",
            "RustSteamTheme/1\t1\t0\t8\t0\t0\t0",
            "RustSteamTheme/1\t1\t0\t0\t3\t0\t0",
            "RustSteamTheme/1\t1\t0\t0\t0\t0",
            "RustSteamTheme/1\t1\t0\t0\t0\t0\t0\nextra",
            &"0".repeat(257),
        ] {
            fs::write(&path, bad).unwrap();
            assert!(ThemePreset::import(&path).is_err());
        }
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
            valid.replace("end", "note\t2\tA\nnote-done\t2\tB\nend"),
            valid.replace("end", "note-done\t2\t \nend"),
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
