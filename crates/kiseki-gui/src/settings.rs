// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The settings file `gui.kdl` (proposal section 9):
//! `$XDG_CONFIG_HOME/kiseki/gui.kdl` (default `~/.config/kiseki/gui.kdl`)
//! or the file `--settings` names, KDL v2 read through `kiseki-kdl`, read
//! only. `docs/user/examples/gui.kdl` shows every key with its default
//! and range.
//!
//! A missing file is no problem (the defaults), unless it was named. An
//! unknown key, property or child, or a bad value, is one problem (file,
//! line, what) and takes its default; the rest of the file is used: a
//! typing error never keeps the screens, and so the stop, from starting
//! (nor does a device the file names that does not open: the default is
//! used, [`crate::start`]).
//! Keys of a later version (`scale`, `diagonal-in`, `panel`) are
//! problems that say so. A `layout` block is checked here as far as the
//! file goes; whether it fits the display is [`crate::layout::resolve`]'s. Flags beat the
//! file ([`Settings::with_flags`]).
//!
//! Nothing in the file touches the emergency stop: a key or property
//! that names it is refused, and so is `confirm recover=` (Recover always
//! asks).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiseki_kdl::kdl::{KdlEntry, KdlNode};
use kiseki_kdl::{Ctx, Diagnostic};

use crate::backlight::Levels;
use crate::defaults::{Choices, HomeMacro, Preset, Screen};
use crate::dim::DimTimes;
use crate::evdev_in::Orientation;
use crate::frame::ChannelOrder;
use crate::layout::{
    Block, Class, GridBlock, MAX_COLUMNS, Name, Named, Place, Rail, Screen as LScreen,
};
use crate::palette::{Accent, Theme};
use crate::perf::Level;
use crate::rotate::Rotation;

/// The format this version reads.
pub const FORMAT_VERSION: i64 = 1;
/// The largest file read (a larger one is refused whole).
pub const MAX_BYTES: usize = kiseki_tui::settings::MAX_BYTES;
/// The problems reported at most; one more line counts the rest.
pub const MAX_PROBLEMS: usize = 20;
/// Preheat presets at most.
pub const MAX_PRESETS: usize = 4;
/// A preset's largest target, °C (the number pad holds 4 digits).
pub const MAX_TARGET: f64 = 9999.0;
/// A preset's name, characters at most.
pub const MAX_PRESET_NAME: usize = 12;
/// Macro buttons on Home at most.
pub const MAX_MACROS: usize = 4;
/// A macro button's label, characters at most.
pub const MAX_LABEL: usize = 24;
/// The largest jog or extrude step, mm.
pub const MAX_STEP_MM: f64 = 100.0;
/// `dim after-s`: the shortest and longest, s.
pub const DIM_AFTER_S: (f64, f64) = (10.0, 86_400.0);
/// `off after-s`: the shortest and longest, s. A dark screen needs a
/// wake touch before the stop can be tapped: not sooner than a minute.
pub const OFF_AFTER_S: (f64, f64) = (60.0, 86_400.0);
/// The lowest `brightness`, percent: a panel any lower may look off.
pub const MIN_BRIGHTNESS: u8 = 10;
/// The lowest `dim to=`, percent.
pub const MIN_DIM: u8 = 5;
/// `touch { drag-px }`: the smallest and largest, pixels.
pub const DRAG_PX: (f64, f64) = (4.0, 40.0);

/// The top-level keys (those of a later version included).
pub const KEYS: [&str; 14] = [
    "format-version",
    "display",
    "touch",
    "theme",
    "screens",
    "home",
    "preheat",
    "jog-steps",
    "extrude-steps",
    "tune-steps",
    "bed-heater",
    "confirm",
    "performance",
    "layout",
];
const TOP_LATER: [&str; 0] = [];
/// The children of `display` (those of a later version included).
pub const DISPLAY_KEYS: [&str; 9] = [
    "device",
    "channel-order",
    "backlight",
    "brightness",
    "dim",
    "off",
    "rotate",
    "scale",
    "diagonal-in",
];
const DISPLAY_LATER: [&str; 2] = ["scale", "diagonal-in"];
/// The children of a `layout` block.
pub const LAYOUT_KEYS: [&str; 3] = ["rail", "home", "heat"];
/// The children of `touch`.
pub const TOUCH_KEYS: [&str; 5] = ["device", "swap-xy", "invert-x", "invert-y", "drag-px"];
/// The children of `home` (those of a later version included).
pub const HOME_KEYS: [&str; 2] = ["macro", "panel"];
const HOME_LATER: [&str; 1] = ["panel"];
/// The properties of `confirm`.
pub const CONFIRM_PROPS: [&str; 7] = [
    "cancel",
    "delete",
    "all-off",
    "print",
    "reconnect",
    "reload",
    "macros",
];
/// The properties of `tune-steps`.
pub const TUNE_PROPS: [&str; 4] = ["z", "speed", "flow", "fan"];
/// The properties of `home { macro }`.
pub const MACRO_PROPS: [&str; 2] = ["label", "ask"];
/// The properties of `display { dim }` and `display { off }`.
pub const DIM_PROPS: [&str; 2] = ["after-s", "to"];
/// The properties of `display { off }`.
pub const OFF_PROPS: [&str; 2] = ["after-s", "while-printing"];
/// Words that name the emergency stop (compared in lower case, `_` as
/// `-`).
const STOP_WORDS: [&str; 5] = ["stop", "estop", "e-stop", "emergency-stop", "emergency"];

/// Said when a key or property names the stop (proposal section 8).
pub const STOP_REFUSED: &str =
    "the emergency stop cannot be changed by settings: two taps, 3 s, its place";
/// Said for `confirm recover=` (user decision U14).
pub const RECOVER_REFUSED: &str = "Recover always asks (it cannot be turned off)";

/// Where an effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The command line.
    Flag,
    /// The settings file.
    File,
    /// The default.
    Default,
}

impl From {
    /// For people.
    pub fn word(self) -> &'static str {
        match self {
            From::Flag => "flag",
            From::File => "settings file",
            From::Default => "default",
        }
    }
}

/// The display's part.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// The framebuffer device.
    pub device: PathBuf,
    /// The backlight: `auto`, `none` or a directory.
    pub backlight: String,
    /// Full and dimmed brightness, percent.
    pub levels: Levels,
    /// When to dim and to turn off.
    pub dim: DimTimes,
    /// How the picture is turned on the display.
    pub rotate: Rotation,
    /// The colour channels' order as the panel is wired.
    pub channel_order: ChannelOrder,
}

/// The touch input's part.
#[derive(Debug, Clone, PartialEq)]
pub struct Touch {
    /// The device: `auto`, `none` or a path.
    pub device: String,
    /// How the panel sits on the display.
    pub orientation: Orientation,
}

/// The settings: the defaults with what the file sets (and, after
/// [`Settings::with_flags`], the flags), and where each came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The screens' choices.
    pub choices: Choices,
    /// The theme.
    pub theme: Theme,
    /// The accent.
    pub accent: Accent,
    /// The display.
    pub display: Display,
    /// Touch input.
    pub touch: Touch,
    /// The performance level.
    pub performance: Level,
    /// Where each value of [`ROWS`] came from (absent: the default).
    pub from: BTreeMap<&'static str, From>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            choices: Choices::default(),
            theme: Theme::Graphite,
            accent: Accent::Blue,
            display: Display {
                device: PathBuf::from("/dev/fb0"),
                backlight: "auto".into(),
                levels: Levels::default(),
                dim: DimTimes::default(),
                rotate: Rotation::R0,
                channel_order: ChannelOrder::Rgb,
            },
            touch: Touch {
                device: "auto".into(),
                orientation: Orientation::default(),
            },
            performance: Level::Auto,
            from: BTreeMap::new(),
        }
    }
}

/// The rows of `--check-settings`, in order.
pub const ROWS: [&str; 34] = [
    "display.device",
    "display.channel-order",
    "display.backlight",
    "display.brightness",
    "display.dim",
    "display.off",
    "display.rotate",
    "touch.device",
    "touch.swap-xy",
    "touch.invert-x",
    "touch.invert-y",
    "touch.drag-px",
    "theme",
    "accent",
    "screens",
    "home.macro",
    "preheat",
    "jog-steps",
    "extrude-steps",
    "tune-steps.z",
    "tune-steps.speed",
    "tune-steps.flow",
    "tune-steps.fan",
    "bed-heater",
    "confirm.cancel",
    "confirm.delete",
    "confirm.all-off",
    "confirm.print",
    "confirm.reconnect",
    "confirm.reload",
    "confirm.macros",
    "confirm.recover",
    "performance",
    "layout",
];

/// The command line's part: each `Some` beats the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flags {
    /// `--fb`.
    pub fb: Option<PathBuf>,
    /// `--fb-order`.
    pub fb_order: Option<ChannelOrder>,
    /// `--backlight`.
    pub backlight: Option<String>,
    /// `--touch`.
    pub touch: Option<String>,
    /// `--touch-swap-xy`.
    pub swap_xy: Option<bool>,
    /// `--touch-invert-x`.
    pub invert_x: Option<bool>,
    /// `--touch-invert-y`.
    pub invert_y: Option<bool>,
    /// `--theme`.
    pub theme: Option<Theme>,
    /// `--rotate`.
    pub rotate: Option<Rotation>,
    /// `--performance`.
    pub performance: Option<Level>,
}

fn yes(b: bool) -> &'static str {
    if b { "#true" } else { "#false" }
}

/// A number as written: `0.1`, `10`.
fn num(v: f64) -> String {
    format!("{v}")
}

impl Settings {
    /// These settings under the flags: each flag given wins.
    #[must_use]
    pub fn with_flags(mut self, f: &Flags) -> Settings {
        if let Some(v) = &f.fb {
            self.display.device = v.clone();
            self.from.insert("display.device", From::Flag);
        }
        if let Some(v) = f.fb_order {
            self.display.channel_order = v;
            self.from.insert("display.channel-order", From::Flag);
        }
        if let Some(v) = &f.backlight {
            self.display.backlight = v.clone();
            self.from.insert("display.backlight", From::Flag);
        }
        if let Some(v) = &f.touch {
            self.touch.device = v.clone();
            self.from.insert("touch.device", From::Flag);
        }
        if let Some(v) = f.swap_xy {
            self.touch.orientation.swap_xy = v;
            self.from.insert("touch.swap-xy", From::Flag);
        }
        if let Some(v) = f.invert_x {
            self.touch.orientation.invert_x = v;
            self.from.insert("touch.invert-x", From::Flag);
        }
        if let Some(v) = f.invert_y {
            self.touch.orientation.invert_y = v;
            self.from.insert("touch.invert-y", From::Flag);
        }
        if let Some(v) = f.theme {
            self.theme = v;
            self.from.insert("theme", From::Flag);
        }
        if let Some(v) = f.rotate {
            self.display.rotate = v;
            self.from.insert("display.rotate", From::Flag);
        }
        if let Some(v) = f.performance {
            self.performance = v;
            self.from.insert("performance", From::Flag);
        }
        // The rotation reaches the touch mapping with the panel's flags.
        self.touch.orientation.rotate = self.display.rotate;
        self
    }

    /// Where `key` (one of [`ROWS`]) came from.
    pub fn source(&self, key: &str) -> From {
        self.from.get(key).copied().unwrap_or(From::Default)
    }

    /// (key, value, where from) for every row of [`ROWS`], for
    /// `--check-settings`.
    pub fn table(&self) -> Vec<(&'static str, String, From)> {
        let c = &self.choices;
        let d = &self.display;
        let o = &self.touch.orientation;
        let after = |t: Option<Duration>| t.map(|t| num(t.as_secs_f64()));
        let list = |v: Vec<String>| v.join(", ");
        ROWS.iter()
            .map(|&key| {
                let v = match key {
                    "display.device" => d.device.display().to_string(),
                    "display.channel-order" => d.channel_order.word().into(),
                    "display.backlight" => d.backlight.clone(),
                    "display.brightness" => format!("{} %", d.levels.full),
                    "display.dim" => match after(d.dim.dim_after) {
                        Some(s) => format!("after {s} s, to {} %", d.levels.dim),
                        None => "never".into(),
                    },
                    "display.off" => match after(d.dim.off_after) {
                        Some(s) if d.dim.off_while_busy => {
                            format!("after {s} s, also while printing")
                        }
                        Some(s) => format!("after {s} s, not while printing"),
                        None => "never".into(),
                    },
                    "display.rotate" => format!("{}", d.rotate.degrees()),
                    "performance" => self.performance.word().into(),
                    "layout" if self.choices.layouts.is_empty() => "none".into(),
                    "layout" => list(
                        self.choices
                            .layouts
                            .iter()
                            .map(|b| format!("\"{}\"", b.name.text()))
                            .collect(),
                    ),
                    "touch.device" => self.touch.device.clone(),
                    "touch.swap-xy" => yes(o.swap_xy).into(),
                    "touch.invert-x" => yes(o.invert_x).into(),
                    "touch.invert-y" => yes(o.invert_y).into(),
                    "touch.drag-px" => format!("{} px", num(f64::from(c.drag_px))),
                    "theme" => self.theme.word().into(),
                    "accent" => self.accent.word().into(),
                    "screens" => c
                        .screens
                        .iter()
                        .filter_map(|s| Screen::ALL.iter().find(|(_, x)| x == s))
                        .map(|(w, _)| *w)
                        .collect::<Vec<_>>()
                        .join(" "),
                    "home.macro" if c.home_macros.is_empty() => "none".into(),
                    "home.macro" => list(
                        c.home_macros
                            .iter()
                            .map(|m| {
                                format!(
                                    "{} ({}{})",
                                    m.name,
                                    m.label,
                                    if m.ask { ", asks" } else { "" }
                                )
                            })
                            .collect(),
                    ),
                    "preheat" => list(
                        c.presets
                            .iter()
                            .map(|p| format!("{} {}/{}", p.name, num(p.hotend), num(p.bed)))
                            .collect(),
                    ),
                    "jog-steps" => steps(&c.jog_steps),
                    "extrude-steps" => steps(&c.e_steps),
                    "tune-steps.z" => format!("{} mm", num(c.z_step)),
                    "tune-steps.speed" => format!("{} %", num(c.speed_step)),
                    "tune-steps.flow" => format!("{} %", num(c.flow_step)),
                    "tune-steps.fan" => format!("{} %", num(c.fan_step)),
                    "bed-heater" => c.bed.clone().unwrap_or_else(|| {
                        "the first heater with `bed` or `plate` in its name".into()
                    }),
                    "confirm.cancel" => yes(c.confirm.cancel).into(),
                    "confirm.delete" => yes(c.confirm.delete).into(),
                    "confirm.all-off" => yes(c.confirm.all_off).into(),
                    "confirm.print" => yes(c.confirm.print).into(),
                    "confirm.reconnect" => yes(c.confirm.reconnect).into(),
                    "confirm.reload" => yes(c.confirm.reload).into(),
                    "confirm.macros" => yes(c.confirm.macros).into(),
                    "confirm.recover" => "#true (always; not a setting)".into(),
                    _ => String::new(),
                };
                (key, v, self.source(key))
            })
            .collect()
    }
}

fn steps(v: &[f64]) -> String {
    let s: Vec<String> = v.iter().map(|x| num(*x)).collect();
    format!("{} mm", s.join(" "))
}

/// The file's place: `$XDG_CONFIG_HOME/kiseki/gui.kdl`, else
/// `$HOME/.config/kiseki/gui.kdl` (`None`: neither is set). A relative
/// `XDG_CONFIG_HOME` is ignored (the XDG rule).
pub fn default_path(xdg: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match (xdg.filter(|p| p.is_absolute()), home) {
        (Some(x), _) => Some(x.join("kiseki").join("gui.kdl")),
        (None, Some(h)) => Some(h.join(".config").join("kiseki").join("gui.kdl")),
        (None, None) => None,
    }
}

/// The file read: the settings and the problems. A missing file sets
/// nothing and has none, unless it was named (`named`: `--settings`).
///
/// The read never blocks and is bounded (`kiseki_tui::settings::read`):
/// only a regular file of at most [`MAX_BYTES`] in UTF-8 is read; a
/// FIFO, a device, a directory or a socket is refused with what it is.
/// At most [`MAX_PROBLEMS`] problems are reported, then "and N more
/// problems".
pub fn load(path: &Path, named: bool) -> (Settings, Vec<Diagnostic>) {
    use kiseki_tui::settings::Read;
    let (s, mut d) = match kiseki_tui::settings::read(path) {
        Ok(src) => parse(path, &src),
        Err(Read::Missing) if !named => (Settings::default(), vec![]),
        Err(e) => (
            Settings::default(),
            vec![Diagnostic::file(
                path,
                format!("cannot read the settings file: {}", e.why()),
                Some("the defaults are used".into()),
            )],
        ),
    };
    if d.len() > MAX_PROBLEMS {
        let more = d.len() - MAX_PROBLEMS;
        d.truncate(MAX_PROBLEMS);
        d.push(Diagnostic::file(
            path,
            format!("and {more} more problems"),
            None,
        ));
    }
    (s, d)
}

/// A problem as one line: `FILE:LINE: message (help)`, control
/// characters escaped.
pub fn line(d: &Diagnostic) -> String {
    let mut s = d.file.display().to_string();
    if let Some((l, _)) = d.location {
        s.push_str(&format!(":{l}"));
    }
    s.push_str(": ");
    s.push_str(&d.message);
    if let Some(h) = &d.help {
        s.push_str(&format!(" ({h})"));
    }
    kiseki_api::text::escape_controls(&s)
}

// ------------------------------------------------------------------ parse

fn names_stop(word: &str) -> bool {
    let w = word.to_lowercase().replace('_', "-");
    STOP_WORDS.contains(&w.as_str())
}

fn off(n: &KdlNode) -> usize {
    n.name().span().offset()
}

/// A key not used here: the stop refused, a later version's key
/// (`later`) said so, else unknown with a suggestion from `known`.
fn unknown(ctx: &mut Ctx<'_>, n: &KdlNode, parent: Option<&str>, known: &[&str], later: &[&str]) {
    let key = n.name().value();
    if names_stop(key) {
        ctx.err(off(n), format!("`{key}`: {STOP_REFUSED}"));
    } else if later.contains(&key) {
        ctx.err(
            off(n),
            format!("`{key}` is not built yet in this version; ignored"),
        );
    } else {
        let help = format!(
            "{}{}: {}",
            kiseki_kdl::did_you_mean(key, known.iter().copied()),
            match parent {
                Some(p) => format!("`{p}` children are"),
                None => "the keys are".into(),
            },
            known.join(", ")
        );
        let msg = match parent {
            Some(p) => format!("unknown key `{key}` in `{p}`"),
            None => format!("unknown key `{key}`"),
        };
        ctx.err_help(off(n), msg, Some(help));
    }
}

/// Checks a node's shape: no type annotations, at most `max_args`
/// arguments, properties from `props` (each once; one naming the stop
/// refused, `recover` on `confirm` refused), children only if `kids`.
/// Every problem is reported; the caller uses what is good.
fn shape(ctx: &mut Ctx<'_>, n: &KdlNode, max_args: usize, props: &[&str], kids: bool) {
    let what = n.name().value();
    if n.ty().is_some() {
        ctx.err(
            n.span().offset(),
            "type annotations are not used in this file format",
        );
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut nargs = 0usize;
    for e in n.entries() {
        let at = e.span().offset();
        if e.ty().is_some() {
            ctx.err(at, "type annotations are not used in this file format");
        }
        match e.name() {
            None => {
                nargs += 1;
                if max_args != usize::MAX && nargs == max_args + 1 {
                    ctx.err(
                        at,
                        format!(
                            "`{what}` takes {max_args} argument{}",
                            if max_args == 1 { "" } else { "s" }
                        ),
                    );
                }
            }
            Some(k) => {
                let k = k.value();
                if names_stop(k) {
                    ctx.err(at, format!("`{k}=`: {STOP_REFUSED}"));
                } else if what == "confirm" && k == "recover" {
                    ctx.err(at, format!("`recover=`: {RECOVER_REFUSED}"));
                } else if !props.contains(&k) {
                    let help = if props.is_empty() {
                        format!("`{what}` takes no properties")
                    } else {
                        format!(
                            "{}`{what}` properties are: {}",
                            kiseki_kdl::did_you_mean(k, props.iter().copied()),
                            props.join(", ")
                        )
                    };
                    ctx.err_help(
                        at,
                        format!("unknown property `{k}` on `{what}`"),
                        Some(help),
                    );
                } else if seen.contains(&k) {
                    ctx.err(at, format!("duplicate property `{k}`"));
                } else {
                    seen.push(k);
                }
            }
        }
    }
    if !kids && n.children().is_some_and(|c| !c.nodes().is_empty()) {
        ctx.err(n.span().offset(), format!("`{what}` takes no children"));
    }
}

/// Property `key` (the first, if repeated).
fn prop<'a>(n: &'a KdlNode, key: &str) -> Option<&'a KdlEntry> {
    kiseki_kdl::prop(n, key)
}

/// A finite number in `lo..=hi` (`what`: the name in the message).
fn ranged(ctx: &mut Ctx<'_>, e: &KdlEntry, what: &str, lo: f64, hi: f64) -> Option<f64> {
    let v = kiseki_kdl::v_finite(ctx, e)?;
    if !(lo..=hi).contains(&v) {
        ctx.err(
            e.span().offset(),
            format!("`{what}` {v} is outside {}..={}", num(lo), num(hi)),
        );
        return None;
    }
    Some(v)
}

/// A finite number above 0 and at most `hi`.
fn positive(ctx: &mut Ctx<'_>, e: &KdlEntry, what: &str, hi: f64) -> Option<f64> {
    let v = kiseki_kdl::v_finite(ctx, e)?;
    if !(v > 0.0 && v <= hi) {
        ctx.err(
            e.span().offset(),
            format!("`{what}` {v} must be above 0 and at most {}", num(hi)),
        );
        return None;
    }
    Some(v)
}

/// A whole percent in `lo..=100`.
fn percent(ctx: &mut Ctx<'_>, e: &KdlEntry, what: &str, lo: u8) -> Option<u8> {
    let v = kiseki_kdl::v_int::<i64>(ctx, e)?;
    if !(i64::from(lo)..=100).contains(&v) {
        ctx.err(
            e.span().offset(),
            format!("`{what}` {v} is outside {lo}..=100 (percent)"),
        );
        return None;
    }
    u8::try_from(v).ok()
}

/// A non-empty string without control characters.
fn text(ctx: &mut Ctx<'_>, e: &KdlEntry, what: &str) -> Option<String> {
    let s = kiseki_kdl::v_str(ctx, e)?;
    if s.is_empty() || s.chars().any(char::is_control) {
        ctx.err(
            e.span().offset(),
            format!("`{what}` must be non-empty text without control characters"),
        );
        return None;
    }
    Some(s)
}

/// The one argument of a child like `device "/dev/fb0"`.
fn one_arg<'a>(ctx: &mut Ctx<'_>, n: &'a KdlNode, what: &str) -> Option<&'a KdlEntry> {
    shape(ctx, n, 1, &[], false);
    kiseki_kdl::arg(ctx, n, 0, what)
}

/// A word from `table`.
fn word<T: Copy>(ctx: &mut Ctx<'_>, e: &KdlEntry, key: &str, table: &[(&str, T)]) -> Option<T> {
    let w = kiseki_kdl::v_str(ctx, e)?;
    match table.iter().find(|(k, _)| *k == w) {
        Some((_, v)) => Some(*v),
        None => {
            let words: Vec<&str> = table.iter().map(|(k, _)| *k).collect();
            ctx.err_help(
                e.span().offset(),
                format!("`{key}`: unknown value \"{w}\""),
                Some(format!(
                    "{}one of: {}",
                    kiseki_kdl::did_you_mean(&w, words.iter().copied()),
                    words.join(", ")
                )),
            );
            None
        }
    }
}

/// `after-s=` of `dim` or `off`: `Some(None)` when absent, `None` when
/// bad (reported).
fn after(ctx: &mut Ctx<'_>, n: &KdlNode) -> Option<Option<Duration>> {
    match prop(n, "after-s") {
        None => Some(None),
        Some(e) => {
            let key = n.name().value();
            let (lo, hi) = if key == "off" {
                OFF_AFTER_S
            } else {
                DIM_AFTER_S
            };
            ranged(ctx, e, &format!("{key} after-s"), lo, hi)
                .map(|v| Some(Duration::from_secs_f64(v)))
        }
    }
}

/// `dim #false` / `off #false`: `Some(false)`; no argument or `#true`:
/// `Some(true)`; anything else: `None` (reported).
fn enabled(ctx: &mut Ctx<'_>, n: &KdlNode) -> Option<bool> {
    match kiseki_kdl::args(n).next() {
        None => Some(true),
        Some(e) => kiseki_kdl::v_bool(ctx, e),
    }
}

/// Parse the text of a settings file: the defaults with what it sets,
/// and its problems. Never panics, on any text.
pub fn parse(path: &Path, src: &str) -> (Settings, Vec<Diagnostic>) {
    let mut ctx = Ctx::new(path, src);
    let mut s = Settings::default();
    let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
        return (s, ctx.errors);
    };
    let mut seen: Vec<String> = Vec::new();
    let mut presets: Vec<Preset> = Vec::new();
    let place = |off: usize| Place {
        file: path.to_path_buf(),
        at: kiseki_kdl::line_col(src, off),
    };
    for n in doc.nodes() {
        let key = n.name().value();
        if !KEYS.contains(&key) || TOP_LATER.contains(&key) {
            unknown(&mut ctx, n, None, &KEYS, &TOP_LATER);
            continue;
        }
        if key != "preheat" && key != "layout" && !kiseki_kdl::once(&mut ctx, &mut seen, n) {
            continue;
        }
        match key {
            "format-version" => format_version(&mut ctx, n),
            "display" => display(&mut ctx, n, &mut s),
            "touch" => touch(&mut ctx, n, &mut s),
            "theme" => theme(&mut ctx, n, &mut s),
            "screens" => screens(&mut ctx, n, &mut s),
            "home" => home(&mut ctx, n, &mut s),
            "preheat" => preheat(&mut ctx, n, &mut presets),
            "jog-steps" => {
                if let Some(v) = step_list(&mut ctx, n, 4) {
                    s.choices.jog_steps = v;
                    s.from.insert("jog-steps", From::File);
                }
            }
            "extrude-steps" => {
                if let Some(v) = step_list(&mut ctx, n, 3) {
                    s.choices.e_steps = v;
                    s.from.insert("extrude-steps", From::File);
                }
            }
            "tune-steps" => tune_steps(&mut ctx, n, &mut s),
            "bed-heater" => {
                shape(&mut ctx, n, 1, &[], false);
                if let Some(v) = kiseki_kdl::name_arg(&mut ctx, n) {
                    s.choices.bed = Some(v);
                    s.from.insert("bed-heater", From::File);
                }
            }
            "confirm" => confirm(&mut ctx, n, &mut s),
            "performance" => {
                if let Some(e) = one_arg(&mut ctx, n, "\"full\", \"normal\", \"lite\" or \"auto\"")
                    && let Some(v) = word(&mut ctx, e, "performance", &Level::WORDS)
                {
                    s.performance = v;
                    s.from.insert("performance", From::File);
                }
            }
            "layout" => {
                if let Some(b) = layout(&mut ctx, n, &place, &s.choices.layouts) {
                    s.choices.layouts.push(b);
                    s.from.insert("layout", From::File);
                }
            }
            _ => {}
        }
    }
    if !presets.is_empty() {
        s.choices.presets = presets;
        s.from.insert("preheat", From::File);
    }
    s.touch.orientation.rotate = s.display.rotate;
    (s, ctx.errors)
}

fn format_version(ctx: &mut Ctx<'_>, n: &KdlNode) {
    if let Some(e) = one_arg(ctx, n, "a version number")
        && let Some(v) = kiseki_kdl::v_int::<i64>(ctx, e)
        && v != FORMAT_VERSION
    {
        ctx.err(
            e.span().offset(),
            format!(
                "format-version {v} is not known: this ks-gui reads version \
                 {FORMAT_VERSION}; the file is read as version {FORMAT_VERSION}"
            ),
        );
    }
}

/// The children of a block: each known one once (but `repeatable`); an
/// unknown, stop or later-version (`later`) child reported. Gives the
/// children to use.
fn block<'a>(
    ctx: &mut Ctx<'_>,
    n: &'a KdlNode,
    known: &[&str],
    later: &[&str],
    repeatable: &[&str],
) -> Vec<&'a KdlNode> {
    shape(ctx, n, 0, &[], true);
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for c in kiseki_kdl::children(n) {
        let k = c.name().value();
        if !known.contains(&k) || later.contains(&k) {
            unknown(ctx, c, Some(n.name().value()), known, later);
            continue;
        }
        if !repeatable.contains(&k) && !kiseki_kdl::once(ctx, &mut seen, c) {
            continue;
        }
        out.push(c);
    }
    out
}

fn display(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    // Where the file set `dim to=` (checked against the brightness last).
    let mut dim_at = None;
    for c in block(ctx, n, &DISPLAY_KEYS, &DISPLAY_LATER, &[]) {
        match c.name().value() {
            "device" => {
                if let Some(e) = one_arg(ctx, c, "a framebuffer device")
                    && let Some(v) = text(ctx, e, "device")
                {
                    s.display.device = PathBuf::from(v);
                    s.from.insert("display.device", From::File);
                }
            }
            "channel-order" => {
                if let Some(e) = one_arg(ctx, c, "\"rgb\" or \"bgr\"")
                    && let Some(v) = word(ctx, e, "channel-order", &ChannelOrder::WORDS)
                {
                    s.display.channel_order = v;
                    s.from.insert("display.channel-order", From::File);
                }
            }
            "backlight" => {
                if let Some(e) = one_arg(ctx, c, "\"auto\", \"none\" or a directory")
                    && let Some(v) = text(ctx, e, "backlight")
                {
                    s.display.backlight = v;
                    s.from.insert("display.backlight", From::File);
                }
            }
            "rotate" => {
                if let Some(e) = one_arg(ctx, c, "0, 90, 180 or 270")
                    && let Some(v) = kiseki_kdl::v_int::<i64>(ctx, e)
                {
                    match Rotation::of_degrees(v) {
                        Some(r) => {
                            s.display.rotate = r;
                            s.from.insert("display.rotate", From::File);
                        }
                        None => ctx.err_help(
                            e.span().offset(),
                            format!("`rotate` {v} is not a quarter turn"),
                            Some("one of: 0, 90, 180, 270 (degrees clockwise)".to_string()),
                        ),
                    }
                }
            }
            "brightness" => {
                if let Some(e) = one_arg(ctx, c, "a percent")
                    && let Some(v) = percent(ctx, e, "brightness", MIN_BRIGHTNESS)
                {
                    s.display.levels.full = v;
                    s.from.insert("display.brightness", From::File);
                }
            }
            "dim" => {
                shape(ctx, c, 1, &DIM_PROPS, false);
                let on = enabled(ctx, c);
                let t = after(ctx, c);
                let to = prop(c, "to").and_then(|e| {
                    let v = percent(ctx, e, "dim to", MIN_DIM)?;
                    dim_at = Some(e.span().offset());
                    Some(v)
                });
                match on {
                    Some(false) => {
                        s.display.dim.dim_after = None;
                        s.from.insert("display.dim", From::File);
                    }
                    Some(true) => {
                        if let Some(Some(t)) = t {
                            s.display.dim.dim_after = Some(t);
                            s.from.insert("display.dim", From::File);
                        }
                        if let Some(to) = to {
                            s.display.levels.dim = to;
                            s.from.insert("display.dim", From::File);
                        }
                    }
                    None => {}
                }
            }
            "off" => {
                shape(ctx, c, 1, &OFF_PROPS, false);
                let on = enabled(ctx, c);
                let t = after(ctx, c);
                let busy = prop(c, "while-printing").and_then(|e| kiseki_kdl::v_bool(ctx, e));
                match on {
                    Some(false) => {
                        s.display.dim.off_after = None;
                        s.from.insert("display.off", From::File);
                    }
                    Some(true) => {
                        if let Some(Some(t)) = t {
                            s.display.dim.off_after = Some(t);
                            s.from.insert("display.off", From::File);
                        }
                        if let Some(b) = busy {
                            s.display.dim.off_while_busy = b;
                            s.from.insert("display.off", From::File);
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
    // Dimming never brightens: a `dim to=` above the brightness is the
    // brightness (a problem when the file set it).
    let l = &mut s.display.levels;
    if l.dim > l.full {
        if let Some(at) = dim_at {
            ctx.err(
                at,
                format!(
                    "`dim to={}` is above the brightness {}; the brightness is used",
                    l.dim, l.full
                ),
            );
        }
        l.dim = l.full;
    }
}

fn touch(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    for c in block(ctx, n, &TOUCH_KEYS, &[], &[]) {
        let k = c.name().value();
        if k == "drag-px" {
            if let Some(e) = one_arg(ctx, c, "a distance in pixels")
                && let Some(v) = ranged(ctx, e, "drag-px", DRAG_PX.0, DRAG_PX.1)
            {
                s.choices.drag_px = v as f32;
                s.from.insert("touch.drag-px", From::File);
            }
            continue;
        }
        if k == "device" {
            if let Some(e) = one_arg(ctx, c, "\"auto\", \"none\" or an input device")
                && let Some(v) = text(ctx, e, "device")
            {
                s.touch.device = v;
                s.from.insert("touch.device", From::File);
            }
            continue;
        }
        let Some(v) = one_arg(ctx, c, "#true or #false").and_then(|e| kiseki_kdl::v_bool(ctx, e))
        else {
            continue;
        };
        let o = &mut s.touch.orientation;
        let row = match k {
            "swap-xy" => {
                o.swap_xy = v;
                "touch.swap-xy"
            }
            "invert-x" => {
                o.invert_x = v;
                "touch.invert-x"
            }
            _ => {
                o.invert_y = v;
                "touch.invert-y"
            }
        };
        s.from.insert(row, From::File);
    }
}

fn theme(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    shape(ctx, n, 1, &["accent"], false);
    if let Some(e) = kiseki_kdl::arg(ctx, n, 0, "\"graphite\" or \"paper\"")
        && let Some(t) = word(ctx, e, "theme", &Theme::WORDS)
    {
        s.theme = t;
        s.from.insert("theme", From::File);
    }
    if let Some(e) = prop(n, "accent")
        && let Some(a) = word(ctx, e, "accent", &Accent::WORDS)
    {
        s.accent = a;
        s.from.insert("accent", From::File);
    }
}

fn screens(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    shape(ctx, n, usize::MAX, &[], false);
    if kiseki_kdl::arg(ctx, n, 0, "a screen").is_none() {
        return;
    }
    let words: Vec<&str> = Screen::ALL.iter().map(|(w, _)| *w).collect();
    let mut out: Vec<Screen> = Vec::new();
    for e in kiseki_kdl::args(n) {
        let Some(w) = kiseki_kdl::v_str(ctx, e) else {
            continue;
        };
        match Screen::ALL.iter().find(|(k, _)| *k == w) {
            None => ctx.err_help(
                e.span().offset(),
                format!("`screens`: unknown screen \"{w}\"; left out"),
                Some(format!(
                    "{}the screens are: {}",
                    kiseki_kdl::did_you_mean(&w, words.iter().copied()),
                    words.join(", ")
                )),
            ),
            Some((_, sc)) if out.contains(sc) => ctx.err(
                e.span().offset(),
                format!("`screens`: \"{w}\" is named twice; the second is left out"),
            ),
            Some((_, sc)) => out.push(*sc),
        }
    }
    if !out.contains(&Screen::Home) {
        ctx.err(
            n.span().offset(),
            "`screens`: \"home\" is always on the rail; added first",
        );
        out.insert(0, Screen::Home);
    }
    if !out.contains(&Screen::More) {
        ctx.err(
            n.span().offset(),
            "`screens`: \"more\" is always on the rail; added last",
        );
        out.push(Screen::More);
    }
    s.choices.screens = out;
    s.from.insert("screens", From::File);
}

fn home(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    let mut macros: Vec<HomeMacro> = Vec::new();
    for c in block(ctx, n, &HOME_KEYS, &HOME_LATER, &["macro"]) {
        shape(ctx, c, 1, &MACRO_PROPS, false);
        let Some(e) = kiseki_kdl::arg(ctx, c, 0, "a macro name") else {
            continue;
        };
        let Some(name) = kiseki_kdl::v_str(ctx, e) else {
            continue;
        };
        if name.is_empty()
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            ctx.err_help(
                e.span().offset(),
                format!("`macro`: \"{name}\" is not a macro name"),
                Some("a macro name is letters, digits and `_`"),
            );
            continue;
        }
        let name = name.to_ascii_uppercase();
        let mut label = name.clone();
        if let Some(e) = prop(c, "label")
            && let Some(l) = text(ctx, e, "label")
        {
            if l.chars().count() > MAX_LABEL {
                ctx.err(
                    e.span().offset(),
                    format!(
                        "`label` is longer than {MAX_LABEL} characters; the macro's name is shown"
                    ),
                );
            } else {
                label = l;
            }
        }
        let ask = prop(c, "ask")
            .and_then(|e| kiseki_kdl::v_bool(ctx, e))
            .unwrap_or(false);
        if macros.len() == MAX_MACROS {
            ctx.err(
                off(c),
                format!("at most {MAX_MACROS} macro buttons on Home; `{name}` is left out"),
            );
            continue;
        }
        macros.push(HomeMacro { name, label, ask });
    }
    if !macros.is_empty() {
        s.choices.home_macros = macros;
        s.from.insert("home.macro", From::File);
    }
}

fn preheat(ctx: &mut Ctx<'_>, n: &KdlNode, presets: &mut Vec<Preset>) {
    shape(ctx, n, 1, &["hotend", "bed"], false);
    let name = kiseki_kdl::arg(ctx, n, 0, "a name").and_then(|e| {
        let v = text(ctx, e, "preheat")?;
        if v.chars().count() > MAX_PRESET_NAME {
            ctx.err(
                e.span().offset(),
                format!("a preset's name is at most {MAX_PRESET_NAME} characters"),
            );
            return None;
        }
        Some(v)
    });
    let mut target = |key: &str| {
        let e = kiseki_kdl::req(ctx, n, key)?;
        ranged(ctx, e, key, 0.0, MAX_TARGET)
    };
    let hotend = target("hotend");
    let bed = target("bed");
    let (Some(name), Some(hotend), Some(bed)) = (name, hotend, bed) else {
        return;
    };
    if presets.len() == MAX_PRESETS {
        ctx.err(
            off(n),
            format!("at most {MAX_PRESETS} preheat presets; `{name}` is left out"),
        );
        return;
    }
    presets.push(Preset { name, hotend, bed });
}

/// Exactly `count` steps, each above 0 and at most [`MAX_STEP_MM`],
/// strictly increasing (`None`: reported; the default steps hold).
fn step_list(ctx: &mut Ctx<'_>, n: &KdlNode, count: usize) -> Option<Vec<f64>> {
    let key = n.name().value();
    shape(ctx, n, usize::MAX, &[], false);
    let entries: Vec<&KdlEntry> = kiseki_kdl::args(n).collect();
    if entries.len() != count {
        ctx.err(
            n.span().offset(),
            format!(
                "`{key}` takes exactly {count} steps, found {}; the default steps are used",
                entries.len()
            ),
        );
        return None;
    }
    let mut out: Vec<f64> = Vec::with_capacity(count);
    let mut ok = true;
    for e in entries {
        match positive(ctx, e, key, MAX_STEP_MM) {
            Some(v) => {
                if out.last().is_some_and(|last| v <= *last) {
                    ctx.err(
                        e.span().offset(),
                        format!("`{key}`: each step must be larger than the one before"),
                    );
                    ok = false;
                }
                out.push(v);
            }
            None => ok = false,
        }
    }
    ok.then_some(out)
}

fn tune_steps(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    shape(ctx, n, 0, &TUNE_PROPS, false);
    let c = &mut s.choices;
    for (key, lo, hi, slot, row) in [
        ("z", 0.001, 1.0, &mut c.z_step, "tune-steps.z"),
        ("speed", 1.0, 100.0, &mut c.speed_step, "tune-steps.speed"),
        ("flow", 1.0, 100.0, &mut c.flow_step, "tune-steps.flow"),
        ("fan", 1.0, 100.0, &mut c.fan_step, "tune-steps.fan"),
    ] {
        if let Some(e) = prop(n, key)
            && let Some(v) = ranged(ctx, e, &format!("tune-steps {key}"), lo, hi)
        {
            *slot = v;
            s.from.insert(row, From::File);
        }
    }
}

fn confirm(ctx: &mut Ctx<'_>, n: &KdlNode, s: &mut Settings) {
    shape(ctx, n, 0, &CONFIRM_PROPS, false);
    let c = &mut s.choices.confirm;
    for (key, slot, row) in [
        ("cancel", &mut c.cancel, "confirm.cancel"),
        ("delete", &mut c.delete, "confirm.delete"),
        ("all-off", &mut c.all_off, "confirm.all-off"),
        ("print", &mut c.print, "confirm.print"),
        ("reconnect", &mut c.reconnect, "confirm.reconnect"),
        ("reload", &mut c.reload, "confirm.reload"),
        ("macros", &mut c.macros, "confirm.macros"),
    ] {
        if let Some(e) = prop(n, key)
            && let Some(v) = kiseki_kdl::v_bool(ctx, e)
        {
            *slot = v;
            s.from.insert(row, From::File);
        }
    }
    // User decision U14: Recover always asks; nothing here can say
    // otherwise (`recover=` is refused by `shape`, and the view asks
    // Recover's question whatever the choices say).
}

/// A `layout` block (proposal section 9.1): its problems reported, the
/// block if its name is good and not taken by an earlier block. A
/// screen's grid with a bad `columns=` or no panel is left out (its
/// built-in arrangement holds); an unknown or repeated panel is left out.
fn layout(
    ctx: &mut Ctx<'_>,
    n: &KdlNode,
    place: &dyn Fn(usize) -> Place,
    earlier: &[Block],
) -> Option<Block> {
    // The name is the one argument; the children are checked by `block`.
    shape(ctx, n, 1, &[], true);
    let mut seen = Vec::new();
    let mut kids = Vec::new();
    for c in kiseki_kdl::children(n) {
        let k = c.name().value();
        if !LAYOUT_KEYS.contains(&k) {
            if ["files", "move", "calibrate", "more"].contains(&k) {
                ctx.err(
                    off(c),
                    format!("`layout`: only home and heat can be arranged, not `{k}`; ignored"),
                );
            } else {
                unknown(ctx, c, Some("layout"), &LAYOUT_KEYS, &[]);
            }
            continue;
        }
        if kiseki_kdl::once(ctx, &mut seen, c) {
            kids.push(c);
        }
    }
    let Some(e) = kiseki_kdl::args(n).next() else {
        ctx.err_help(
            off(n),
            "`layout` needs a name: a size class or a size in pixels; not used",
            Some("e.g. layout \"480x272\" { ... } or layout \"small\" { ... }".to_string()),
        );
        return None;
    };
    let w = kiseki_kdl::v_str(ctx, e)?;
    let name = match Class::WORDS.iter().find(|(k, _)| *k == w) {
        Some((_, c)) => Name::Class(*c),
        None => match crate::parse_size(&w) {
            Ok((x, y)) => Name::Size(x, y),
            Err(_) => {
                let words: Vec<&str> = Class::WORDS.iter().map(|(k, _)| *k).collect();
                ctx.err_help(
                    e.span().offset(),
                    format!("`layout` \"{w}\" is neither a size class nor a size; not used"),
                    Some(format!(
                        "{}a class ({}) or WIDTHxHEIGHT in pixels, e.g. \"480x272\"",
                        kiseki_kdl::did_you_mean(&w, words.iter().copied()),
                        words.join(", ")
                    )),
                );
                return None;
            }
        },
    };
    if earlier.iter().any(|b| b.name == name) {
        ctx.err(
            off(n),
            format!(
                "`layout` \"{}\" is given twice; the first counts",
                name.text()
            ),
        );
        return None;
    }
    let mut b = Block {
        name,
        rail: Rail::Default,
        home: None,
        heat: None,
        place: place(off(n)),
    };
    for c in kids {
        match c.name().value() {
            "rail" => {
                if let Some(e) = one_arg(ctx, c, "\"left\", \"bottom\" or \"none\"")
                    && let Some(r) = word(ctx, e, "rail", &Rail::WORDS)
                {
                    b.rail = r;
                }
            }
            "home" => b.home = grid(ctx, c, LScreen::Home, place),
            _ => b.heat = grid(ctx, c, LScreen::Heat, place),
        }
    }
    Some(b)
}

/// A screen's grid in a `layout` block.
fn grid(
    ctx: &mut Ctx<'_>,
    n: &KdlNode,
    screen: LScreen,
    place: &dyn Fn(usize) -> Place,
) -> Option<GridBlock> {
    shape(ctx, n, 0, &["columns"], true);
    let sw = screen.word();
    let columns = match prop(n, "columns") {
        None => Some(1),
        Some(e) => match kiseki_kdl::v_int::<i64>(ctx, e) {
            Some(v) if (1..=i64::from(MAX_COLUMNS)).contains(&v) => u32::try_from(v).ok(),
            Some(v) => {
                ctx.err(
                    e.span().offset(),
                    format!(
                        "`{sw} columns={v}` is outside 1..={MAX_COLUMNS}; {sw} keeps its own \
                         arrangement"
                    ),
                );
                None
            }
            None => None,
        },
    };
    let words: Vec<&str> = screen.panels().iter().map(|(w, _)| *w).collect();
    let mut panels: Vec<Named> = Vec::new();
    for c in kiseki_kdl::children(n) {
        if c.name().value() != "panel" {
            unknown(ctx, c, Some(sw), &["panel"], &[]);
            continue;
        }
        shape(ctx, c, 1, &["tall"], false);
        let Some(e) = kiseki_kdl::arg(ctx, c, 0, "a panel's name") else {
            continue;
        };
        let Some(w) = kiseki_kdl::v_str(ctx, e) else {
            continue;
        };
        let Some((_, p)) = screen.panels().iter().find(|(k, _)| *k == w) else {
            ctx.err_help(
                e.span().offset(),
                format!("`{sw}`: unknown panel \"{w}\"; left out"),
                Some(format!(
                    "{}{sw}'s panels are: {}",
                    kiseki_kdl::did_you_mean(&w, words.iter().copied()),
                    words.join(", ")
                )),
            );
            continue;
        };
        if panels.iter().any(|x| x.panel == *p) {
            ctx.err(
                e.span().offset(),
                format!("`{sw}`: panel \"{w}\" is named twice; the second is left out"),
            );
            continue;
        }
        let tall = match prop(c, "tall") {
            None => false,
            Some(t) => kiseki_kdl::v_bool(ctx, t).unwrap_or(false),
        };
        panels.push(Named {
            panel: *p,
            tall,
            place: place(c.span().offset()),
        });
    }
    let columns = columns?;
    if panels.is_empty() {
        ctx.err(
            off(n),
            format!("`{sw}` names no panel; it keeps its own arrangement"),
        );
        return None;
    }
    Some(GridBlock {
        columns,
        panels,
        place: place(off(n)),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn p(src: &str) -> (Settings, Vec<String>) {
        let (s, d) = parse(Path::new("/x/gui.kdl"), src);
        (s, d.iter().map(line).collect())
    }

    #[test]
    fn settings_path_follows_xdg() {
        assert_eq!(
            default_path(Some(Path::new("/c")), Some(Path::new("/h"))),
            Some(PathBuf::from("/c/kiseki/gui.kdl"))
        );
        assert_eq!(
            default_path(Some(Path::new("rel")), Some(Path::new("/h"))),
            Some(PathBuf::from("/h/.config/kiseki/gui.kdl"))
        );
        assert_eq!(default_path(None, None), None);
    }

    #[test]
    fn settings_empty_file_is_the_defaults() {
        let (s, d) = p("");
        assert!(d.is_empty());
        assert_eq!(s, Settings::default());
        assert!(s.table().iter().all(|(_, _, f)| *f == From::Default));
        assert_eq!(s.table().len(), ROWS.len());
        assert!(s.table().iter().all(|(_, v, _)| !v.is_empty()));
    }

    #[test]
    fn settings_stop_words_are_matched_loosely() {
        for w in [
            "stop",
            "ESTOP",
            "e_stop",
            "Emergency-Stop",
            "emergency_stop",
        ] {
            assert!(names_stop(w), "{w}");
        }
        for w in ["stops", "cancel", "top"] {
            assert!(!names_stop(w), "{w}");
        }
    }

    #[test]
    fn settings_one_bad_property_keeps_the_others() {
        let (s, d) = p("tune-steps z=0.05 speed=500 flow=2 fan=#true\n");
        assert_eq!(d.len(), 2, "{d:?}");
        assert_eq!(s.choices.z_step, 0.05);
        assert_eq!(s.choices.speed_step, 5.0);
        assert_eq!(s.choices.flow_step, 2.0);
        assert_eq!(s.choices.fan_step, 10.0);
    }

    #[test]
    fn settings_line_is_file_line_message_and_help() {
        let (_, d) = p("\nthem \"paper\"\n");
        assert_eq!(
            d,
            vec![
                "/x/gui.kdl:2: unknown key `them` (did you mean `theme`? the keys are: \
                 format-version, display, touch, theme, screens, home, preheat, jog-steps, \
                 extrude-steps, tune-steps, bed-heater, confirm, performance, layout)"
                    .to_string()
            ]
        );
    }
}
