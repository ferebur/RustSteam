//! Pending discoveries stay separate from approved shortcuts in profile.txt.
//! Only the selected volume is restored. Never run an EXE or rescan the tree.
use super::{path_key, Candidate, Fingerprint};
use crate::profile::{check_size, read_text, Profile};
use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

const HEADER: &str = "RustSteamScan/1";

fn cache_file(profile: &Path, root: &Path) -> io::Result<PathBuf> {
    let name = root.as_os_str().as_encoded_bytes();
    let Some(&drive) = name.first().filter(|c| c.is_ascii_alphabetic()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if !root.is_absolute() || name.get(1) != Some(&b':') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(profile.with_added_extension(format!("scan-{}", drive.to_ascii_uppercase() as char)))
}

/// Replace the snapshot only after a completed scan. A failed write leaves
/// the previous snapshot intact, including if the user closes the app.
pub fn save(profile: &Path, root: &Path, games: &[Candidate]) -> io::Result<()> {
    let path = cache_file(profile, root)?;
    Profile::write_atomic(&path, false, |file| {
        let mut out = BufWriter::new(file);
        writeln!(out, "{HEADER}")?;
        for game in games {
            let exe = game.path.to_str().ok_or(io::ErrorKind::InvalidData)?;
            if !game.path.starts_with(root) || exe.chars().any(char::is_control) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let stamp = game
                .fingerprint
                .modified_ns
                .map(|v| v.to_string())
                .unwrap_or_default();
            writeln!(
                out,
                "{}\t{}\t{stamp}\t{}\t{exe}",
                game.bytes, game.fingerprint.size, game.evidence
            )?;
        }
        writeln!(out, "end")?;
        out.flush()?;
        check_size(out.get_ref().metadata()?.len())?;
        out.get_ref().sync_all()
    })
}

fn parse(line: &str, root: &Path) -> Option<Candidate> {
    let mut fields = line.split('\t');
    let bytes = fields.next()?.parse().ok()?;
    let size = fields.next()?.parse().ok()?;
    let modified_ns = match fields.next()? {
        "" => None,
        stamp => Some(stamp.parse().ok()?),
    };
    let evidence = fields.next()?;
    let path = PathBuf::from(fields.next()?);
    if fields.next().is_some()
        || evidence.len() > 64
        || evidence.chars().any(char::is_control)
        || !path.starts_with(root)
        || !path.extension()?.eq_ignore_ascii_case("exe")
        || path
            .to_str()?
            .chars()
            .skip(2)
            .any(|c| c == ':' || c.is_control())
    {
        return None;
    }
    Some(Candidate {
        title: super::game_title(&path),
        path,
        bytes,
        evidence: evidence.to_owned(),
        fingerprint: Fingerprint { size, modified_ns },
    })
}

/// Filter already imported games and recheck metadata and every parent. The
/// explicit Add action independently verifies these again after user review.
pub fn load(profile: &Path, root: &Path, known: &[PathBuf]) -> io::Result<Vec<Candidate>> {
    let Some(text) = read_text(&cache_file(profile, root)?)? else {
        return Ok(Vec::new());
    };
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) || lines.next_back() != Some("end") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let volume = root.ancestors().last().ok_or(io::ErrorKind::InvalidInput)?;
    let mut seen: HashSet<_> = known.iter().map(|path| path_key(path)).collect();
    let mut pending = Vec::new();
    for line in lines {
        let Some(game) = parse(line, root) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if seen.insert(path_key(&game.path)) && game.verify_under(volume).is_ok() {
            pending.push(game);
        }
    }
    Ok(pending)
}
