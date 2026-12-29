//! Portable overrides. A family is a name, never a font file or a URL.
//! Keep legacy indices as safe fallbacks for other machines.
use std::io;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomTheme {
    pub family: String,
    pub accent: Option<u32>,
    pub canvas: Option<u32>,
}

pub fn valid_family(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.encode_utf16().count() < 32
        && !name.starts_with('@')
        && !name.contains(['/', '\\', ':', '<', '>', '|', '"', '?', '*'])
        && !name.chars().any(char::is_control)
}

pub fn hex(value: u32) -> String {
    format!("#{value:06X}")
}

fn parse(input: &str) -> Option<u32> {
    let text = input.strip_prefix('#').unwrap_or(input);
    if text.len() != 6 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(text, 16).ok()
}

fn luminance(rgb: u32) -> f64 {
    let channel = |shift: u32| {
        let v = f64::from((rgb >> shift) & 255) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

impl CustomTheme {
    pub fn from_fields(family: &str, accent: &str, canvas: &str) -> Result<Self, &'static str> {
        fn color(input: &str) -> Result<Option<u32>, &'static str> {
            if input.is_empty() {
                Ok(None)
            } else {
                parse(input)
                    .map(Some)
                    .ok_or("Введите шесть цифр HEX, например #75D7C4.")
            }
        }
        let theme = Self {
            family: family.to_owned(),
            accent: color(accent)?,
            canvas: color(canvas)?,
        };
        theme.validate()?;
        Ok(theme)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.family.is_empty() && !valid_family(&self.family) {
            return Err("Выберите семейство шрифта из списка.");
        }
        // The client's foreground text and button ink stay light and dark
        // respectively. Leave contrast headroom for the elevated surfaces.
        if self
            .canvas
            .is_some_and(|c| c > 0xffffff || luminance(c) > 0.025)
        {
            return Err("Выберите более тёмный фон для светлого текста.");
        }
        if self
            .accent
            .is_some_and(|c| c > 0xffffff || luminance(c) < 0.37)
        {
            return Err("Сделайте акцент светлее, чтобы подписи читались.");
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> String {
        format!(
            "{}\t{}\t{}",
            self.family,
            self.accent.map(hex).unwrap_or_default(),
            self.canvas.map(hex).unwrap_or_default()
        )
    }

    pub(crate) fn decode(input: &str) -> io::Result<Self> {
        let mut fields = input.split('\t');
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(family), Some(accent), Some(canvas), None) => {
                Self::from_fields(family, accent, canvas)
                    .map_err(|_| io::ErrorKind::InvalidData.into())
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_allow_tinted_dark_surfaces_and_keep_legible_contrast() {
        let theme = CustomTheme::from_fields("Segoe UI Variable", "77ddbf", "#181623").unwrap();
        assert_eq!(theme.accent, Some(0x77ddbf));
        assert_eq!(theme.encode(), "Segoe UI Variable\t#77DDBF\t#181623");
        assert_eq!(CustomTheme::decode(&theme.encode()).unwrap(), theme);
        for (accent, canvas) in [
            ("#404040", "#131516"),
            ("#ffffff", "#eeeeee"),
            ("#xyz123", ""),
            ("00", ""),
            ("", "00000000"),
        ] {
            assert!(CustomTheme::from_fields("", accent, canvas).is_err());
        }
        for family in [
            "@SimSun",
            " spaced",
            "x\ty",
            "x\ny",
            "https://font",
            r"C:\font.ttf",
            &"a".repeat(32),
        ] {
            assert!(CustomTheme::from_fields(family, "", "").is_err());
        }
    }
}
