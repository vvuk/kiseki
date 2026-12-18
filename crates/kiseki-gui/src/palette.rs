// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The palettes: the web theme's (`web/src/styles/theme.css`), token for
//! token, Graphite (dark, the default) and Paper (light), and its accents
//! (blue, the default, violet, teal, magenta, slate), which change the
//! four accent tokens only. Tests keep them, and the defaults in
//! `ui/palette.slint`, in step with the CSS.
#![forbid(unsafe_code)]

use crate::ui;

/// A theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Theme {
    /// Dark.
    #[default]
    Graphite,
    /// Light.
    Paper,
}

impl Theme {
    /// Every theme with its word in `gui.kdl`.
    pub const WORDS: [(&'static str, Theme); 2] =
        [("graphite", Theme::Graphite), ("paper", Theme::Paper)];

    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Theme::Graphite => "graphite",
            Theme::Paper => "paper",
        }
    }
}

/// An accent: the colour of the selected and primary controls. It
/// changes `accent`, `accent-fg`, `accent-soft` and `accent-text` only,
/// never a state, heater or fault colour, nor the stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accent {
    /// The themes' own.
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

impl Accent {
    /// Every accent with its word in `gui.kdl`.
    pub const WORDS: [(&'static str, Accent); 5] = [
        ("blue", Accent::Blue),
        ("violet", Accent::Violet),
        ("teal", Accent::Teal),
        ("magenta", Accent::Magenta),
        ("slate", Accent::Slate),
    ];

    /// Its word.
    pub fn word(self) -> &'static str {
        Accent::WORDS
            .iter()
            .find(|(_, a)| *a == self)
            .map_or("blue", |(w, _)| w)
    }
}

/// The four accent tokens: `accent`, `accent-fg`, `accent-soft`,
/// `accent-text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentTokens {
    /// `--accent`
    pub accent: u32,
    /// `--accent-fg`
    pub accent_fg: u32,
    /// `--accent-soft`
    pub accent_soft: u32,
    /// `--accent-text`
    pub accent_text: u32,
}

/// The accent tokens of `accent` in `theme` (theme.css
/// `:root[data-accent=...]` for Paper,
/// `:root[data-theme='dark'][data-accent=...]` for Graphite; blue is the
/// scheme's own block).
pub fn accent_tokens(theme: Theme, accent: Accent) -> AccentTokens {
    let t = |accent, accent_fg, accent_soft, accent_text| AccentTokens {
        accent,
        accent_fg,
        accent_soft,
        accent_text,
    };
    let base = of(theme);
    match (theme, accent) {
        (_, Accent::Blue) => t(
            base.accent,
            base.accent_fg,
            base.accent_soft,
            base.accent_text,
        ),
        (Theme::Paper, Accent::Violet) => t(0x6741ca, 0xffffff, 0xeeebff, 0x5c37b8),
        (Theme::Paper, Accent::Teal) => t(0x008074, 0xffffff, 0xd6f7f1, 0x007368),
        (Theme::Paper, Accent::Magenta) => t(0xad2f8d, 0xffffff, 0xffe6f6, 0x9d2680),
        (Theme::Paper, Accent::Slate) => t(0x546577, 0xffffff, 0xe9eff6, 0x4a5a6a),
        (Theme::Graphite, Accent::Violet) => t(0xb6a8ff, 0x0b1014, 0x2d2945, 0xc9c1ff),
        (Theme::Graphite, Accent::Teal) => t(0x44d0c1, 0x0b1014, 0x053631, 0x90dfd4),
        (Theme::Graphite, Accent::Magenta) => t(0xef89cf, 0x0b1014, 0x3e2336, 0xf7b1df),
        (Theme::Graphite, Accent::Slate) => t(0xa1b3c7, 0x0b1014, 0x282f35, 0xbccdde),
    }
}

/// The palette of `theme` with `accent`.
pub fn themed(theme: Theme, accent: Accent) -> Palette {
    let a = accent_tokens(theme, accent);
    Palette {
        accent: a.accent,
        accent_fg: a.accent_fg,
        accent_soft: a.accent_soft,
        accent_text: a.accent_text,
        ..*of(theme)
    }
}

/// Set the screens' palette to `theme` with `accent`.
pub fn apply(theme: Theme, accent: Accent, g: &ui::Palette<'_>) {
    themed(theme, accent).apply(g);
}

macro_rules! palette {
    ($($field:ident $setter:ident $css:literal,)*) => {
        /// The colours of one theme, `0xRRGGBB`, named as the CSS
        /// custom properties.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $(
                #[doc = concat!("`--", $css, "`")]
                pub $field: u32,
            )*
        }

        impl Palette {
            /// Every token as (CSS name without `--`, colour).
            pub fn tokens(&self) -> Vec<(&'static str, u32)> {
                vec![$(($css, self.$field),)*]
            }

            /// Set the screens' palette.
            pub fn apply(&self, g: &ui::Palette<'_>) {
                $(g.$setter(color(self.$field));)*
                g.set_danger_bg(color(self.danger_bg()));
                g.set_danger_border(color(self.danger_border()));
            }
        }
    };
}

palette! {
    bg set_bg "bg",
    surface set_surface "surface",
    surface_2 set_surface_2 "surface-2",
    border set_border "border",
    text set_text "text",
    text_2 set_text_2 "text-2",
    text_3 set_text_3 "text-3",
    grid set_grid "grid",
    accent set_accent "accent",
    accent_fg set_accent_fg "accent-fg",
    accent_soft set_accent_soft "accent-soft",
    accent_text set_accent_text "accent-text",
    busy set_busy "busy",
    ok set_ok "ok",
    warn set_warn "warn",
    fault set_fault "fault",
    hot set_hot "hot",
    cool set_cool "cool",
    chamber set_chamber "chamber",
    estop set_estop "estop",
    estop_hover set_estop_hover "estop-hover",
    danger_text set_danger_text "danger-text",
    ser_0 set_ser_0 "ser-0",
    ser_1 set_ser_1 "ser-1",
    ser_2 set_ser_2 "ser-2",
    ser_3 set_ser_3 "ser-3",
    ser_4 set_ser_4 "ser-4",
    ser_5 set_ser_5 "ser-5",
    ser_6 set_ser_6 "ser-6",
    ser_7 set_ser_7 "ser-7",
}

impl Palette {
    /// A danger button's fill: the fault colour mixed into the surface,
    /// 14 % in Graphite and 8 % in Paper (theme.css `--danger-bg`).
    pub fn danger_bg(&self) -> u32 {
        // Graphite's surface (any accent: the accent leaves it).
        let pct = if self.surface == GRAPHITE.surface {
            14
        } else {
            8
        };
        mix(self.fault, self.surface, pct)
    }

    /// A danger button's outline: 30 % of the fault colour (the
    /// mock-ups' outline).
    pub fn danger_border(&self) -> u32 {
        mix(self.fault, self.surface, 30)
    }
}

/// The palette of a theme.
pub fn of(theme: Theme) -> &'static Palette {
    match theme {
        Theme::Graphite => &GRAPHITE,
        Theme::Paper => &PAPER,
    }
}

fn color(rgb: u32) -> slint::Color {
    slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// `color-mix(in srgb, a pct%, b)`, rounded.
pub fn mix(a: u32, b: u32, pct: u32) -> u32 {
    let ch = |s: u32| {
        let x = (a >> s) & 0xff;
        let y = (b >> s) & 0xff;
        ((x * pct + y * (100 - pct) + 50) / 100) & 0xff
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// Graphite: the dark scheme.
pub const GRAPHITE: Palette = Palette {
    bg: 0x0d1014,
    surface: 0x151a21,
    surface_2: 0x1d232d,
    border: 0x2a313c,
    text: 0xe6e9ef,
    text_2: 0xa7afbd,
    text_3: 0x8690a0,
    grid: 0x222832,
    accent: 0x6aa5ff,
    accent_fg: 0x0b1420,
    accent_soft: 0x1b2a44,
    accent_text: 0x9cc3ff,
    busy: 0x6aa5ff,
    ok: 0x4cc38a,
    warn: 0xf0a73a,
    fault: 0xf46b6b,
    hot: 0xff9a4d,
    cool: 0x6aa5ff,
    chamber: 0x7bd88f,
    estop: 0xd13438,
    estop_hover: 0xe04549,
    danger_text: 0xf46b6b,
    ser_0: 0x6aa5ff,
    ser_1: 0xf17fb2,
    ser_2: 0x34c6b4,
    ser_3: 0xb293f7,
    ser_4: 0x9fcc58,
    ser_5: 0x57b8e8,
    ser_6: 0xd39bff,
    ser_7: 0xa4acba,
};

/// Paper: the light scheme.
pub const PAPER: Palette = Palette {
    bg: 0xf3f4f6,
    surface: 0xffffff,
    surface_2: 0xeef0f3,
    border: 0xd9dde4,
    text: 0x161a22,
    text_2: 0x4a5263,
    text_3: 0x5f6878,
    grid: 0xe7eaee,
    accent: 0x1d5fd6,
    accent_fg: 0xffffff,
    accent_soft: 0xe3ecfc,
    accent_text: 0x1a52b8,
    busy: 0x1d5fd6,
    ok: 0x15803d,
    warn: 0xb45f00,
    fault: 0xcf2b2b,
    hot: 0xc2570c,
    cool: 0x1d5fd6,
    chamber: 0x15803d,
    estop: 0xc62828,
    estop_hover: 0xa91f1f,
    danger_text: 0xb42323,
    ser_0: 0x2563eb,
    ser_1: 0xdb2777,
    ser_2: 0x0d9488,
    ser_3: 0x7c3aed,
    ser_4: 0x65a30d,
    ser_5: 0x0891b2,
    ser_6: 0x9333ea,
    ser_7: 0x475569,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn read(rel: &str) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
    }

    /// The `#rrggbb` custom properties of the CSS block starting with
    /// `head`.
    fn css_block(head: &str) -> BTreeMap<String, u32> {
        let css = read("../../web/src/styles/theme.css");
        let start = css.find(head).unwrap_or_else(|| panic!("{head}"));
        let block = &css[start..];
        let block = &block[..block.find('}').unwrap()];
        let mut m = BTreeMap::new();
        for l in block.lines() {
            let Some(rest) = l.trim().strip_prefix("--") else {
                continue;
            };
            let Some((name, v)) = rest.split_once(':') else {
                continue;
            };
            if let Some(h) = v.trim().trim_end_matches(';').strip_prefix('#')
                && h.len() == 6
            {
                m.insert(name.trim().to_string(), u32::from_str_radix(h, 16).unwrap());
            }
        }
        m
    }

    fn check(p: &Palette, css: &BTreeMap<String, u32>, what: &str) {
        assert!(css.len() > 20, "{what}: {css:?}");
        for (name, v) in p.tokens() {
            assert_eq!(
                css.get(name),
                Some(&v),
                "--{name} ({what}) differs from web/src/styles/theme.css"
            );
        }
        // And the other way: a colour added to the CSS is either ours too
        // or on the list of those the screens do not use.
        let ours: Vec<&str> = p.tokens().iter().map(|(n, _)| *n).collect();
        for name in css.keys() {
            assert!(
                ours.contains(&name.as_str()) || WEB_ONLY.contains(&name.as_str()),
                "--{name} ({what}) is in web/src/styles/theme.css and not in Palette: \
                 add it, or list it in WEB_ONLY"
            );
        }
    }

    /// Colours of the web's theme that the touchscreen does not use (the
    /// per-device and heat-ramp colours of the web's charts).
    const WEB_ONLY: &[&str] = &[
        "dev-0", "dev-1", "dev-2", "dev-3", "dev-4", "dev-5", "ramp-0", "ramp-1", "ramp-2",
        "ramp-3", "ramp-4",
    ];

    #[test]
    fn graphite_is_the_webs_dark_scheme() {
        check(
            &GRAPHITE,
            &css_block(":root[data-theme='dark'] {"),
            "Graphite",
        );
    }

    #[test]
    fn paper_is_the_webs_light_scheme() {
        check(&PAPER, &css_block(":root {\n  /* Palette: Paper"), "Paper");
    }

    /// The danger fill is the CSS's `color-mix` of the fault colour into
    /// the surface.
    #[test]
    fn danger_fill_is_the_css_mix() {
        let css = read("../../web/src/styles/theme.css");
        assert!(css.contains("--danger-bg: color-mix(in srgb, var(--fault) 14%, var(--surface));"));
        assert!(css.contains("--danger-bg: color-mix(in srgb, var(--fault) 8%, var(--surface));"));
        assert_eq!(mix(0xffffff, 0x000000, 50), 0x808080);
        assert_eq!(GRAPHITE.danger_bg(), 0x34252b);
    }

    /// Every accent's four tokens are the CSS's, in both schemes; blue is
    /// the scheme's own; the rest of the palette is the scheme's.
    #[test]
    fn every_accent_is_the_webs() {
        for (word, accent) in Accent::WORDS {
            for (theme, head) in [
                (Theme::Paper, format!(":root[data-accent='{word}'] {{")),
                (
                    Theme::Graphite,
                    format!(":root[data-theme='dark'][data-accent='{word}'] {{"),
                ),
            ] {
                let p = themed(theme, accent);
                let css = if accent == Accent::Blue {
                    let base = if theme == Theme::Paper {
                        ":root {\n  /* Palette: Paper".to_string()
                    } else {
                        ":root[data-theme='dark'] {".to_string()
                    };
                    css_block(&base)
                } else {
                    css_block(&head)
                };
                let want = |n: &str| css.get(n).copied();
                let what = format!("{word} in {theme:?}");
                assert_eq!(want("accent"), Some(p.accent), "{what}");
                assert_eq!(want("accent-fg"), Some(p.accent_fg), "{what}");
                assert_eq!(want("accent-soft"), Some(p.accent_soft), "{what}");
                assert_eq!(want("accent-text"), Some(p.accent_text), "{what}");
                if accent != Accent::Blue {
                    assert_eq!(css.len(), 4, "{what}: the CSS block sets more: {css:?}");
                }
                let base = of(theme);
                assert_eq!(p.danger_bg(), base.danger_bg(), "{what}");
                assert_eq!(
                    Palette {
                        accent: base.accent,
                        accent_fg: base.accent_fg,
                        accent_soft: base.accent_soft,
                        accent_text: base.accent_text,
                        ..p
                    },
                    *base,
                    "{what}"
                );
            }
        }
        assert_eq!(Accent::default().word(), "blue");
        assert_eq!(Theme::Paper.word(), "paper");
    }

    /// `ui/palette.slint` starts in Graphite: its defaults are this
    /// table's values (the screens look right before the theme is set,
    /// and in Slint's own preview of a screen file).
    #[test]
    fn the_slint_defaults_are_graphite() {
        let slint = read("ui/palette.slint");
        let mut seen = BTreeMap::new();
        for l in slint.lines() {
            let Some(rest) = l.trim().strip_prefix("in-out property <color> ") else {
                continue;
            };
            let (name, v) = rest.split_once(": #").unwrap();
            let v = u32::from_str_radix(v.trim_end_matches(';'), 16).unwrap();
            seen.insert(name.to_string(), v);
        }
        let mut want: BTreeMap<String, u32> = GRAPHITE
            .tokens()
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect();
        want.insert("danger-bg".into(), GRAPHITE.danger_bg());
        want.insert("danger-border".into(), GRAPHITE.danger_border());
        assert_eq!(seen, want);
    }
}
