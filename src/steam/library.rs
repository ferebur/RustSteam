//! Parsing of Steam's `libraryfolders.vdf`.
//!
//! The file uses the KeyValues (VDF) format. The current layout puts all
//! libraries under a `"libraryfolders"` key; each library is an object with a
//! `"path"` field (other fields such as `"label"` are ignored here):
//!
//! ```text
//! "libraryfolders"
//! {
//!     "0"
//!     {
//!         "path"   "C:\\Steam"
//!         "label"  ""
//!     }
//! }
//! ```
//!
//! Older files stored paths directly under numeric keys, either at the root
//! (`"1" "D:\\Path"`) or inside the `"libraryfolders"` object. Both shapes are
//! accepted.
//!
//! Everything in this module is pure: parsing works on a `&str` only, with no
//! filesystem or registry access.

use std::fmt;
use std::path::PathBuf;

const LIBRARY_FOLDERS_KEY: &str = "libraryfolders";
const PATH_KEY: &str = "path";

/// Error returned when a VDF file cannot be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The input ended in the middle of a value.
    UnexpectedEof,
    /// A character is not valid at the current position.
    UnexpectedChar(char),
    /// Neither a `"libraryfolders"` object nor legacy numeric entries were found.
    MissingRootKey,
    /// A known key is present but its value has an unsupported shape.
    InvalidEntry(&'static str),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::UnexpectedEof => write!(f, "unexpected end of input"),
            ParseError::UnexpectedChar(ch) => write!(f, "unexpected character {ch:?}"),
            ParseError::MissingRootKey => write!(f, "missing root key"),
            ParseError::InvalidEntry(what) => write!(f, "invalid entry: {what}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// A parsed VDF value: a string or a nested object of entries.
#[derive(Debug)]
enum Value {
    Str(String),
    Obj(Vec<(String, Value)>),
}

impl Value {
    fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(value) => Some(value),
            Value::Obj(_) => None,
        }
    }
}

/// A lexical token. Commas are skipped by the tokenizer like whitespace.
#[derive(Debug)]
pub(crate) enum Token {
    OpenBrace,
    CloseBrace,
    Str(String),
}

/// Parses the content of `libraryfolders.vdf` and returns the library paths
/// in file order.
///
/// Accepts the current format (a case-insensitive `"libraryfolders"` key whose
/// value is an object of objects with a `"path"` field) and the older flat
/// format (numeric keys mapped directly to path strings, at the root or inside
/// the `"libraryfolders"` object). Only `path` values are extracted; every
/// other field is ignored.
pub fn parse_library_folders(vdf: &str) -> Result<Vec<PathBuf>, ParseError> {
    let tokens = tokenize(vdf)?;
    let root = parse_root(&tokens)?;

    // Current format: "libraryfolders" { "N" { "path" "..." } ... }
    for (key, value) in &root {
        if key.eq_ignore_ascii_case(LIBRARY_FOLDERS_KEY) {
            return match value {
                Value::Obj(entries) => Ok(collect_paths(entries)),
                Value::Str(_) => Err(ParseError::InvalidEntry(
                    "\"libraryfolders\" must map to an object",
                )),
            };
        }
    }

    // Legacy flat format: "1" "D:\\SteamLibrary" directly at the root.
    let paths: Vec<PathBuf> = root
        .iter()
        .filter(|(key, _)| is_numeric_key(key))
        .filter_map(|(_, value)| value.as_str().map(PathBuf::from))
        .collect();
    if paths.is_empty() {
        Err(ParseError::MissingRootKey)
    } else {
        Ok(paths)
    }
}

/// Extracts `path` values from the entries of a `"libraryfolders"` object.
/// Entries that are objects without a `"path"` field are skipped.
fn collect_paths(entries: &[(String, Value)]) -> Vec<PathBuf> {
    entries
        .iter()
        .filter_map(|(_, value)| match value {
            Value::Obj(fields) => fields
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(PATH_KEY))
                .and_then(|(_, value)| value.as_str())
                .map(PathBuf::from),
            Value::Str(path) => Some(PathBuf::from(path)),
        })
        .collect()
}

fn is_numeric_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit())
}

/// Splits VDF text into tokens, unescaping quoted strings.
pub(crate) fn tokenize(input: &str) -> Result<Vec<Token>, ParseError> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                tokens.push(Token::OpenBrace);
                i += 1;
            }
            b'}' => {
                tokens.push(Token::CloseBrace);
                i += 1;
            }
            b',' | b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'"' => {
                let (value, next) = read_string(input, i + 1)?;
                tokens.push(Token::Str(value));
                i = next;
            }
            _ => {
                let ch = input[i..]
                    .chars()
                    .next()
                    .expect("slice starts inside the string");
                return Err(ParseError::UnexpectedChar(ch));
            }
        }
    }
    Ok(tokens)
}

/// Reads a quoted string starting just after the opening quote at `start`.
/// Returns the unescaped value and the byte index just after the closing
/// quote. The escapes `\\`, `\"`, `\n`, `\r`, `\t` are resolved; any other
/// escape keeps the character that follows the backslash.
fn read_string(input: &str, start: usize) -> Result<(String, usize), ParseError> {
    let bytes = input.as_bytes();
    let mut value = String::new();
    let mut i = start;
    loop {
        if i >= bytes.len() {
            return Err(ParseError::UnexpectedEof);
        }
        match bytes[i] {
            b'"' => return Ok((value, i + 1)),
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    return Err(ParseError::UnexpectedEof);
                }
                match bytes[i] {
                    b'\\' => {
                        value.push('\\');
                        i += 1;
                    }
                    b'"' => {
                        value.push('"');
                        i += 1;
                    }
                    b'n' => {
                        value.push('\n');
                        i += 1;
                    }
                    b'r' => {
                        value.push('\r');
                        i += 1;
                    }
                    b't' => {
                        value.push('\t');
                        i += 1;
                    }
                    _ => {
                        let ch = input[i..]
                            .chars()
                            .next()
                            .expect("slice starts inside the string");
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            _ => {
                let ch = input[i..]
                    .chars()
                    .next()
                    .expect("slice starts inside the string");
                value.push(ch);
                i += ch.len_utf8();
            }
        }
    }
}

/// Parses the file root. Accepts both a bare sequence of key/value pairs (the
/// usual Steam layout) and an object wrapped in braces.
fn parse_root(tokens: &[Token]) -> Result<Vec<(String, Value)>, ParseError> {
    let mut pos = 0;
    if matches!(tokens.first(), Some(Token::OpenBrace)) {
        parse_object(tokens, &mut pos)
    } else {
        parse_entries(tokens, &mut pos, false)
    }
}

/// Parses a brace-delimited object; `tokens[*pos]` must be the opening brace.
fn parse_object(tokens: &[Token], pos: &mut usize) -> Result<Vec<(String, Value)>, ParseError> {
    *pos += 1;
    parse_entries(tokens, pos, true)
}

/// Parses key/value pairs until the end of input or, when `in_object` is set,
/// until the closing brace.
fn parse_entries(
    tokens: &[Token],
    pos: &mut usize,
    in_object: bool,
) -> Result<Vec<(String, Value)>, ParseError> {
    let mut entries = Vec::new();
    loop {
        match tokens.get(*pos) {
            None if in_object => return Err(ParseError::UnexpectedEof),
            None => return Ok(entries),
            Some(Token::CloseBrace) if in_object => {
                *pos += 1;
                return Ok(entries);
            }
            Some(Token::CloseBrace) => return Err(ParseError::UnexpectedChar('}')),
            Some(Token::OpenBrace) => return Err(ParseError::UnexpectedChar('{')),
            Some(Token::Str(key)) => {
                let key = key.clone();
                *pos += 1;
                let value = parse_value(tokens, pos)?;
                entries.push((key, value));
            }
        }
    }
}

/// Parses a single value: a string or a nested object.
fn parse_value(tokens: &[Token], pos: &mut usize) -> Result<Value, ParseError> {
    match tokens.get(*pos) {
        None => Err(ParseError::UnexpectedEof),
        Some(Token::Str(value)) => {
            *pos += 1;
            Ok(Value::Str(value.clone()))
        }
        Some(Token::OpenBrace) => Ok(Value::Obj(parse_object(tokens, pos)?)),
        Some(Token::CloseBrace) => Err(ParseError::UnexpectedChar('}')),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_library_folders, ParseError};
    use std::path::PathBuf;

    #[test]
    fn parses_single_library() {
        let vdf = r#""libraryfolders"
{
    "0"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
        "label"       ""
        "apps"        {}
    }
}"#;
        assert_eq!(
            parse_library_folders(vdf),
            Ok(vec![PathBuf::from(r"C:\Program Files (x86)\Steam")])
        );
    }

    #[test]
    fn parses_multiple_libraries_in_mixed_formats() {
        // Case-insensitive root key, a flat string entry and modern objects
        // with extra fields that must be ignored.
        let vdf = r#""LibraryFolders"
{
    "1" "D:\\SteamLibrary"
    "2"
    {
        "path"  "E:\\Games\\Steam"
        "label" "Games"
    }
    "3"
    {
        "path" "F:\\Another Library"
        "contentid" "12345"
    }
}"#;
        assert_eq!(
            parse_library_folders(vdf).unwrap(),
            vec![
                PathBuf::from(r"D:\SteamLibrary"),
                PathBuf::from(r"E:\Games\Steam"),
                PathBuf::from(r"F:\Another Library"),
            ]
        );
    }

    #[test]
    fn rejects_broken_file() {
        // The file ends while an object is still open.
        let vdf = r#""libraryfolders"
{
    "0"
    {
        "path" "C:\\Steam"
"#;
        assert_eq!(parse_library_folders(vdf), Err(ParseError::UnexpectedEof));
    }
}
