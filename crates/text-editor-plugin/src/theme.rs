use serde::{Deserialize, Deserializer};

/// The rows of the window that the mode line of a second pane takes, with the space around it.
const ROWS_OF_A_MODE_LINE: u8 = 2;
const WIDEST: u8 = 24;
const WIDEST_EDGE: u8 = 3;

/// The theme file of a plugin. It contains only data, and the editor draws it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFile {
    /// Whether a folder listing has an icon before each name.
    #[serde(default)]
    pub icons: bool,
    pub space: ThemeSpace,
    pub dark: ThemeColors,
    pub light: ThemeColors,
}

/// The sizes in a theme, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpace {
    /// Space between the panes, and between them and the edge of the window.
    pub gap: u8,
    /// Space between the edge of a pane and its rows.
    pub pad: u8,
    /// Corner radius of a pane.
    pub corner: u8,
    /// Corner radius of a list and of the current line.
    pub round: u8,
    /// Height of a row.
    pub line: u8,
    /// Height of a mode line and of the minibuffer.
    pub bar: u8,
    /// Width of the soft shadow around the completion list.
    #[serde(default)]
    pub shadow: u8,
    /// Width of the beveled edge of each pane, of its mode line and of the completion list.
    #[serde(default)]
    pub edge: u8,
}

/// The colors of the dark or of the light version of a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ThemeColors {
    /// The background between the panes.
    pub window: Rgb,
    /// The background of a pane and of the minibuffer.
    pub page: Rgb,
    pub text: Rgb,
    /// Secondary text, such as line numbers.
    pub quiet: Rgb,
    /// The background of the current line.
    pub line: Rgb,
    pub selection: Rgb,
    /// The background of the matches of a search, and of the match at the cursor.
    pub found: Rgb,
    pub found_now: Rgb,
    /// The mode line of the pane with the keyboard focus, and of the other one.
    pub bar: Rgb,
    pub idle_bar: Rgb,
    /// The background of the completion list.
    pub list: Rgb,
    pub divider: Rgb,
    #[serde(default)]
    pub edge: Option<ThemeEdge>,
    /// The light at the bottom of the minibuffer while a question there waits for an answer.
    #[serde(default)]
    pub glow: Option<Rgb>,
    pub error: Rgb,
    pub warning: Rgb,
    /// The icon of a folder.
    pub accent: Rgb,
    pub keyword: Rgb,
    pub r#type: Rgb,
    pub function: Rgb,
    pub string: Rgb,
    pub constant: Rgb,
    pub comment: Rgb,
}

/// The colors of a beveled edge, with the light from the top left. The text of a pane is in a sunken
/// area, and a mode line and the completion list are raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeEdge {
    pub lit: Rgb,
    pub shaded: Rgb,
}

/// A color, written as `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        let text = String::deserialize(source)?;
        let digits = text.strip_prefix('#').filter(|digits| {
            digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        });
        let number = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
        let [_, red, green, blue] = number.map(u32::to_be_bytes).ok_or_else(|| {
            serde::de::Error::custom(format!("{text:?} is not a color such as #1d1d20"))
        })?;
        Ok(Self(red, green, blue))
    }
}

impl ThemeFile {
    pub fn read(text: &str) -> Result<Self, String> {
        let theme: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        let ThemeSpace { gap, pad, corner, round, line, bar, shadow, edge } = theme.space;
        if [gap, pad, corner, round, shadow].into_iter().any(|size| size > WIDEST) {
            return Err(format!(
                "a gap, pad, corner, round or shadow of its theme is over {WIDEST}"
            ));
        }
        if [theme.dark, theme.light].iter().any(|colors| colors.edge.is_some() != (edge > 0)) {
            return Err("an edge of its theme needs a width and colors for both versions".into());
        }
        if edge > WIDEST_EDGE || edge > pad {
            return Err(format!("the edge of its theme is over {WIDEST_EDGE} or over the pad"));
        }
        if edge > 0 && corner.max(round) > 0 {
            return Err("an edge of its theme needs a corner and a round of 0".into());
        }
        if !(16..=40).contains(&line) || bar < line {
            return Err("a line of its theme must be 16 to 40 high, and a bar not lower".into());
        }
        // The editor leaves this many rows free for the mode line of a second pane.
        if u16::from(gap) + u16::from(pad) + u16::from(bar) > u16::from(line * ROWS_OF_A_MODE_LINE)
        {
            return Err("the gap, pad and bar of its theme are higher than two lines".into());
        }
        Ok(theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADWAITA: &str = include_str!("../../../plugins/themes/adwaita/theme.toml");
    const BEVEL: &str = include_str!("../../../plugins/themes/bevel/theme.toml");

    #[test]
    fn a_theme_is_read() {
        let theme = ThemeFile::read(ADWAITA).unwrap();
        assert!(theme.icons && theme.space.gap > 0);
        assert_eq!(theme.light.page, Rgb(255, 255, 255));
        assert_ne!(theme.dark, theme.light);
    }

    #[test]
    fn a_theme_can_be_without_a_shadow_and_a_glow() {
        let is_old = |line: &&str| !line.starts_with("shadow") && !line.starts_with("glow");
        let old = ADWAITA.lines().filter(is_old).collect::<Vec<_>>().join("\n");
        let (theme, new) = (ThemeFile::read(&old).unwrap(), ThemeFile::read(ADWAITA).unwrap());
        assert_eq!((theme.space.shadow, theme.dark.glow, theme.light.glow), (0, None, None));
        assert!(new.space.shadow > 0 && new.dark.glow.is_some() && new.light.glow.is_some());
        let wide = ADWAITA.replace("shadow = 1", "shadow = 25 # ");
        assert!(ThemeFile::read(&wide).unwrap_err().contains("over 24"));
    }

    #[test]
    fn a_color_has_six_digits() {
        for color in ["", "#", "ffffff", "#fff", "#fffffff", "#ggffff", "#+fffff", "white"] {
            let text = ADWAITA.replace("page = \"#ffffff\"", &format!("page = \"{color}\""));
            assert_ne!(text, ADWAITA);
            let error = ThemeFile::read(&text).unwrap_err();
            assert_eq!(error, format!("{color:?} is not a color such as #1d1d20"));
        }
    }

    #[test]
    fn an_edge_has_a_width_and_colors() {
        let read = |from: &str, to: &str| {
            let text = BEVEL.replace(from, to);
            assert_ne!(text, BEVEL, "{from}");
            ThemeFile::read(&text)
        };
        assert!(ThemeFile::read(BEVEL).unwrap().light.edge.is_some());
        assert!(read("edge = 2", "edge = 3").is_ok());
        // Neither a width without colors, nor colors without a width.
        assert!(read("edge = {", "glow = \"#808080\" # {").is_err());
        let dark = "edge = { lit = \"#767676\", shaded = \"#000000\" }";
        assert!(read(dark, "").unwrap_err().contains("both versions"));
        assert!(read("edge = 2", "edge = 0").unwrap_err().contains("both versions"));
        // An edge that is too wide, that covers the text, or that has round corners.
        assert!(read("edge = 2", "edge = 4").is_err());
        assert!(read("pad = 4", "pad = 1").is_err());
        assert!(read("corner = 0", "corner = 6").is_err());
        assert!(read("round = 0", "round = 6").is_err());
    }

    #[test]
    fn the_sizes_leave_room_for_the_text() {
        let with = |sizes: [u8; 6]| {
            let names = ["gap", "pad", "corner", "round", "line", "bar"];
            let sizes = names.iter().zip(sizes).map(|(name, size)| format!("{name} = {size}\n"));
            let colors = &ADWAITA[ADWAITA.find("[dark]").unwrap()..];
            ThemeFile::read(&format!("[space]\n{}{colors}", sizes.collect::<String>()))
        };
        assert!(with([0, 0, 0, 0, 20, 24]).is_ok());
        assert!(with([6, 6, 12, 6, 20, 28]).is_ok());
        for sizes in [
            [25, 0, 0, 0, 40, 40],
            [0, 0, 255, 0, 20, 24],
            [0, 0, 0, 0, 15, 24],
            [0, 0, 0, 0, 41, 41],
            [0, 0, 0, 0, 24, 20],
            [6, 7, 0, 0, 20, 28],
            [24, 24, 0, 0, 20, 255],
        ] {
            assert!(with(sizes).is_err(), "{sizes:?}");
        }
    }
}
