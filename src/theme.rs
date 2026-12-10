use ratatui::style::Color;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceConfig {
    pub color: String,
    pub show_folders: bool,
    pub show_cava: bool,
    pub show_queue: bool,
}

impl Default for InterfaceConfig {
    fn default() -> Self {
        Self {
            color: "auto".into(),
            show_folders: true,
            show_cava: true,
            show_queue: true,
        }
    }
}

impl InterfaceConfig {
    pub fn colors_disabled(&self, no_color: bool, term: Option<&str>) -> (bool, Option<String>) {
        match self.color.as_str() {
            "auto" => (
                no_color || term.is_some_and(|term| term.eq_ignore_ascii_case("dumb")),
                None,
            ),
            "always" => (false, None),
            "never" => (true, None),
            value => (
                no_color || term.is_some_and(|term| term.eq_ignore_ascii_case("dumb")),
                Some(format!(
                    "interface.color: unknown mode `{value}`; using auto"
                )),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub preset: String,
    pub primary: Option<String>,
    pub playing: Option<String>,
    pub warning: Option<String>,
    pub error: Option<String>,
    pub selection_fg: Option<String>,
    pub selection_bg: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: "default".into(),
            primary: None,
            playing: None,
            warning: None,
            error: None,
            selection_fg: None,
            selection_bg: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub primary: Color,
    pub playing: Color,
    pub warning: Color,
    pub error: Color,
    pub secondary: Color,
    pub dim: Color,
    pub selection_fg: Color,
    pub selection_bg: Color,
    pub mono: bool,
}

impl Default for Theme {
    fn default() -> Self {
        preset("default").unwrap()
    }
}

impl Theme {
    pub fn resolve(config: &ThemeConfig, no_color: bool, truecolor: bool) -> (Self, Vec<String>) {
        if no_color || config.preset == "mono" {
            return (preset("mono").unwrap(), Vec::new());
        }
        let mut warnings = Vec::new();
        let mut theme = preset(&config.preset).unwrap_or_else(|| {
            warnings.push(format!(
                "theme.preset: unknown preset `{}`; using default",
                config.preset
            ));
            Theme::default()
        });
        for (name, value, target) in [
            ("primary", &config.primary, &mut theme.primary),
            ("playing", &config.playing, &mut theme.playing),
            ("warning", &config.warning, &mut theme.warning),
            ("error", &config.error, &mut theme.error),
            (
                "selection_fg",
                &config.selection_fg,
                &mut theme.selection_fg,
            ),
            (
                "selection_bg",
                &config.selection_bg,
                &mut theme.selection_bg,
            ),
        ] {
            if let Some(value) = value {
                match parse_color(value, truecolor) {
                    Some(color) => *target = color,
                    None => warnings.push(format!(
                        "theme.{name}: invalid color `{value}`; using preset"
                    )),
                }
            }
        }
        (theme, warnings)
    }
}

fn preset(name: &str) -> Option<Theme> {
    Some(match name {
        "default" | "dark" => Theme {
            primary: Color::Cyan,
            playing: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,
            secondary: Color::Indexed(245),
            dim: Color::Indexed(243),
            selection_fg: Color::Reset,
            selection_bg: Color::Indexed(236),
            mono: false,
        },
        "light" => Theme {
            primary: Color::Blue,
            playing: Color::Green,
            warning: Color::Magenta,
            error: Color::Red,
            secondary: Color::DarkGray,
            dim: Color::Gray,
            selection_fg: Color::Black,
            selection_bg: Color::Cyan,
            mono: false,
        },
        "mono" => Theme {
            primary: Color::Reset,
            playing: Color::Reset,
            warning: Color::Reset,
            error: Color::Reset,
            secondary: Color::Reset,
            dim: Color::Reset,
            selection_fg: Color::Reset,
            selection_bg: Color::Reset,
            mono: true,
        },
        _ => return None,
    })
}

fn parse_color(value: &str, truecolor: bool) -> Option<Color> {
    let named = match value.to_ascii_lowercase().as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "gray" | "grey" => Some(Color::Gray),
        "white" => Some(Color::White),
        "dark_gray" | "dark_grey" => Some(Color::DarkGray),
        "reset" => Some(Color::Reset),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if let Some(index) = value
        .strip_prefix("indexed:")
        .and_then(|value| value.parse::<u8>().ok())
    {
        return Some(Color::Indexed(index));
    }
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(if truecolor {
        Color::Rgb(red, green, blue)
    } else {
        Color::Indexed(16 + 36 * (red / 51) + 6 * (green / 51) + blue / 51)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_rgb_and_degrades_without_truecolor() {
        let config = ThemeConfig {
            primary: Some("#ff0000".into()),
            ..ThemeConfig::default()
        };
        assert_eq!(
            Theme::resolve(&config, false, true).0.primary,
            Color::Rgb(255, 0, 0)
        );
        assert_eq!(
            Theme::resolve(&config, false, false).0.primary,
            Color::Indexed(196)
        );
    }
    #[test]
    fn no_color_forces_semantically_distinct_mono_mode() {
        let (theme, warnings) = Theme::resolve(&ThemeConfig::default(), true, true);
        assert!(theme.mono);
        assert!(warnings.is_empty());
    }
    #[test]
    fn interface_color_mode_handles_dumb_term_and_explicit_override() {
        assert!(
            InterfaceConfig::default()
                .colors_disabled(false, Some("dumb"))
                .0
        );
        let always = InterfaceConfig {
            color: "always".into(),
            ..InterfaceConfig::default()
        };
        assert!(!always.colors_disabled(true, Some("dumb")).0);
        let never = InterfaceConfig {
            color: "never".into(),
            ..InterfaceConfig::default()
        };
        assert!(never.colors_disabled(false, Some("xterm-256color")).0);
    }

    #[test]
    fn old_interface_config_defaults_all_panels_to_visible() {
        let config: InterfaceConfig = toml::from_str("color = 'auto'").unwrap();
        assert!(config.show_folders);
        assert!(config.show_cava);
        assert!(config.show_queue);
    }
    #[test]
    fn invalid_unicode_colors_fall_back_without_panicking() {
        for value in [
            "#aé123", "#💿12", "#１２", "#ffffffx", "#gg0000", "#", "#ééé",
        ] {
            let config = ThemeConfig {
                primary: Some(value.into()),
                ..ThemeConfig::default()
            };
            let (_, warnings) = Theme::resolve(&config, false, true);
            assert!(!warnings.is_empty(), "{value}");
        }
    }
}
