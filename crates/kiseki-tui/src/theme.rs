// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The look: the web palette as Rust constants (both schemes of
//! `web/src/styles/theme.css`, "Graphite" dark and "Paper" light, and its
//! accents; a test compares them so the two cannot drift) and the
//! semantic layer over it (heater colour by name, state colours, the
//! stop).
//!
//! Every panel draws in the palette's 24-bit colours through a [`Theme`]
//! (a token is resolved for the scheme and accent by [`Theme::c`]); the
//! frame is then brought to the terminal's colour depth in one place,
//! [`finish`]: 256 colours (the nearest xterm index, kept readable against
//! its background), 16 (a fixed named colour per token on the terminal's
//! own background) or none (only bold, dim, reverse; the STOP chip and the
//! HALTED banner are reverse video). [`finish`] also puts plain ASCII in
//! place of box, block and braille characters when asked.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use std::collections::HashMap;

/// A palette colour: its CSS custom property and value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The custom property in `theme.css`, without `--`.
    pub name: &'static str,
    /// The value in the dark scheme.
    pub rgb: (u8, u8, u8),
}

impl Token {
    /// The dark scheme's value as a ratatui colour.
    pub const fn color(self) -> Color {
        Color::Rgb(self.rgb.0, self.rgb.1, self.rgb.2)
    }
}

macro_rules! tokens {
    ($($id:ident $name:literal $r:literal $g:literal $b:literal;)*) => {
        $(
            #[doc = concat!("`--", $name, "` (its dark value; [`Theme::c`] gives the scheme's).")]
            pub const $id: Token = Token { name: $name, rgb: ($r, $g, $b) };
        )*
        /// Every token of the dark palette, for the comparison with the CSS.
        pub const DARK: &[Token] = &[$($id),*];
    };
}

tokens! {
    BG "bg" 0x0d 0x10 0x14;
    SURFACE "surface" 0x15 0x1a 0x21;
    SURFACE_2 "surface-2" 0x1d 0x23 0x2d;
    BORDER "border" 0x2a 0x31 0x3c;
    TEXT "text" 0xe6 0xe9 0xef;
    TEXT_2 "text-2" 0xa7 0xaf 0xbd;
    TEXT_3 "text-3" 0x86 0x90 0xa0;
    GRID "grid" 0x22 0x28 0x32;
    ACCENT "accent" 0x6a 0xa5 0xff;
    ACCENT_FG "accent-fg" 0x0b 0x14 0x20;
    ACCENT_SOFT "accent-soft" 0x1b 0x2a 0x44;
    ACCENT_TEXT "accent-text" 0x9c 0xc3 0xff;
    BUSY "busy" 0x6a 0xa5 0xff;
    OK "ok" 0x4c 0xc3 0x8a;
    WARN "warn" 0xf0 0xa7 0x3a;
    FAULT "fault" 0xf4 0x6b 0x6b;
    HOT "hot" 0xff 0x9a 0x4d;
    COOL "cool" 0x6a 0xa5 0xff;
    CHAMBER "chamber" 0x7b 0xd8 0x8f;
    ESTOP "estop" 0xd1 0x34 0x38;
    SER_0 "ser-0" 0x6a 0xa5 0xff;
    SER_1 "ser-1" 0xf1 0x7f 0xb2;
    SER_2 "ser-2" 0x34 0xc6 0xb4;
    SER_3 "ser-3" 0xb2 0x93 0xf7;
    SER_4 "ser-4" 0x9f 0xcc 0x58;
    SER_5 "ser-5" 0x57 0xb8 0xe8;
    SER_6 "ser-6" 0xd3 0x9b 0xff;
    SER_7 "ser-7" 0xa4 0xac 0xba;
    RAMP_0 "ramp-0" 0x54 0x70 0xe0;
    RAMP_1 "ramp-1" 0x34 0xb3 0xa3;
    RAMP_2 "ramp-2" 0xa2 0xcf 0x4a;
    RAMP_3 "ramp-3" 0xf2 0xb5 0x44;
    RAMP_4 "ramp-4" 0xf2 0x63 0x4a;
}

/// The light scheme ("Paper", the CSS's default block), by token name.
pub const LIGHT: &[(&str, (u8, u8, u8))] = &[
    ("bg", (0xf3, 0xf4, 0xf6)),
    ("surface", (0xff, 0xff, 0xff)),
    ("surface-2", (0xee, 0xf0, 0xf3)),
    ("border", (0xd9, 0xdd, 0xe4)),
    ("text", (0x16, 0x1a, 0x22)),
    ("text-2", (0x4a, 0x52, 0x63)),
    ("text-3", (0x5f, 0x68, 0x78)),
    ("grid", (0xe7, 0xea, 0xee)),
    ("accent", (0x1d, 0x5f, 0xd6)),
    ("accent-fg", (0xff, 0xff, 0xff)),
    ("accent-soft", (0xe3, 0xec, 0xfc)),
    ("accent-text", (0x1a, 0x52, 0xb8)),
    ("busy", (0x1d, 0x5f, 0xd6)),
    ("ok", (0x15, 0x80, 0x3d)),
    ("warn", (0xb4, 0x5f, 0x00)),
    ("fault", (0xcf, 0x2b, 0x2b)),
    ("hot", (0xc2, 0x57, 0x0c)),
    ("cool", (0x1d, 0x5f, 0xd6)),
    ("chamber", (0x15, 0x80, 0x3d)),
    ("estop", (0xc6, 0x28, 0x28)),
    ("ser-0", (0x25, 0x63, 0xeb)),
    ("ser-1", (0xdb, 0x27, 0x77)),
    ("ser-2", (0x0d, 0x94, 0x88)),
    ("ser-3", (0x7c, 0x3a, 0xed)),
    ("ser-4", (0x65, 0xa3, 0x0d)),
    ("ser-5", (0x08, 0x91, 0xb2)),
    ("ser-6", (0x93, 0x33, 0xea)),
    ("ser-7", (0x47, 0x55, 0x69)),
    ("ramp-0", (0x3b, 0x4c, 0xc0)),
    ("ramp-1", (0x2a, 0x9d, 0x8f)),
    ("ramp-2", (0x8a, 0xb8, 0x33)),
    ("ramp-3", (0xe9, 0xa1, 0x2c)),
    ("ramp-4", (0xd9, 0x45, 0x2b)),
];

/// The accents other than blue (the default, the schemes' own values):
/// `--accent`, `--accent-fg`, `--accent-soft`, `--accent-text`, light
/// then dark, as `theme.css`.
#[allow(clippy::type_complexity)]
pub const ACCENTS: &[(Accent, [(u8, u8, u8); 4], [(u8, u8, u8); 4])] = &[
    (
        Accent::Violet,
        [
            (0x67, 0x41, 0xca),
            (0xff, 0xff, 0xff),
            (0xee, 0xeb, 0xff),
            (0x5c, 0x37, 0xb8),
        ],
        [
            (0xb6, 0xa8, 0xff),
            (0x0b, 0x10, 0x14),
            (0x2d, 0x29, 0x45),
            (0xc9, 0xc1, 0xff),
        ],
    ),
    (
        Accent::Teal,
        [
            (0x00, 0x80, 0x74),
            (0xff, 0xff, 0xff),
            (0xd6, 0xf7, 0xf1),
            (0x00, 0x73, 0x68),
        ],
        [
            (0x44, 0xd0, 0xc1),
            (0x0b, 0x10, 0x14),
            (0x05, 0x36, 0x31),
            (0x90, 0xdf, 0xd4),
        ],
    ),
    (
        Accent::Magenta,
        [
            (0xad, 0x2f, 0x8d),
            (0xff, 0xff, 0xff),
            (0xff, 0xe6, 0xf6),
            (0x9d, 0x26, 0x80),
        ],
        [
            (0xef, 0x89, 0xcf),
            (0x0b, 0x10, 0x14),
            (0x3e, 0x23, 0x36),
            (0xf7, 0xb1, 0xdf),
        ],
    ),
    (
        Accent::Slate,
        [
            (0x54, 0x65, 0x77),
            (0xff, 0xff, 0xff),
            (0xe9, 0xef, 0xf6),
            (0x4a, 0x5a, 0x6a),
        ],
        [
            (0xa1, 0xb3, 0xc7),
            (0x0b, 0x10, 0x14),
            (0x28, 0x2f, 0x35),
            (0xbc, 0xcd, 0xde),
        ],
    ),
];

/// The STOP chip's text: white on the stop colour (the web's, both
/// schemes).
pub const STOP_TEXT: Color = Color::Rgb(0xff, 0xff, 0xff);

/// The HALTED banner's background in the dark scheme: the fault colour
/// mixed into the surface (the mock-ups' `faultbg`), so the text stays
/// readable on it.
pub const FAULT_BG: Color = Color::Rgb(0x3a, 0x17, 0x19);

/// The amber banner's background (session down), dark scheme: the warn
/// colour mixed into the background, as [`FAULT_BG`] is for the fault
/// colour.
pub const WARN_BG: Color = Color::Rgb(0x33, 0x26, 0x10);

/// [`FAULT_BG`] of the light scheme (the fault colour at 12 % over the
/// surface).
pub const FAULT_BG_LIGHT: Color = Color::Rgb(0xf9, 0xe3, 0xe3);

/// [`WARN_BG`] of the light scheme (the warn colour at 12 % over the
/// surface).
pub const WARN_BG_LIGHT: Color = Color::Rgb(0xf6, 0xec, 0xe0);

/// Series colours in order (`--ser-0` .. `--ser-7`).
const SERIES: [Token; 8] = [SER_0, SER_1, SER_2, SER_3, SER_4, SER_5, SER_6, SER_7];

/// What a heater is, as `heaterRole` in `web/src/lib/shell/status.ts`:
/// a toolhead's heater (in `hotends`, from the toolheads' `heater`
/// relation; [`crate::panel::tool_heaters`]) an extruder; by its name,
/// `bed` or `plate` the bed, `chamber` or `enclosure` the chamber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaterRole {
    /// A hot end.
    Extruder,
    /// The bed.
    Bed,
    /// The chamber.
    Chamber,
}

/// The role of a heater; `None`: none of the known ones.
pub fn heater_role(name: &str, hotends: &[String]) -> Option<HeaterRole> {
    if hotends.iter().any(|h| h == name) {
        return Some(HeaterRole::Extruder);
    }
    let n = name.to_lowercase();
    if n.contains("bed") || n.contains("plate") {
        return Some(HeaterRole::Bed);
    }
    if n.contains("chamber") || n.contains("enclosure") {
        return Some(HeaterRole::Chamber);
    }
    None
}

/// The `i`-th series colour (`--ser-N`, repeating after eight).
pub fn series(i: usize) -> Token {
    SERIES[i % SERIES.len()]
}

/// A heater's colour (the `index`-th heater in the daemon's order;
/// `hotends` as for [`heater_role`]), as `heaterColor` in
/// `web/src/lib/shell/status.ts`.
pub fn heater_token(name: &str, index: usize, hotends: &[String]) -> Token {
    match heater_role(name, hotends) {
        Some(HeaterRole::Extruder) => HOT,
        Some(HeaterRole::Bed) => COOL,
        Some(HeaterRole::Chamber) => CHAMBER,
        None => SERIES[(index + 2) % 8],
    }
}

/// The scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scheme {
    /// "Graphite".
    #[default]
    Dark,
    /// "Paper".
    Light,
}

/// The accent (focus, the active tab, the `KISEKI` mark; never a state,
/// heater, fault or stop colour).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accent {
    /// The schemes' own (the default).
    #[default]
    Blue,
    /// Violet.
    Violet,
    /// Teal.
    Teal,
    /// Magenta.
    Magenta,
    /// Slate.
    Slate,
}

/// How many colours the terminal shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Depth {
    /// 24-bit.
    #[default]
    True,
    /// The xterm 256-colour palette.
    C256,
    /// The 16 named colours, on the terminal's own background.
    C16,
    /// No colour: bold, dim and reverse only.
    None,
}

impl Depth {
    /// The word of the flag and the settings file.
    pub fn word(self) -> &'static str {
        match self {
            Depth::True => "truecolor",
            Depth::C256 => "256",
            Depth::C16 => "16",
            Depth::None => "none",
        }
    }

    /// The depth the terminal says it has (`colour auto`): no colour when
    /// `NO_COLOR` is set and not empty; 24-bit when `COLORTERM` is
    /// `truecolor` or `24bit`; 256 when `TERM` ends in `256color`; else
    /// 16 (and none for `TERM=dumb`).
    pub fn detect(no_color: Option<&str>, colorterm: Option<&str>, term: Option<&str>) -> Depth {
        if no_color.is_some_and(|v| !v.is_empty()) {
            return Depth::None;
        }
        if colorterm.is_some_and(|c| {
            let c = c.to_ascii_lowercase();
            c == "truecolor" || c == "24bit"
        }) {
            return Depth::True;
        }
        match term {
            Some(t) if t.ends_with("256color") => Depth::C256,
            Some("dumb") => Depth::None,
            _ => Depth::C16,
        }
    }
}

impl Scheme {
    /// The word of the flag and the settings file.
    pub fn word(self) -> &'static str {
        match self {
            Scheme::Dark => "dark",
            Scheme::Light => "light",
        }
    }
}

impl Accent {
    /// Every accent, the default first.
    pub const ALL: [Accent; 5] = [
        Accent::Blue,
        Accent::Violet,
        Accent::Teal,
        Accent::Magenta,
        Accent::Slate,
    ];

    /// The word of the flag and the settings file.
    pub fn word(self) -> &'static str {
        match self {
            Accent::Blue => "blue",
            Accent::Violet => "violet",
            Accent::Teal => "teal",
            Accent::Magenta => "magenta",
            Accent::Slate => "slate",
        }
    }
}

/// The styles of one run: scheme, accent, colour depth, ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Any colour; `false`: none, only bold, dim and reverse (the same as
    /// `depth == Depth::None`, kept for the drawing code's branches).
    pub colour: bool,
    /// Dark or light.
    pub scheme: Scheme,
    /// The accent.
    pub accent: Accent,
    /// The terminal's colour depth ([`finish`] maps the frame to it).
    pub depth: Depth,
    /// Plain ASCII in place of box, block and braille characters.
    pub ascii: bool,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::dark()
    }
}

/// The xterm 256-colour palette's value of index `i` (16 to 255; the 16
/// named ones differ by terminal and are never chosen).
pub fn xterm(i: u8) -> (u8, u8, u8) {
    match i {
        16..=231 => {
            let n = i - 16;
            let l = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (l(n / 36), l((n / 6) % 6), l(n % 6))
        }
        232..=255 => {
            let g = 8 + (i - 232) * 10;
            (g, g, g)
        }
        _ => STANDARD16[usize::from(i)].1,
    }
}

/// The 16 named colours with the usual xterm values (for the nearest
/// match of a colour that is no token, and for the screens' dump).
pub const STANDARD16: [(Color, (u8, u8, u8)); 16] = [
    (Color::Black, (0, 0, 0)),
    (Color::Red, (205, 0, 0)),
    (Color::Green, (0, 205, 0)),
    (Color::Yellow, (205, 205, 0)),
    (Color::Blue, (0, 0, 238)),
    (Color::Magenta, (205, 0, 205)),
    (Color::Cyan, (0, 205, 205)),
    (Color::Gray, (229, 229, 229)),
    (Color::DarkGray, (127, 127, 127)),
    (Color::LightRed, (255, 0, 0)),
    (Color::LightGreen, (0, 255, 0)),
    (Color::LightYellow, (255, 255, 0)),
    (Color::LightBlue, (92, 92, 255)),
    (Color::LightMagenta, (255, 0, 255)),
    (Color::LightCyan, (0, 255, 255)),
    (Color::White, (255, 255, 255)),
];

/// The relative luminance of an sRGB colour (WCAG 2).
pub fn luminance(c: (u8, u8, u8)) -> f64 {
    let ch = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
}

/// The WCAG contrast ratio of two colours (1 to 21).
pub fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn dist(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).unsigned_abs();
    // Weighted towards green, as the eye is.
    2 * d(a.0, b.0).pow(2) + 4 * d(a.1, b.1).pow(2) + 3 * d(a.2, b.2).pow(2)
}

/// The nearest xterm index (16 to 255) to `c`.
pub fn nearest256(c: (u8, u8, u8)) -> u8 {
    (16..=255u8)
        .min_by_key(|i| dist(xterm(*i), c))
        .unwrap_or(16)
}

/// The nearest xterm index to `fg` whose contrast with `bg` is at least
/// `want` (the nearest of all when none is).
pub fn nearest256_readable(fg: (u8, u8, u8), bg: (u8, u8, u8), want: f64) -> u8 {
    (16..=255u8)
        .filter(|i| contrast(xterm(*i), bg) >= want)
        .min_by_key(|i| dist(xterm(*i), fg))
        .unwrap_or_else(|| nearest256(fg))
}

impl Theme {
    /// Dark, 24-bit colour, blue accent, box characters.
    pub const fn dark() -> Theme {
        Theme {
            colour: true,
            scheme: Scheme::Dark,
            accent: Accent::Blue,
            depth: Depth::True,
            ascii: false,
        }
    }

    /// No colour (only bold, dim and reverse).
    pub const fn plain() -> Theme {
        Theme {
            colour: false,
            scheme: Scheme::Dark,
            accent: Accent::Blue,
            depth: Depth::None,
            ascii: false,
        }
    }

    /// [`Theme::dark`] when `colour`, else [`Theme::plain`].
    pub const fn with_colour(colour: bool) -> Theme {
        if colour {
            Theme::dark()
        } else {
            Theme::plain()
        }
    }

    /// This theme at depth `d` (`colour` follows).
    pub const fn at_depth(mut self, d: Depth) -> Theme {
        self.depth = d;
        self.colour = !matches!(d, Depth::None);
        self
    }

    /// Colour unless `NO_COLOR` is set and not empty (24-bit otherwise).
    pub fn from_env() -> Theme {
        Theme::with_colour(std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))
    }

    /// A token's value in this scheme and accent.
    pub fn rgb(&self, t: Token) -> (u8, u8, u8) {
        let accent = ["accent", "accent-fg", "accent-soft", "accent-text"]
            .iter()
            .position(|n| *n == t.name);
        if let Some(i) = accent
            && let Some((_, light, dark)) = ACCENTS.iter().find(|a| a.0 == self.accent)
        {
            return match self.scheme {
                Scheme::Light => light[i],
                Scheme::Dark => dark[i],
            };
        }
        match self.scheme {
            Scheme::Dark => t.rgb,
            Scheme::Light => LIGHT
                .iter()
                .find(|(n, _)| *n == t.name)
                .map_or(t.rgb, |(_, v)| *v),
        }
    }

    /// A token as a colour in this scheme and accent (24-bit; [`finish`]
    /// brings the frame to the terminal's depth).
    pub fn c(&self, t: Token) -> Color {
        let (r, g, b) = self.rgb(t);
        Color::Rgb(r, g, b)
    }

    /// The glyph each line of a chart is drawn with, for its colour
    /// tokens in order: braille, except in 16 colours, where a line whose
    /// colour (in 16) an earlier line of the chart already has is drawn
    /// with another glyph (bars, then blocks, then half blocks), so that two
    /// series never look alike.
    pub fn line_markers(&self, toks: &[Token]) -> Vec<ratatui::symbols::Marker> {
        use ratatui::symbols::Marker;
        const ORDER: [Marker; 4] = [
            Marker::Braille,
            Marker::Bar,
            Marker::Block,
            Marker::HalfBlock,
        ];
        toks.iter()
            .enumerate()
            .map(|(i, t)| {
                if self.depth != Depth::C16 || !self.colour {
                    return Marker::Braille;
                }
                let c = named16(t.name);
                let before = toks[..i].iter().filter(|u| named16(u.name) == c).count();
                ORDER[before % ORDER.len()]
            })
            .collect()
    }

    /// A token's colour in 16 colours.
    pub fn c16(&self, t: Token) -> Color {
        named16(t.name)
    }

    /// The HALTED banner's background.
    pub fn fault_bg(&self) -> Color {
        match self.scheme {
            Scheme::Dark => FAULT_BG,
            Scheme::Light => FAULT_BG_LIGHT,
        }
    }

    /// The amber banner's background.
    pub fn warn_bg(&self) -> Color {
        match self.scheme {
            Scheme::Dark => WARN_BG,
            Scheme::Light => WARN_BG_LIGHT,
        }
    }

    /// The heat map's colour at `t` (0 to 1): the five `ramp` tokens of
    /// this scheme interpolated.
    pub fn ramp(&self, t: f64) -> Color {
        let r = [RAMP_0, RAMP_1, RAMP_2, RAMP_3, RAMP_4];
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.5
        } * 4.0;
        let i = (t.floor() as usize).min(3);
        let f = t - i as f64;
        let (a, b) = (self.rgb(r[i]), self.rgb(r[i + 1]));
        let m = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * f).round() as u8;
        Color::Rgb(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
    }

    /// Text in a token's colour.
    pub fn fg(&self, t: Token) -> Style {
        if self.colour {
            Style::new().fg(self.c(t))
        } else {
            Style::new()
        }
    }

    /// Text in `fg` on `bg`.
    pub fn on(&self, fg: Token, bg: Token) -> Style {
        if self.colour {
            Style::new().fg(self.c(fg)).bg(self.c(bg))
        } else {
            Style::new()
        }
    }

    /// The plain text style on the screen's background.
    pub fn base(&self) -> Style {
        self.on(TEXT, BG)
    }

    /// Dimmed, secondary text (`--text-3`; without colour: dim).
    pub fn dim(&self) -> Style {
        if self.colour {
            Style::new().fg(self.c(TEXT_3))
        } else {
            Style::new().add_modifier(Modifier::DIM)
        }
    }

    /// A bar's background (the top bar, the footer keys).
    pub fn bar(&self) -> Style {
        self.on(TEXT, SURFACE_2)
    }

    /// The STOP chip: white bold on the stop colour; reverse without
    /// colour.
    pub fn stop_chip(&self) -> Style {
        if self.colour {
            Style::new()
                .fg(STOP_TEXT)
                .bg(self.c(ESTOP))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// A red alarm: the stop not sent, a stop error (bold fault colour;
    /// without colour bold reverse).
    pub fn alarm(&self) -> Style {
        if self.colour {
            Style::new().fg(self.c(FAULT)).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// White bold on the stop's red (the HALTED label, a question's
    /// answer key; white on the lighter `--fault` of the dark scheme
    /// reads at under 3:1); bold reverse without colour.
    pub fn on_fault(&self) -> Style {
        if self.colour {
            Style::new()
                .fg(STOP_TEXT)
                .bg(self.c(ESTOP))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// The background's colour on a filled token (a label on the warn
    /// colour), reverse without colour.
    pub fn filled(&self, t: Token) -> Style {
        if self.colour {
            Style::new().fg(self.c(BG)).bg(self.c(t))
        } else {
            Style::new().add_modifier(Modifier::REVERSED)
        }
    }

    /// The HALTED banner's row.
    pub fn halted_banner(&self) -> Style {
        if self.colour {
            Style::new().fg(self.c(TEXT)).bg(self.fault_bg())
        } else {
            Style::new().add_modifier(Modifier::REVERSED)
        }
    }

    /// The `HALTED` label on the banner.
    pub fn halted_label(&self) -> Style {
        self.on_fault()
    }

    /// The amber banner's row (session down).
    pub fn warn_banner(&self) -> Style {
        if self.colour {
            Style::new().fg(self.warn_text()).bg(self.warn_bg())
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    /// The amber banner's text: the warn colour on the dark scheme; the
    /// text colour on the light one (`--warn` on its tint reads at under
    /// 4.5:1 there).
    pub fn warn_text(&self) -> Color {
        match self.scheme {
            Scheme::Dark => self.c(WARN),
            Scheme::Light => self.c(TEXT),
        }
    }

    /// A filled pill: `fg` on `bg`, bold (without colour: bold reverse).
    pub fn pill(&self, fg: Token, bg: Token) -> Style {
        if bg == FAULT {
            // HALTED, shutdown, config error: as the HALTED label (text
            // on `--fault` reads at under 3:1 in both schemes).
            return self.on_fault();
        }
        if self.colour {
            Style::new()
                .fg(self.c(fg))
                .bg(self.c(bg))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// Bold.
    pub fn bold(&self, s: Style) -> Style {
        s.add_modifier(Modifier::BOLD)
    }

    /// The colour a cell's `Reset` stands for, as the frame is shown (the
    /// screen's text and background; for the contrast checks and dumps).
    pub fn resolve(&self, c: Color, fg: bool) -> Option<(u8, u8, u8)> {
        match c {
            Color::Reset => Some(self.rgb(if fg { TEXT } else { BG })),
            Color::Rgb(r, g, b) => Some((r, g, b)),
            Color::Indexed(i) => Some(xterm(i)),
            named => STANDARD16
                .iter()
                .find(|(n, _)| *n == named)
                .map(|(_, v)| *v),
        }
    }
}

/// The 16-colour form of each token (section 7 of the proposal: fault
/// red, warn yellow, ok green, accent blue, text the terminal's own,
/// text-3 dark grey; the surfaces the terminal's own background).
fn named16(name: &str) -> Color {
    match name {
        "bg" | "surface" | "surface-2" | "text" | "text-2" | "accent-fg" => Color::Reset,
        "border" | "grid" | "text-3" => Color::DarkGray,
        "accent" | "accent-soft" | "accent-text" | "busy" | "cool" | "ser-0" | "ramp-0" => {
            Color::Blue
        }
        "ok" | "chamber" | "ser-4" | "ramp-2" => Color::Green,
        "warn" | "hot" | "ramp-3" => Color::Yellow,
        "fault" | "estop" | "ser-1" | "ramp-4" => Color::Red,
        "ser-2" | "ser-5" | "ramp-1" => Color::Cyan,
        "ser-3" | "ser-6" => Color::Magenta,
        "ser-7" => Color::Gray,
        _ => Color::Reset,
    }
}

/// A cell whose symbol is a drawing (block, braille, shade, box): its
/// colours are data or lines, not text on a background, and they are
/// left as mapped.
fn graphic(sym: &str) -> bool {
    sym.chars().any(|c| {
        matches!(c as u32, 0x2500..=0x259f | 0x2800..=0x28ff) || matches!(c, '■' | '□' | '◆' | '●')
    })
}

/// A background that wants black text (16 colours).
fn light16(c: Color) -> bool {
    matches!(
        c,
        Color::Yellow
            | Color::Green
            | Color::Cyan
            | Color::Gray
            | Color::White
            | Color::LightYellow
            | Color::LightGreen
            | Color::LightCyan
    )
}

/// The least contrast text keeps in the 256-colour form: 4.5:1, or what
/// the 24-bit form had when that is less (a deliberate dim).
pub const TEXT_CONTRAST: f64 = 4.5;

/// Bring a frame drawn in the palette's 24-bit colours to the terminal's
/// depth, and to ASCII when asked. Called once per frame, last.
pub fn finish(buf: &mut Buffer, th: &Theme) {
    let a = buf.area;
    if th.colour && th.depth != Depth::None {
        readable(buf, th);
    }
    match th.depth {
        Depth::True => {}
        Depth::None => {
            for y in a.top()..a.bottom() {
                for x in a.left()..a.right() {
                    let c = &mut buf[(x, y)];
                    c.fg = Color::Reset;
                    c.bg = Color::Reset;
                }
            }
        }
        Depth::C256 => {
            let mut cache: HashMap<(Color, Color, bool), (Color, Color)> = HashMap::new();
            for y in a.top()..a.bottom() {
                for x in a.left()..a.right() {
                    let c = &mut buf[(x, y)];
                    let g = graphic(c.symbol());
                    let key = (c.fg, c.bg, g);
                    let (fg, bg) = *cache
                        .entry(key)
                        .or_insert_with(|| map256(th, c.fg, c.bg, g));
                    c.fg = fg;
                    c.bg = bg;
                }
            }
        }
        Depth::C16 => {
            let table: Vec<((u8, u8, u8), Color)> = DARK
                .iter()
                .map(|t| (th.rgb(*t), named16(t.name)))
                .chain([
                    ((0xff, 0xff, 0xff), Color::White),
                    // The HALTED banner's row on the terminal's own
                    // background: its `HALTED` label (white on red) then
                    // stands out from the row, not red on red.
                    (rgb_of(th.fault_bg()), Color::Reset),
                    (rgb_of(th.warn_bg()), Color::Yellow),
                ])
                .collect();
            let to16 = |c: Color| -> Color {
                match c {
                    Color::Rgb(r, g, b) => table
                        .iter()
                        .find(|(v, _)| *v == (r, g, b))
                        .map(|(_, n)| *n)
                        .unwrap_or_else(|| {
                            STANDARD16
                                .iter()
                                .filter(|(n, _)| !matches!(n, Color::Black | Color::White))
                                .min_by_key(|(_, v)| dist(*v, (r, g, b)))
                                .map_or(Color::Reset, |(n, _)| *n)
                        }),
                    other => other,
                }
            };
            for y in a.top()..a.bottom() {
                for x in a.left()..a.right() {
                    let c = &mut buf[(x, y)];
                    let (fg, bg) = (to16(c.fg), to16(c.bg));
                    let g = graphic(c.symbol());
                    c.bg = bg;
                    c.fg = if !g
                        && bg != Color::Reset
                        && (fg == bg || fg == Color::Reset || fg == Color::DarkGray)
                    {
                        if light16(bg) {
                            Color::Black
                        } else {
                            Color::White
                        }
                    } else {
                        fg
                    };
                }
            }
        }
    }
    if th.ascii {
        for y in a.top()..a.bottom() {
            for x in a.left()..a.right() {
                let c = &mut buf[(x, y)];
                if let Some(r) = c.symbol().chars().next().and_then(ascii_of)
                    && c.symbol().chars().count() == 1
                {
                    c.set_char(r);
                }
            }
        }
    }
}

fn rgb_of(c: Color) -> (u8, u8, u8) {
    match c {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => (0, 0, 0),
    }
}

/// One cell's colours in the 256-colour form: the background its nearest
/// index; text the nearest index that keeps its contrast with that
/// background (at least [`TEXT_CONTRAST`], or the 24-bit form's when that
/// is less); a drawing's colours the nearest indices.
/// Text at [`TEXT_CONTRAST`] at least: a character (not a drawing, not a
/// space) whose colour reads at less against its background is drawn in
/// that colour moved towards black or white, whichever reads better, just
/// far enough (a palette colour on a tint it was not made for: an orange
/// heater on the light bar). Reversed cells are left as they are.
fn readable(buf: &mut Buffer, th: &Theme) {
    let a = buf.area;
    let mut cache: HashMap<(Color, Color), Color> = HashMap::new();
    for y in a.top()..a.bottom() {
        for x in a.left()..a.right() {
            let c = &mut buf[(x, y)];
            if c.modifier.contains(Modifier::REVERSED)
                || graphic(c.symbol())
                || c.symbol().chars().all(char::is_whitespace)
            {
                continue;
            }
            let (fg, bg) = (c.fg, c.bg);
            c.fg = *cache.entry((fg, bg)).or_insert_with(|| {
                let (Some(f), Some(b)) = (th.resolve(fg, true), th.resolve(bg, false)) else {
                    return fg;
                };
                if contrast(f, b) >= TEXT_CONTRAST {
                    return fg;
                }
                let end = if contrast((0, 0, 0), b) > contrast((255, 255, 255), b) {
                    0.0
                } else {
                    255.0
                };
                let mix = |t: f64| {
                    let m = |v: u8| (f64::from(v) + (end - f64::from(v)) * t).round() as u8;
                    (m(f.0), m(f.1), m(f.2))
                };
                (1..=20)
                    .map(|i| mix(f64::from(i) / 20.0))
                    .find(|m| contrast(*m, b) >= TEXT_CONTRAST)
                    .map_or(fg, |(r, g, b)| Color::Rgb(r, g, b))
            });
        }
    }
}

fn map256(th: &Theme, fg: Color, bg: Color, graphic: bool) -> (Color, Color) {
    let bg_rgb = th.resolve(bg, false).unwrap_or((0, 0, 0));
    let bg2 = match bg {
        Color::Rgb(..) => Color::Indexed(nearest256(bg_rgb)),
        other => other,
    };
    let fg2 = match fg {
        Color::Rgb(r, g, b) if graphic => Color::Indexed(nearest256((r, g, b))),
        Color::Rgb(r, g, b) => {
            let shown_bg = th.resolve(bg2, false).unwrap_or(bg_rgb);
            let want = contrast((r, g, b), bg_rgb).min(TEXT_CONTRAST);
            Color::Indexed(nearest256_readable((r, g, b), shown_bg, want))
        }
        other => other,
    };
    (fg2, bg2)
}

/// The ASCII stand-in of a box, block, braille or symbol character
/// (`None`: keep it).
pub fn ascii_of(c: char) -> Option<char> {
    Some(match c {
        '─' | '━' | '═' | '╌' | '┄' => '-',
        '│' | '┃' | '║' | '╎' | '┆' => '|',
        '┌' | '┐' | '└' | '┘' | '├' | '┤' | '┬' | '┴' | '┼' | '╭' | '╮' | '╰' | '╯' | '╔' | '╗'
        | '╚' | '╝' | '╠' | '╣' | '╦' | '╩' | '╬' => '+',
        '█' | '▉' | '▊' | '▋' | '▌' | '■' => '#',
        '▓' => '%',
        '▍' | '▎' | '▏' | '▐' | '▒' => ':',
        '░' => '.',
        '▀' | '▔' => '"',
        '▄' | '▅' | '▆' | '▇' => '=',
        '▁' | '▂' | '▃' => '_',
        '·' | '•' => '.',
        '…' => '~',
        '↑' | '▲' | '▴' => '^',
        '↓' | '▼' | '▾' => 'v',
        '←' | '◀' | '◂' => '<',
        '→' | '▶' | '▸' | '►' => '>',
        '↕' => '|',
        '↔' => '-',
        '●' | '◆' | '★' => '*',
        '○' | '□' | '◇' => 'o',
        '✓' | '✔' => '+',
        '✗' | '✘' | '×' => 'x',
        '⚠' => '!',
        '≤' => '<',
        '≥' => '>',
        '±' => '~',
        '°' => 'o',
        '–' | '—' => '-',
        c if ('\u{2800}'..='\u{28ff}').contains(&c) => match (c as u32 - 0x2800).count_ones() {
            0 => ' ',
            1 | 2 => '.',
            3 | 4 => ':',
            _ => '#',
        },
        c if ('\u{2500}'..='\u{257f}').contains(&c) => '+',
        c if ('\u{2580}'..='\u{259f}').contains(&c) => '#',
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn css() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/styles/theme.css"),
        )
        .unwrap()
    }

    /// The `#rrggbb` custom properties of the block that starts with
    /// `head` in `theme.css`.
    fn css_block(head: &str) -> BTreeMap<String, (u8, u8, u8)> {
        let css = css();
        let start = css.find(head).unwrap_or_else(|| panic!("{head}"));
        let block = &css[start..];
        let block = &block[..block.find('}').unwrap()];
        let mut m = BTreeMap::new();
        for l in block.lines() {
            let l = l.trim();
            let Some(rest) = l.strip_prefix("--") else {
                continue;
            };
            let Some((name, v)) = rest.split_once(':') else {
                continue;
            };
            let v = v.trim().trim_end_matches(';');
            if let Some(h) = v.strip_prefix('#')
                && h.len() == 6
            {
                let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
                m.insert(name.trim().to_string(), (b(0), b(2), b(4)));
            }
        }
        m
    }

    /// Section 7: the tokens are the web's dark palette, value for value.
    #[test]
    fn the_palette_is_the_webs_dark_scheme() {
        let css = css_block(":root[data-theme='dark'] {");
        assert!(css.len() > 20, "{css:?}");
        for t in DARK {
            assert_eq!(
                css.get(t.name),
                Some(&t.rgb),
                "--{} differs from web/src/styles/theme.css",
                t.name
            );
        }
    }

    /// The light scheme is the CSS's default block ("Paper"), and every
    /// token has a light value.
    #[test]
    fn the_light_palette_is_the_webs_paper_scheme() {
        let css = css_block(":root {\n  /* ");
        let css = if css.len() > 20 {
            css
        } else {
            css_block(":root {")
        };
        assert!(css.len() > 20, "{css:?}");
        for t in DARK {
            let l = LIGHT.iter().find(|(n, _)| *n == t.name);
            assert!(l.is_some(), "--{} has no light value", t.name);
            assert_eq!(
                css.get(t.name),
                l.map(|x| &x.1),
                "--{} (light) differs from theme.css",
                t.name
            );
        }
    }

    #[test]
    fn the_accents_are_the_webs() {
        for (a, light, dark) in ACCENTS {
            let names = ["accent", "accent-fg", "accent-soft", "accent-text"];
            let l = css_block(&format!(":root[data-accent='{}'] {{", a.word()));
            let d = css_block(&format!(
                ":root[data-theme='dark'][data-accent='{}'] {{",
                a.word()
            ));
            for (i, n) in names.iter().enumerate() {
                assert_eq!(l.get(*n), Some(&light[i]), "{a:?} light --{n}");
                assert_eq!(d.get(*n), Some(&dark[i]), "{a:?} dark --{n}");
            }
        }
        // An accent never changes a state, heater, fault or stop colour.
        for a in Accent::ALL {
            for s in [Scheme::Dark, Scheme::Light] {
                let th = Theme {
                    accent: a,
                    scheme: s,
                    ..Theme::dark()
                };
                let base = Theme {
                    scheme: s,
                    ..Theme::dark()
                };
                for t in [BUSY, OK, WARN, FAULT, ESTOP, HOT, COOL, CHAMBER, SER_0] {
                    assert_eq!(th.rgb(t), base.rgb(t), "{a:?} {s:?} {}", t.name);
                }
            }
        }
    }

    #[test]
    fn heater_colours_follow_the_web() {
        // The hotend is the toolhead's heater, whatever its name; a
        // heater named `hotend` or `extruder` that is no toolhead's is
        // an ordinary one.
        let hot = ["melt".to_string()];
        assert_eq!(heater_token("melt", 0, &hot), HOT);
        assert_eq!(heater_token("hotend", 0, &hot), SER_2);
        assert_eq!(heater_token("extruder", 3, &hot), SER_5);
        assert_eq!(heater_token("heater_bed", 1, &[]), COOL);
        assert_eq!(heater_token("chamber", 2, &[]), CHAMBER);
        assert_eq!(heater_token("dryer", 0, &[]), SER_2);
        assert_eq!(heater_token("dryer", 6, &[]), SER_0);
        assert_eq!(heater_role("eddy", &hot), None);
    }

    #[test]
    fn no_colour_uses_reverse_for_the_stop_and_the_banner() {
        let t = Theme::plain();
        assert!(t.stop_chip().add_modifier.contains(Modifier::REVERSED));
        assert!(t.halted_label().add_modifier.contains(Modifier::REVERSED));
        assert_eq!(t.stop_chip().fg, None);
        assert_eq!(t.fg(FAULT), Style::new());
        let c = Theme::dark();
        assert_eq!(c.stop_chip().bg, Some(ESTOP.color()));
    }

    #[test]
    fn the_depth_comes_from_the_environment() {
        let d = Depth::detect;
        let t = Some("truecolor");
        assert_eq!(d(Some("1"), t, Some("xterm-256color")), Depth::None);
        assert_eq!(d(Some(""), t, Some("xterm")), Depth::True);
        assert_eq!(d(None, Some("24bit"), None), Depth::True);
        assert_eq!(d(None, Some("TrueColor"), None), Depth::True);
        assert_eq!(d(None, None, Some("xterm-256color")), Depth::C256);
        assert_eq!(d(None, Some("yes"), Some("tmux-256color")), Depth::C256);
        assert_eq!(d(None, None, Some("xterm")), Depth::C16);
        assert_eq!(d(None, None, Some("linux")), Depth::C16);
        assert_eq!(d(None, None, None), Depth::C16);
        assert_eq!(d(None, None, Some("dumb")), Depth::None);
    }

    #[test]
    fn the_xterm_palette() {
        assert_eq!(xterm(16), (0, 0, 0));
        assert_eq!(xterm(231), (255, 255, 255));
        assert_eq!(xterm(196), (255, 0, 0));
        assert_eq!(xterm(232), (8, 8, 8));
        assert_eq!(xterm(255), (238, 238, 238));
        assert_eq!(nearest256((255, 0, 0)), 196);
        assert!((contrast((0, 0, 0), (255, 255, 255)) - 21.0).abs() < 0.01);
        assert!((contrast((1, 2, 3), (1, 2, 3)) - 1.0).abs() < 1e-9);
    }

    /// Every text pair the shell and the panels draw, in both schemes and
    /// every accent, 24-bit and as the 256-colour form maps it: at least
    /// 4.5:1 (the drawn frames are checked too, `tests_s5`).
    #[test]
    #[allow(clippy::type_complexity)]
    fn text_pairs_have_contrast_in_both_schemes_and_256() {
        let pairs: &[(Token, Token)] = &[
            (TEXT, BG),
            (TEXT, SURFACE),
            (TEXT, SURFACE_2),
            (TEXT_2, BG),
            (TEXT_2, SURFACE),
            (TEXT_2, SURFACE_2),
            (TEXT_3, BG),
            (TEXT_3, SURFACE),
            (TEXT_3, SURFACE_2),
            (ACCENT_TEXT, SURFACE),
            (ACCENT_TEXT, ACCENT_SOFT),
            (ACCENT_FG, ACCENT),
            (FAULT, SURFACE),
            (WARN, SURFACE),
            (OK, SURFACE),
            (TEXT, ACCENT_SOFT),
        ];
        for s in [Scheme::Dark, Scheme::Light] {
            for a in Accent::ALL {
                let th = Theme {
                    scheme: s,
                    accent: a,
                    ..Theme::dark()
                };
                let mut all: Vec<((u8, u8, u8), (u8, u8, u8), String)> = pairs
                    .iter()
                    .map(|(f, b)| (th.rgb(*f), th.rgb(*b), format!("{} on {}", f.name, b.name)))
                    .collect();
                let white = (255, 255, 255);
                all.push((white, th.rgb(ESTOP), "STOP chip".into()));
                all.push((white, th.rgb(ESTOP), "HALTED label".into()));
                all.push((th.rgb(TEXT), rgb_of(th.fault_bg()), "HALTED banner".into()));
                all.push((
                    rgb_of(th.warn_text()),
                    rgb_of(th.warn_bg()),
                    "warn banner".into(),
                ));
                for (f, b, what) in all {
                    let c = contrast(f, b);
                    assert!(c >= 4.5, "{s:?} {a:?} {what}: {c:.2}");
                    let bi = nearest256(b);
                    let fi = nearest256_readable(f, xterm(bi), c.min(TEXT_CONTRAST));
                    let c2 = contrast(xterm(fi), xterm(bi));
                    assert!(c2 >= 4.5, "{s:?} {a:?} {what} in 256 colours: {c2:.2}");
                }
            }
        }
    }

    #[test]
    fn ascii_stands_in_for_drawing_characters() {
        for c in [
            '─', '│', '╭', '╯', '┼', '█', '▀', '░', '▒', '▓', '⣿', '⠁', '…', '·', '↑',
        ] {
            let r = ascii_of(c).unwrap();
            assert!(r.is_ascii(), "{c} -> {r}");
        }
        assert_eq!(ascii_of('a'), None);
        assert_eq!(ascii_of('é'), None);
        assert_eq!(ascii_of('\u{2800}'), Some(' '));
        // The shades stay four different levels.
        let s: Vec<char> = ['░', '▒', '▓', '█']
            .iter()
            .map(|c| ascii_of(*c).unwrap())
            .collect();
        let mut d = s.clone();
        d.dedup();
        assert_eq!(s.len(), d.len(), "{s:?}");
    }
}
