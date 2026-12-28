//! Built-in and custom REPL theme palettes mapped onto `terminalui::Theme`.

use super::types::{ConfigError, ThemeOverrides, UiConfig};
use ratatui::style::Color;
use terminalui::Theme;

/// Built-in REPL theme names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeName {
    /// Deep slate dark theme (default).
    Dark,
    /// High-legibility daylight theme.
    Light,
    /// Warm paper-like bone theme.
    Bone,
    /// True-black OLED theme.
    Amoled,
}

impl ThemeName {
    /// Canonical lowercase theme identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Bone => "bone",
            Self::Amoled => "amoled",
        }
    }

    /// Parses one built-in theme name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "bone" => Some(Self::Bone),
            "amoled" => Some(Self::Amoled),
            _ => None,
        }
    }

    /// Concrete `terminalui::Theme` palette for this built-in theme.
    #[must_use]
    pub const fn palette(self) -> Theme {
        match self {
            Self::Dark => Theme {
                background: Color::Rgb(18, 20, 26),
                foreground: Color::Rgb(235, 238, 245),
                primary: Color::Rgb(96, 130, 250),
                secondary: Color::Rgb(42, 46, 58),
                muted: Color::Rgb(118, 126, 146),
                accent: Color::Rgb(56, 189, 248),
                destructive: Color::Rgb(239, 68, 68),
                success: Color::Rgb(34, 197, 94),
                warning: Color::Rgb(245, 158, 11),
                border: Color::Rgb(58, 64, 80),
                ring: Color::Rgb(96, 130, 250),
                border_set: Color::Rgb(58, 64, 80),
            },
            Self::Light => Theme {
                background: Color::Rgb(248, 249, 251),
                foreground: Color::Rgb(24, 28, 36),
                primary: Color::Rgb(37, 99, 235),
                secondary: Color::Rgb(228, 232, 240),
                muted: Color::Rgb(100, 110, 128),
                accent: Color::Rgb(14, 116, 144),
                destructive: Color::Rgb(220, 38, 38),
                success: Color::Rgb(22, 163, 74),
                warning: Color::Rgb(217, 119, 6),
                border: Color::Rgb(203, 210, 222),
                ring: Color::Rgb(37, 99, 235),
                border_set: Color::Rgb(203, 210, 222),
            },
            Self::Bone => Theme {
                background: Color::Rgb(242, 236, 225),
                foreground: Color::Rgb(44, 38, 31),
                primary: Color::Rgb(146, 78, 44),
                secondary: Color::Rgb(226, 218, 203),
                muted: Color::Rgb(120, 108, 92),
                accent: Color::Rgb(74, 118, 110),
                destructive: Color::Rgb(185, 48, 48),
                success: Color::Rgb(58, 122, 68),
                warning: Color::Rgb(186, 118, 26),
                border: Color::Rgb(198, 188, 170),
                ring: Color::Rgb(146, 78, 44),
                border_set: Color::Rgb(198, 188, 170),
            },
            Self::Amoled => Theme {
                background: Color::Rgb(0, 0, 0),
                foreground: Color::Rgb(240, 242, 246),
                primary: Color::Rgb(110, 150, 255),
                secondary: Color::Rgb(22, 24, 30),
                muted: Color::Rgb(124, 130, 144),
                accent: Color::Rgb(64, 210, 255),
                destructive: Color::Rgb(255, 84, 84),
                success: Color::Rgb(52, 211, 120),
                warning: Color::Rgb(255, 184, 48),
                border: Color::Rgb(42, 46, 56),
                ring: Color::Rgb(110, 150, 255),
                border_set: Color::Rgb(42, 46, 56),
            },
        }
    }
}

/// Lists all built-in and configured custom theme names.
#[must_use]
pub fn theme_suggestions(ui: &UiConfig) -> Vec<String> {
    let mut names = vec![
        "dark".to_owned(),
        "light".to_owned(),
        "bone".to_owned(),
        "amoled".to_owned(),
    ];
    for key in ui.themes.keys() {
        if !names.iter().any(|existing| existing == key) {
            names.push(key.clone());
        }
    }
    names
}

/// Resolves a theme name against built-in palettes and custom overrides in `ui`.
///
/// # Errors
/// Returns [`ConfigError::UnknownTheme`] or [`ConfigError::InvalidColor`].
pub fn resolve_theme(ui: &UiConfig, name: &str) -> Result<Theme, ConfigError> {
    if let Some(overrides) = ui.themes.get(name) {
        let base =
            ThemeName::parse(name).map_or_else(|| ThemeName::Dark.palette(), ThemeName::palette);
        return apply_overrides(base, overrides);
    }
    ThemeName::parse(name)
        .map(ThemeName::palette)
        .ok_or_else(|| ConfigError::UnknownTheme {
            name: name.to_owned(),
        })
}

fn apply_overrides(mut base: Theme, overrides: &ThemeOverrides) -> Result<Theme, ConfigError> {
    let apply = |slot: &mut Color, raw: &Option<String>| -> Result<(), ConfigError> {
        if let Some(value) = raw {
            *slot = parse_hex_color(value)?;
        }
        Ok(())
    };
    apply(&mut base.background, &overrides.background)?;
    apply(&mut base.foreground, &overrides.foreground)?;
    apply(&mut base.primary, &overrides.primary)?;
    apply(&mut base.secondary, &overrides.secondary)?;
    apply(&mut base.muted, &overrides.muted)?;
    apply(&mut base.accent, &overrides.accent)?;
    apply(&mut base.destructive, &overrides.destructive)?;
    apply(&mut base.success, &overrides.success)?;
    apply(&mut base.warning, &overrides.warning)?;
    apply(&mut base.border, &overrides.border)?;
    base.ring = base.primary;
    base.border_set = base.border;
    Ok(base)
}

fn parse_hex_color(value: &str) -> Result<Color, ConfigError> {
    let hex = value
        .strip_prefix('#')
        .ok_or_else(|| ConfigError::InvalidColor {
            value: value.to_owned(),
        })?;
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(ConfigError::InvalidColor {
            value: value.to_owned(),
        });
    }
    let r = u8::from_str_radix(
        hex.get(0..2).ok_or_else(|| ConfigError::InvalidColor {
            value: value.to_owned(),
        })?,
        16,
    )
    .map_err(|_| ConfigError::InvalidColor {
        value: value.to_owned(),
    })?;
    let g = u8::from_str_radix(
        hex.get(2..4).ok_or_else(|| ConfigError::InvalidColor {
            value: value.to_owned(),
        })?,
        16,
    )
    .map_err(|_| ConfigError::InvalidColor {
        value: value.to_owned(),
    })?;
    let b = u8::from_str_radix(
        hex.get(4..6).ok_or_else(|| ConfigError::InvalidColor {
            value: value.to_owned(),
        })?,
        16,
    )
    .map_err(|_| ConfigError::InvalidColor {
        value: value.to_owned(),
    })?;
    Ok(Color::Rgb(r, g, b))
}
