//! Appearance settings, independent of any GUI toolkit.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// An opaque sRGB color, written as `#rrggbb` in config files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl Color {
    /// Builds a color from its channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b])
    }

    /// Builds a color from a `0xrrggbb` literal.
    pub const fn hex(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        Self([r, g, b])
    }

    /// Relative luminance in `0.0..=1.0`.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = self.0.map(|c| f32::from(c) / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// Black or white, whichever reads better on top of this color.
    #[must_use]
    pub fn contrast_text(self) -> Self {
        if self.luminance() > 0.55 {
            Self::rgb(0x10, 0x12, 0x16)
        } else {
            Self::rgb(0xff, 0xff, 0xff)
        }
    }

    /// Linear blend towards `other` by `t` in `0.0..=1.0`.
    #[must_use]
    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let channel = |a: u8, b: u8| to_byte(f32::from(a) + (f32::from(b) - f32::from(a)) * t);
        Self([
            channel(self.0[0], other.0[0]),
            channel(self.0[1], other.0[1]),
            channel(self.0[2], other.0[2]),
        ])
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the u8 range first"
)]
fn to_byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl FromStr for Color {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
        let invalid = || format!("`{s}` is not a #rrggbb color");
        if hex.len() != 6 || !hex.is_ascii() {
            return Err(invalid());
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| invalid());
        Ok(Self([channel(0)?, channel(2)?, channel(4)?]))
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<Color> for String {
    fn from(color: Color) -> Self {
        color.to_string()
    }
}

/// Defines [`Palette`] and [`PaletteOverrides`] from one list of slots so they cannot drift apart.
macro_rules! palette {
    ($($slot:ident: $label:literal),* $(,)?) => {
        /// The resolved set of theme colors.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $(#[doc = $label] pub $slot: Color,)*
        }

        /// Optional per-slot replacements for a preset's colors.
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct PaletteOverrides {
            $(
                #[doc = $label]
                #[serde(skip_serializing_if = "Option::is_none")]
                pub $slot: Option<Color>,
            )*
        }

        impl PaletteOverrides {
            /// `base` with every set override applied.
            pub fn apply(&self, mut base: Palette) -> Palette {
                $(if let Some(color) = self.$slot { base.$slot = color; })*
                base
            }

            /// Each slot with its label and the color it falls back to, for settings UIs.
            pub fn slots_mut(&mut self, base: &Palette) -> Vec<Slot<'_>> {
                vec![$(Slot { label: $label, value: &mut self.$slot, fallback: base.$slot },)*]
            }
        }
    };
}

palette! {
    background: "Background",
    surface: "Surface",
    border: "Border",
    text: "Text",
    muted: "Muted text",
    accent: "Accent",
    success: "Success",
    warning: "Warning",
    danger: "Danger",
}

/// One editable palette slot.
pub struct Slot<'a> {
    /// Display name.
    pub label: &'static str,
    /// The override, if set.
    pub value: &'a mut Option<Color>,
    /// The preset's color, used when no override is set.
    pub fallback: Color,
}

impl Palette {
    /// Whether this is a dark theme.
    pub fn is_dark(&self) -> bool {
        self.background.luminance() < 0.5
    }
}

/// Built-in color schemes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    /// Cool dark grey with an orchid accent.
    #[default]
    Midnight,
    /// Neutral light theme.
    Daylight,
    /// Dark purple.
    Dusk,
    /// Dark green.
    Forest,
    /// Warm light theme.
    Paper,
}

impl Preset {
    /// Every preset, in display order.
    pub const ALL: [Self; 5] = [
        Self::Midnight,
        Self::Daylight,
        Self::Dusk,
        Self::Forest,
        Self::Paper,
    ];

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Midnight => "Midnight",
            Self::Daylight => "Daylight",
            Self::Dusk => "Dusk",
            Self::Forest => "Forest",
            Self::Paper => "Paper",
        }
    }

    /// The preset's colors.
    #[rustfmt::skip]
    pub fn palette(self) -> Palette {
        let colors = match self {
            Self::Midnight => [0x15171c, 0x1d2027, 0x2d323c, 0xe6e8ee, 0x8b93a3, 0xe785ff, 0x5cc98a, 0xe8b04b, 0xef6b6b],
            Self::Daylight => [0xf4f5f8, 0xffffff, 0xdadee6, 0x1d2330, 0x667085, 0x2f6fde, 0x1f9d5a, 0xb7791f, 0xd64545],
            Self::Dusk     => [0x1a1622, 0x231e2e, 0x372f48, 0xece8f5, 0x9a93ad, 0xb48efa, 0x6fd3a2, 0xf0b860, 0xf27a8c],
            Self::Forest   => [0x131916, 0x1a221e, 0x2a3631, 0xe3ece7, 0x8aa196, 0x5fd3a0, 0x8fd16a, 0xe6c15a, 0xe9776b],
            Self::Paper    => [0xf6f1e9, 0xfffcf7, 0xe4d9c6, 0x2b2620, 0x7a6f62, 0xc2621d, 0x3f8f4a, 0xa8741a, 0xc23b3b],
        };
        let [background, surface, border, text, muted, accent, success, warning, danger] = colors.map(Color::hex);
        Palette { background, surface, border, text, muted, accent, success, warning, danger }
    }
}

/// Typefaces for interface text, all bundled with upgr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Font {
    /// Atkinson Hyperlegible Next: open letters that are hard to mistake for each other.
    #[default]
    Hyperlegible,
    /// Geist: compact and geometric.
    Geist,
    /// Instrument Sans: warm, with slightly narrow letters.
    Instrument,
}

impl Font {
    /// Every font, in display order.
    pub const ALL: [Self; 3] = [Self::Hyperlegible, Self::Geist, Self::Instrument];

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Hyperlegible => "Atkinson Hyperlegible",
            Self::Geist => "Geist",
            Self::Instrument => "Instrument Sans",
        }
    }
}

/// Typefaces for commands and output, all bundled with upgr.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeFont {
    /// Atkinson Hyperlegible Mono.
    #[default]
    Hyperlegible,
    /// Geist Mono.
    Geist,
}

impl CodeFont {
    /// Every code font, in display order.
    pub const ALL: [Self; 2] = [Self::Hyperlegible, Self::Geist];

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Hyperlegible => "Atkinson Hyperlegible Mono",
            Self::Geist => "Geist Mono",
        }
    }
}

/// How large text is drawn, independent of the interface scale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    /// A little smaller than usual.
    Small,
    /// The size the interface is designed around.
    #[default]
    Default,
    /// A little larger.
    Large,
    /// Clearly larger.
    Larger,
}

impl TextSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 4] = [Self::Small, Self::Default, Self::Large, Self::Larger];

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Default => "Default",
            Self::Large => "Large",
            Self::Larger => "Larger",
        }
    }

    /// How much text is scaled.
    pub fn factor(self) -> f32 {
        match self {
            Self::Small => 0.9,
            Self::Default => 1.0,
            Self::Large => 1.12,
            Self::Larger => 1.25,
        }
    }
}

/// Appearance settings for the GUI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    /// Base color scheme.
    pub preset: Preset,
    /// Interface zoom factor.
    pub scale: f32,
    /// Corner radius of widgets, in points.
    pub radius: u8,
    /// Tighter spacing for more content on screen.
    pub compact: bool,
    /// Typeface of interface text.
    pub font: Font,
    /// Typeface of commands and output.
    pub code_font: CodeFont,
    /// Size of text, on top of the interface scale.
    pub text_size: TextSize,
    /// Colors replacing the preset's.
    #[serde(skip_serializing_if = "is_default")]
    pub colors: PaletteOverrides,
}

fn is_default(overrides: &PaletteOverrides) -> bool {
    *overrides == PaletteOverrides::default()
}

impl ThemeConfig {
    /// Allowed range of [`Self::scale`].
    pub const SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.6..=2.5;

    /// The preset's palette with overrides applied.
    pub fn palette(&self) -> Palette {
        self.colors.apply(self.preset.palette())
    }

    /// The zoom factor, clamped to a usable range.
    pub fn clamped_scale(&self) -> f32 {
        self.scale
            .clamp(*Self::SCALE_RANGE.start(), *Self::SCALE_RANGE.end())
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: Preset::default(),
            scale: 1.0,
            radius: 6,
            compact: false,
            font: Font::default(),
            code_font: CodeFont::default(),
            text_size: TextSize::default(),
            colors: PaletteOverrides::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_hex() {
        let color: Color = "#6ea8fe".parse().unwrap();
        assert_eq!(color, Color::rgb(0x6e, 0xa8, 0xfe));
        assert_eq!(color.to_string(), "#6ea8fe");
        assert_eq!("FFFFFF".parse::<Color>(), Ok(Color::rgb(255, 255, 255)));
        for bad in ["#fff", "#gggggg", "", "#12345678", "#ééé"] {
            assert!(bad.parse::<Color>().is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn overrides_apply_per_slot() {
        let theme = ThemeConfig {
            colors: PaletteOverrides {
                accent: Some(Color::hex(0xff0000)),
                ..PaletteOverrides::default()
            },
            ..ThemeConfig::default()
        };
        let palette = theme.palette();
        assert_eq!(palette.accent, Color::hex(0xff0000));
        assert_eq!(palette.background, Preset::Midnight.palette().background);
    }

    #[test]
    fn presets_have_readable_text() {
        for preset in Preset::ALL {
            let p = preset.palette();
            let contrast = (p.text.luminance() - p.background.luminance()).abs();
            assert!(contrast > 0.6, "{preset:?} text contrast {contrast}");
        }
        assert!(Preset::Midnight.palette().is_dark());
        assert!(!Preset::Daylight.palette().is_dark());
    }

    #[test]
    fn color_math() {
        let black = Color::hex(0);
        let white = Color::hex(0xffffff);
        assert_eq!(black.mix(white, 0.5), Color::rgb(128, 128, 128));
        assert_eq!(white.contrast_text(), Color::rgb(0x10, 0x12, 0x16));
        assert_eq!(black.contrast_text(), white);
    }

    #[test]
    fn slots_cover_every_color() {
        let mut overrides = PaletteOverrides::default();
        let base = Preset::Dusk.palette();
        let slots = overrides.slots_mut(&base);
        assert_eq!(slots.len(), 9);
        assert_eq!(slots[5].label, "Accent");
        assert_eq!(slots[5].fallback, base.accent);
    }
}
