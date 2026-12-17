// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The look: the web palette as Rust constants (the dark scheme,
//! "Graphite", of `web/src/styles/theme.css`; a test compares them so the
//! two cannot drift) and the semantic layer over it (heater colour by
//! name, state colours, the stop).
//!
//! Two depths in stage 0: 24-bit colour, or none (`NO_COLOR` set and not
//! empty), where only bold, dim and reverse are used and the STOP chip
//! and the HALTED banner are reverse video. The 256- and 16-colour
//! fallbacks, the light scheme and the accents are stage 5 (K-914).

use ratatui::style::{Color, Modifier, Style};

/// A palette colour: its CSS custom property and value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The custom property in `theme.css`, without `--`.
    pub name: &'static str,
    /// The value.
    pub rgb: (u8, u8, u8),
}

impl Token {
    /// As a ratatui colour.
    pub const fn color(self) -> Color {
        Color::Rgb(self.rgb.0, self.rgb.1, self.rgb.2)
    }
}

macro_rules! tokens {
    ($($id:ident $name:literal $r:literal $g:literal $b:literal;)*) => {
        $(
            #[doc = concat!("`--", $name, "` of the dark scheme.")]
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

/// The STOP chip's text: white on the stop colour (the web's).
pub const STOP_TEXT: Color = Color::Rgb(0xff, 0xff, 0xff);

/// The HALTED banner's background: the fault colour mixed into the
/// surface (the mock-ups' `faultbg`), so the fault-coloured text stays
/// readable on it.
pub const FAULT_BG: Color = Color::Rgb(0x3a, 0x17, 0x19);

/// The amber banner's background (session down): the warn colour mixed
/// into the background, as [`FAULT_BG`] is for the fault colour.
pub const WARN_BG: Color = Color::Rgb(0x33, 0x26, 0x10);

/// Series colours in order (`--ser-0` .. `--ser-7`).
const SERIES: [Token; 8] = [SER_0, SER_1, SER_2, SER_3, SER_4, SER_5, SER_6, SER_7];

/// What a heater is by its name, as `heaterRole` in
/// `web/src/lib/shell/status.ts`: `bed` or `plate` the bed, `chamber` or
/// `enclosure` the chamber, `hotend`, `extruder`, `nozzle`, `tool` or
/// `e<N>` an extruder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaterRole {
    /// A hot end.
    Extruder,
    /// The bed.
    Bed,
    /// The chamber.
    Chamber,
}

/// The role of a heater by its name; `None`: none of the known ones.
pub fn heater_role(name: &str) -> Option<HeaterRole> {
    let n = name.to_lowercase();
    if n.contains("bed") || n.contains("plate") {
        return Some(HeaterRole::Bed);
    }
    if n.contains("chamber") || n.contains("enclosure") {
        return Some(HeaterRole::Chamber);
    }
    let e_n = n
        .strip_prefix('e')
        .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()));
    if ["hotend", "extruder", "nozzle", "tool"]
        .iter()
        .any(|w| n.contains(w))
        || e_n
    {
        return Some(HeaterRole::Extruder);
    }
    None
}

/// The `i`-th series colour (`--ser-N`, repeating after eight).
pub fn series(i: usize) -> Token {
    SERIES[i % SERIES.len()]
}

/// A heater's colour (the `index`-th heater in the daemon's order), as
/// `heaterColor` in `web/src/lib/shell/status.ts`.
pub fn heater_token(name: &str, index: usize) -> Token {
    match heater_role(name) {
        Some(HeaterRole::Extruder) => HOT,
        Some(HeaterRole::Bed) => COOL,
        Some(HeaterRole::Chamber) => CHAMBER,
        None => SERIES[(index + 2) % 8],
    }
}

/// The styles of one run: colour on (24-bit) or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// 24-bit colour; `false`: no colour, only bold, dim and reverse.
    pub colour: bool,
}

impl Theme {
    /// Colour unless `NO_COLOR` is set and not empty.
    pub fn from_env() -> Theme {
        Theme {
            colour: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }

    /// Text in a token's colour.
    pub fn fg(&self, t: Token) -> Style {
        if self.colour {
            Style::new().fg(t.color())
        } else {
            Style::new()
        }
    }

    /// Text in `fg` on `bg`.
    pub fn on(&self, fg: Token, bg: Token) -> Style {
        if self.colour {
            Style::new().fg(fg.color()).bg(bg.color())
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
            Style::new().fg(TEXT_3.color())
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
                .bg(ESTOP.color())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// A red alarm: the stop not sent, a stop error (bold fault colour;
    /// without colour bold reverse).
    pub fn alarm(&self) -> Style {
        if self.colour {
            Style::new().fg(FAULT.color()).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// The HALTED banner's row.
    pub fn halted_banner(&self) -> Style {
        if self.colour {
            Style::new().fg(TEXT.color()).bg(FAULT_BG)
        } else {
            Style::new().add_modifier(Modifier::REVERSED)
        }
    }

    /// The `HALTED` label on the banner.
    pub fn halted_label(&self) -> Style {
        if self.colour {
            Style::new()
                .fg(STOP_TEXT)
                .bg(FAULT.color())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// The amber banner's row (session down).
    pub fn warn_banner(&self) -> Style {
        if self.colour {
            Style::new().fg(WARN.color()).bg(WARN_BG)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    /// A filled pill: `fg` on `bg`, bold (without colour: bold reverse).
    pub fn pill(&self, fg: Token, bg: Token) -> Style {
        if self.colour {
            Style::new()
                .fg(fg.color())
                .bg(bg.color())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    /// Bold.
    pub fn bold(&self, s: Style) -> Style {
        s.add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The custom properties of the dark scheme's block in `theme.css`
    /// that are plain `#rrggbb` values.
    fn css_dark() -> BTreeMap<String, (u8, u8, u8)> {
        let css = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/styles/theme.css"),
        )
        .unwrap();
        let start = css.find(":root[data-theme='dark'] {").unwrap();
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
        let css = css_dark();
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

    #[test]
    fn heater_colours_follow_the_web() {
        assert_eq!(heater_token("extruder", 0), HOT);
        assert_eq!(heater_token("hotend", 0), HOT);
        assert_eq!(heater_token("e1", 3), HOT);
        assert_eq!(heater_token("heater_bed", 1), COOL);
        assert_eq!(heater_token("chamber", 2), CHAMBER);
        assert_eq!(heater_token("dryer", 0), SER_2);
        assert_eq!(heater_token("dryer", 6), SER_0);
        assert_eq!(heater_role("eddy"), None);
    }

    #[test]
    fn no_colour_uses_reverse_for_the_stop_and_the_banner() {
        let t = Theme { colour: false };
        assert!(t.stop_chip().add_modifier.contains(Modifier::REVERSED));
        assert!(t.halted_label().add_modifier.contains(Modifier::REVERSED));
        assert_eq!(t.stop_chip().fg, None);
        assert_eq!(t.fg(FAULT), Style::new());
        let c = Theme { colour: true };
        assert_eq!(c.stop_chip().bg, Some(ESTOP.color()));
    }
}
