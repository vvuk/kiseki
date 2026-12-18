// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The settings file (docs/proposals/tui-proposal.md section 9):
//! `$XDG_CONFIG_HOME/kiseki/tui.kdl` (default `~/.config/kiseki/tui.kdl`),
//! KDL v2 read through `kiseki-kdl`, read only (the TUI never writes it).
//!
//! ```kdl
//! theme "dark"            // dark | light
//! accent "blue"           // blue | violet | teal | magenta | slate
//! colour "auto"           // auto | truecolor | 256 | 16 | none
//! ascii #false            // #true: ASCII for box, block and braille characters
//! mouse #true
//! graphics "auto"         // auto | on | off | sixel | kitty | iterm2
//! tab "dashboard"         // the tab shown first
//! monitor-window 60       // the Monitor tab's window, s: 10 30 60 120 300 1800
//! ```
//!
//! A missing file is no problem (the defaults). An unknown key or a bad
//! value is reported (file, line, key) and takes its default; the rest is
//! used: a typo never keeps the TUI, and so its stop, from starting.
//! Flags beat the file; `NO_COLOR` beats the file's `colour`. Nothing in
//! the file touches the stop: its keys and window are fixed.

use crate::shell::Tab;
use crate::theme::{Accent, Depth, Scheme, Theme};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::{Ctx, Diagnostic};
use std::path::{Path, PathBuf};

/// The keys the file knows.
pub const KEYS: [&str; 8] = [
    "theme",
    "accent",
    "colour",
    "ascii",
    "mouse",
    "graphics",
    "tab",
    "monitor-window",
];

/// The graphics setting ([`crate::gfx`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Graphics {
    /// Ask the terminal; cells inside tmux and GNU screen.
    #[default]
    Auto,
    /// Ask the terminal, inside tmux and screen too.
    On,
    /// Cells only; nothing is asked.
    Off,
    /// Sixel, not asked (the cell size is).
    Sixel,
    /// The kitty graphics protocol, not asked.
    Kitty,
    /// iTerm2's inline images, not asked.
    Iterm2,
}

impl Graphics {
    /// Every word, in the order they are listed.
    pub const WORDS: [(&'static str, Graphics); 6] = [
        ("auto", Graphics::Auto),
        ("on", Graphics::On),
        ("off", Graphics::Off),
        ("sixel", Graphics::Sixel),
        ("kitty", Graphics::Kitty),
        ("iterm2", Graphics::Iterm2),
    ];

    /// Its word.
    pub fn word(self) -> &'static str {
        Graphics::WORDS
            .iter()
            .find(|(_, g)| *g == self)
            .map_or("auto", |(w, _)| w)
    }

    /// The setting of `word`.
    pub fn parse(word: &str) -> Option<Graphics> {
        Graphics::WORDS
            .iter()
            .find(|(w, _)| *w == word)
            .map(|(_, g)| *g)
    }
}

/// The colour depth asked for: detected, or one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Colour {
    /// From the terminal (`COLORTERM`, `TERM`, `NO_COLOR`).
    #[default]
    Auto,
    /// This depth.
    Is(Depth),
}

impl Colour {
    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Colour::Auto => "auto",
            Colour::Is(d) => d.word(),
        }
    }

    /// From its word.
    pub fn parse(w: &str) -> Option<Colour> {
        Some(match w {
            "auto" => Colour::Auto,
            "truecolor" | "24bit" => Colour::Is(Depth::True),
            "256" => Colour::Is(Depth::C256),
            "16" => Colour::Is(Depth::C16),
            "none" => Colour::Is(Depth::None),
            _ => return None,
        })
    }
}

/// What the file sets (`None`: not set, or set wrong).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct File {
    /// Dark or light.
    pub theme: Option<Scheme>,
    /// The accent.
    pub accent: Option<Accent>,
    /// The colour depth.
    pub colour: Option<Colour>,
    /// ASCII for drawing characters.
    pub ascii: Option<bool>,
    /// The mouse.
    pub mouse: Option<bool>,
    /// Graphics.
    pub graphics: Option<Graphics>,
    /// The first tab.
    pub tab: Option<Tab>,
    /// The Monitor tab's first window (index into `monitor::SPANS`).
    pub monitor_window: Option<usize>,
}

/// The file's place: `$XDG_CONFIG_HOME/kiseki/tui.kdl`, else
/// `$HOME/.config/kiseki/tui.kdl` (`None`: neither is set).
pub fn default_path(xdg: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match (xdg.filter(|p| p.is_absolute()), home) {
        (Some(x), _) => Some(x.join("kiseki").join("tui.kdl")),
        (None, Some(h)) => Some(h.join(".config").join("kiseki").join("tui.kdl")),
        (None, None) => None,
    }
}

/// The largest settings file read (a larger one is refused whole).
pub const MAX_BYTES: usize = 64 * 1024;

/// The problems reported at most; one more line counts the rest.
pub const MAX_PROBLEMS: usize = 20;

/// The file read: what it sets and its problems. A missing file sets
/// nothing and has none, unless it was named (`named`: `--settings`).
///
/// The read never blocks and is bounded: only a regular file is read (a
/// FIFO, a device, a directory or a socket is refused with what it is,
/// and opened without waiting: a FIFO with no writer does not hold the
/// TUI, and so its stop, from starting), at most [`MAX_BYTES`]; at most
/// [`MAX_PROBLEMS`] problems are reported, then "and N more problems".
pub fn load(path: &Path, named: bool) -> (File, Vec<Diagnostic>) {
    let (f, mut d) = match read(path) {
        Ok(src) => parse(path, &src),
        Err(Read::Missing) if !named => (File::default(), vec![]),
        Err(e) => (
            File::default(),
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
    (f, d)
}

/// Why a settings file could not be read ([`read`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// It is not there.
    Missing,
    /// Anything else, said.
    Other(String),
}

impl Read {
    /// Why, for people.
    pub fn why(&self) -> String {
        match self {
            Read::Missing => "no such file".into(),
            Read::Other(s) => s.clone(),
        }
    }
}

/// What a file that is not a regular file is.
fn what(t: std::fs::FileType) -> &'static str {
    use std::os::unix::fs::FileTypeExt as _;
    if t.is_dir() {
        "a directory"
    } else if t.is_fifo() {
        "a FIFO"
    } else if t.is_char_device() {
        "a character device"
    } else if t.is_block_device() {
        "a block device"
    } else if t.is_socket() {
        "a socket"
    } else {
        "not a regular file"
    }
}

/// The text of a settings file: a regular file of at most [`MAX_BYTES`],
/// in UTF-8, read without blocking (see [`load`]). `ks-gui` reads its
/// `gui.kdl` through this too.
pub fn read(path: &Path) -> Result<String, Read> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let io = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Read::Missing
        } else {
            Read::Other(e.to_string())
        }
    };
    let refuse =
        |t: std::fs::FileType| Read::Other(format!("it is {}, not a regular file", what(t)));
    // Looked at before it is opened (a device is never opened), and again
    // once open (it may have been replaced in between).
    let t = std::fs::metadata(path).map_err(io)?.file_type();
    if !t.is_file() {
        return Err(refuse(t));
    }
    // O_NONBLOCK: opening a FIFO for reading would otherwise wait for a
    // writer.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(io)?;
    let t = file.metadata().map_err(io)?.file_type();
    if !t.is_file() {
        return Err(refuse(t));
    }
    let mut buf = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(io)?;
    if buf.len() > MAX_BYTES {
        return Err(Read::Other(format!(
            "it is larger than {} KiB",
            MAX_BYTES / 1024
        )));
    }
    String::from_utf8(buf).map_err(|_| Read::Other("it is not UTF-8 text".into()))
}

fn word<T: Copy>(ctx: &mut Ctx<'_>, n: &KdlNode, what: &str, table: &[(&str, T)]) -> Option<T> {
    let e = kiseki_kdl::arg(ctx, n, 0, what)?;
    let w = kiseki_kdl::v_str(ctx, e)?;
    match table.iter().find(|(k, _)| *k == w) {
        Some((_, v)) => Some(*v),
        None => {
            let words: Vec<&str> = table.iter().map(|(k, _)| *k).collect();
            ctx.err_help(
                e.span().offset(),
                format!("`{}`: unknown value \"{w}\"", n.name().value()),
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

/// Parse the text of a settings file.
pub fn parse(path: &Path, src: &str) -> (File, Vec<Diagnostic>) {
    let mut ctx = Ctx::new(path, src);
    let mut f = File::default();
    let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
        return (f, ctx.errors);
    };
    let mut seen: Vec<String> = Vec::new();
    for n in doc.nodes() {
        let key = n.name().value();
        if !KEYS.contains(&key) {
            ctx.err_help(
                n.name().span().offset(),
                format!("unknown key `{key}`"),
                Some(format!(
                    "{}the keys are: {}",
                    kiseki_kdl::did_you_mean(key, KEYS.iter().copied()),
                    KEYS.join(", ")
                )),
            );
            continue;
        }
        if !kiseki_kdl::once(&mut ctx, &mut seen, n) {
            continue;
        }
        if n.ty().is_some() {
            ctx.err(
                n.span().offset(),
                "type annotations are not used in this file format",
            );
            continue;
        }
        let before = ctx.errors.len();
        kiseki_kdl::shape(&mut ctx, n, 1, &[], false);
        if ctx.errors.len() > before {
            continue;
        }
        match key {
            "theme" => {
                f.theme = word(
                    &mut ctx,
                    n,
                    "dark or light",
                    &[("dark", Scheme::Dark), ("light", Scheme::Light)],
                );
            }
            "accent" => {
                let t: Vec<(&str, Accent)> = Accent::ALL.iter().map(|a| (a.word(), *a)).collect();
                f.accent = word(&mut ctx, n, "an accent", &t);
            }
            "colour" => {
                f.colour = word(
                    &mut ctx,
                    n,
                    "a colour depth",
                    &[
                        ("auto", Colour::Auto),
                        ("truecolor", Colour::Is(Depth::True)),
                        ("256", Colour::Is(Depth::C256)),
                        ("16", Colour::Is(Depth::C16)),
                        ("none", Colour::Is(Depth::None)),
                    ],
                );
            }
            "graphics" => {
                f.graphics = word(
                    &mut ctx,
                    n,
                    "auto, on, off, sixel, kitty or iterm2",
                    &Graphics::WORDS,
                );
            }
            "tab" => {
                let t: Vec<(&str, Tab)> = Tab::ALL.iter().map(|t| (t.word(), *t)).collect();
                f.tab = word(&mut ctx, n, "a tab", &t);
            }
            "ascii" | "mouse" => {
                let v = kiseki_kdl::arg(&mut ctx, n, 0, "#true or #false")
                    .and_then(|e| kiseki_kdl::v_bool(&mut ctx, e));
                if key == "ascii" {
                    f.ascii = v;
                } else {
                    f.mouse = v;
                }
            }
            "monitor-window" => {
                if let Some(e) = kiseki_kdl::arg(&mut ctx, n, 0, "seconds")
                    && let Some(v) = kiseki_kdl::v_f64(&mut ctx, e)
                {
                    let spans = crate::monitor::SPANS;
                    match spans.iter().position(|s| (s - v).abs() < 1e-9) {
                        Some(i) => f.monitor_window = Some(i),
                        None => ctx.err_help(
                            e.span().offset(),
                            format!("`monitor-window`: {v} s is not one of the windows"),
                            Some(format!(
                                "one of: {}",
                                spans
                                    .iter()
                                    .map(|s| format!("{s}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )),
                        ),
                    }
                }
            }
            _ => {}
        }
    }
    (f, ctx.errors)
}

/// Where an effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The command line.
    Flag,
    /// `NO_COLOR` (the colour only).
    NoColor,
    /// The settings file.
    File,
    /// Detected from the terminal (`colour auto`).
    Detected,
    /// The default.
    Default,
}

impl From {
    /// For people.
    pub fn word(self) -> &'static str {
        match self {
            From::Flag => "flag",
            From::NoColor => "NO_COLOR",
            From::File => "settings file",
            From::Detected => "detected (COLORTERM, TERM)",
            From::Default => "default",
        }
    }
}

/// The command line's part.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flags {
    /// `--theme`.
    pub theme: Option<Scheme>,
    /// `--accent`.
    pub accent: Option<Accent>,
    /// `--colour`.
    pub colour: Option<Colour>,
    /// `--ascii`.
    pub ascii: bool,
    /// `--no-mouse`.
    pub no_mouse: bool,
    /// `--tab`.
    pub tab: Option<Tab>,
    /// `--graphics`.
    pub graphics: Option<Graphics>,
}

/// The environment the colour depth is detected from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Env {
    /// `NO_COLOR`.
    pub no_color: Option<String>,
    /// `COLORTERM`.
    pub colorterm: Option<String>,
    /// `TERM`.
    pub term: Option<String>,
}

impl Env {
    /// The process's.
    pub fn of_process() -> Env {
        let v = |k: &str| std::env::var(k).ok();
        Env {
            no_color: v("NO_COLOR"),
            colorterm: v("COLORTERM"),
            term: v("TERM"),
        }
    }
}

/// The settings in force, each with where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    /// The look.
    pub theme: Theme,
    /// The mouse.
    pub mouse: bool,
    /// Graphics.
    pub graphics: Graphics,
    /// The first tab.
    pub tab: Tab,
    /// The Monitor tab's first window (index into `monitor::SPANS`).
    pub monitor_window: usize,
    /// (key, value, where from), for `--check-settings`.
    pub table: Vec<(&'static str, String, From)>,
}

/// Flags, then `NO_COLOR` (the colour only), then the file, then the
/// default.
pub fn effective(flags: &Flags, file: &File, env: &Env) -> Effective {
    let mut table = Vec::new();
    fn pick<T: Copy>(flag: Option<T>, file: Option<T>, def: T) -> (T, From) {
        match (flag, file) {
            (Some(v), _) => (v, From::Flag),
            (None, Some(v)) => (v, From::File),
            (None, None) => (def, From::Default),
        }
    }
    let (scheme, f) = pick(flags.theme, file.theme, Scheme::Dark);
    table.push(("theme", scheme.word().to_string(), f));
    let (accent, f) = pick(flags.accent, file.accent, Accent::Blue);
    table.push(("accent", accent.word().to_string(), f));
    let no_color = env.no_color.as_deref().is_some_and(|v| !v.is_empty());
    let (asked, f) = match (flags.colour, no_color, file.colour) {
        (Some(c), _, _) => (c, From::Flag),
        (None, true, _) => (Colour::Is(Depth::None), From::NoColor),
        (None, false, Some(c)) => (c, From::File),
        (None, false, None) => (Colour::Auto, From::Default),
    };
    let (depth, f) = match asked {
        Colour::Is(d) => (d, f),
        Colour::Auto => (
            Depth::detect(
                env.no_color.as_deref(),
                env.colorterm.as_deref(),
                env.term.as_deref(),
            ),
            From::Detected,
        ),
    };
    table.push(("colour", depth.word().to_string(), f));
    let (ascii, f) = pick(flags.ascii.then_some(true), file.ascii, false);
    table.push(("ascii", ascii.to_string(), f));
    let (mouse, f) = pick(flags.no_mouse.then_some(false), file.mouse, true);
    table.push(("mouse", mouse.to_string(), f));
    let (graphics, f) = pick(flags.graphics, file.graphics, Graphics::Auto);
    table.push(("graphics", graphics.word().to_string(), f));
    let (tab, f) = pick(flags.tab, file.tab, Tab::Dashboard);
    table.push(("tab", tab.word().to_string(), f));
    let (win, f) = pick(None, file.monitor_window, crate::monitor::SPAN_FIRST);
    table.push((
        "monitor-window",
        format!(
            "{}",
            crate::monitor::SPANS[win.min(crate::monitor::SPANS.len() - 1)]
        ),
        f,
    ));
    Effective {
        theme: Theme {
            scheme,
            accent,
            ascii,
            ..Theme::dark().at_depth(depth)
        },
        mouse,
        graphics,
        tab,
        monitor_window: win,
        table,
    }
}

/// One line for the banner: how many problems, the first with its line
/// and key, and where to see them all.
pub fn banner(path: &Path, diags: &[Diagnostic]) -> Option<String> {
    let d = diags.first()?;
    let at = d
        .location
        .map_or_else(String::new, |(l, _)| format!(" line {l}:"));
    let more = if diags.len() > 1 {
        format!(" (and {} more)", diags.len() - 1)
    } else {
        String::new()
    };
    Some(format!(
        "{}:{at} {}{more}; the rest of the file is used (the Console log and \
         ks-tui --check-settings list them)",
        path.display(),
        d.message
    ))
}

/// A problem as one line: `FILE:LINE:COL: message (help)`.
pub fn line(d: &Diagnostic) -> String {
    let mut s = d.file.display().to_string();
    if let Some((l, c)) = d.location {
        s.push_str(&format!(":{l}:{c}"));
    }
    s.push_str(": ");
    s.push_str(&d.message);
    if let Some(h) = &d.help {
        s.push_str(&format!(" ({h})"));
    }
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn p(src: &str) -> (File, Vec<Diagnostic>) {
        parse(Path::new("/x/tui.kdl"), src)
    }

    #[test]
    fn a_full_file_parses() {
        let (f, d) = p(r#"
            theme "light"
            accent "teal"
            colour "256"
            ascii #true
            mouse #false
            graphics "off"
            tab "monitor"
            monitor-window 300
        "#);
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(f.theme, Some(Scheme::Light));
        assert_eq!(f.accent, Some(Accent::Teal));
        assert_eq!(f.colour, Some(Colour::Is(Depth::C256)));
        assert_eq!(f.ascii, Some(true));
        assert_eq!(f.mouse, Some(false));
        assert_eq!(f.graphics, Some(Graphics::Off));
        assert_eq!(f.tab, Some(Tab::Monitor));
        assert_eq!(f.monitor_window, Some(4));
    }

    #[test]
    fn bad_entries_are_reported_and_the_rest_is_used() {
        let (f, d) = p(
            "theme \"light\"\nthem \"dark\"\nmouse \"no\"\ncolour \"8\"\n\
                        ascii #true\ntab \"monitr\"\nmonitor-window 45\naccent \"teal\" \"x\"\n\
                        theme \"dark\"\nstop-window 1\n",
        );
        assert_eq!(f.theme, Some(Scheme::Light), "the first theme counts");
        assert_eq!(f.ascii, Some(true));
        assert_eq!(f.mouse, None);
        assert_eq!(f.colour, None);
        assert_eq!(f.tab, None);
        assert_eq!(f.monitor_window, None);
        assert_eq!(f.accent, None);
        let lines: Vec<String> = d.iter().map(line).collect();
        let all = lines.join("\n");
        for want in [
            "/x/tui.kdl:2:1: unknown key `them` (did you mean `theme`?",
            "/x/tui.kdl:3:",
            "#true or #false",
            "/x/tui.kdl:4:",
            "unknown value \"8\"",
            "/x/tui.kdl:6:",
            "did you mean `monitor`?",
            "/x/tui.kdl:7:",
            "45 s is not one of the windows",
            "/x/tui.kdl:8:",
            "/x/tui.kdl:9:",
            "duplicate `theme`",
            "/x/tui.kdl:10:1: unknown key `stop-window`",
        ] {
            assert!(all.contains(want), "{want:?} not in:\n{all}");
        }
        let b = banner(Path::new("/x/tui.kdl"), &d).unwrap();
        assert!(
            b.starts_with("/x/tui.kdl: line 2: unknown key `them`"),
            "{b}"
        );
        assert!(b.contains("more"), "{b}");
    }

    #[test]
    fn garbage_is_one_problem_and_nothing_set() {
        for src in [
            "{{{",
            "theme \"",
            "\u{0}\u{1}",
            "theme {\n x 1\n}",
            "(t)theme \"dark\"",
        ] {
            let (f, d) = p(src);
            assert!(!d.is_empty(), "{src:?}");
            assert_eq!(f, File::default(), "{src:?}");
        }
        let deep = "a {".repeat(100);
        let (_, d) = p(&deep);
        assert!(!d.is_empty());
    }

    #[test]
    fn a_missing_file_is_silent_unless_named() {
        let dir = std::env::temp_dir().join(format!("ks-tui-settings-{}", std::process::id()));
        let path = dir.join("tui.kdl");
        let (f, d) = load(&path, false);
        assert_eq!(f, File::default());
        assert!(d.is_empty());
        let (_, d) = load(&path, true);
        assert_eq!(d.len(), 1);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ks-tui-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mkfifo(p: &Path) {
        let s = std::process::Command::new("mkfifo")
            .arg(p)
            .status()
            .unwrap();
        assert!(s.success(), "mkfifo {}", p.display());
    }

    /// Review finding 2: only a regular file is read, without blocking: a
    /// FIFO (no writer: opening it would wait for good), a directory and a
    /// device are refused at once with what they are, the defaults used.
    #[test]
    fn only_a_regular_file_is_read_and_never_blocks() {
        let dir = scratch("kinds");
        let fifo = dir.join("fifo.kdl");
        mkfifo(&fifo);
        let clock = kiseki_time::Clock::real();
        let t0 = clock.now();
        for (path, says) in [
            (fifo.as_path(), "it is a FIFO, not a regular file"),
            (dir.as_path(), "it is a directory, not a regular file"),
            (
                Path::new("/dev/zero"),
                "it is a character device, not a regular file",
            ),
        ] {
            for named in [false, true] {
                let (f, d) = load(path, named);
                assert_eq!(f, File::default());
                assert_eq!(d.len(), 1, "{}: {d:?}", path.display());
                assert!(d[0].message.ends_with(says), "{:?}", d[0].message);
            }
        }
        assert!(
            clock.elapsed(t0) < std::time::Duration::from_secs(2),
            "a read waited"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review finding 2: a file over 64 KiB is refused whole; one of 64 KiB
    /// is read. At most 20 problems are reported, then their count.
    #[test]
    fn the_read_and_the_problems_are_bounded() {
        let dir = scratch("big");
        let big = dir.join("big.kdl");
        let mut src = "theme \"light\"\n".to_string();
        src.push_str(&"/".repeat(MAX_BYTES - src.len() - 1));
        src.push('\n');
        assert_eq!(src.len(), MAX_BYTES);
        std::fs::write(&big, &src).unwrap();
        let (f, d) = load(&big, false);
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(f.theme, Some(Scheme::Light));
        src.push('\n');
        std::fs::write(&big, &src).unwrap();
        let (f, d) = load(&big, false);
        assert_eq!(f, File::default());
        assert!(
            d.len() == 1 && d[0].message.ends_with("it is larger than 64 KiB"),
            "{d:?}"
        );
        // 3000 lines, 2999 of them a problem: 20 said, then the count.
        let many = dir.join("many.kdl");
        std::fs::write(&many, "theme \"light\"\n".repeat(3000)).unwrap();
        let (_, d) = load(&many, false);
        assert_eq!(d.len(), MAX_PROBLEMS + 1);
        assert_eq!(d[MAX_PROBLEMS].message, "and 2979 more problems");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_path_follows_xdg() {
        assert_eq!(
            default_path(Some(Path::new("/c")), Some(Path::new("/h"))),
            Some(PathBuf::from("/c/kiseki/tui.kdl"))
        );
        // A relative XDG_CONFIG_HOME is ignored (the XDG rule).
        assert_eq!(
            default_path(Some(Path::new("rel")), Some(Path::new("/h"))),
            Some(PathBuf::from("/h/.config/kiseki/tui.kdl"))
        );
        assert_eq!(default_path(None, None), None);
    }

    #[test]
    fn flags_beat_no_color_beats_the_file() {
        let file = File {
            theme: Some(Scheme::Light),
            colour: Some(Colour::Is(Depth::C256)),
            mouse: Some(false),
            ascii: Some(true),
            ..File::default()
        };
        let env = Env {
            no_color: Some("1".into()),
            colorterm: Some("truecolor".into()),
            term: Some("xterm-256color".into()),
        };
        let e = effective(&Flags::default(), &file, &env);
        assert_eq!(e.theme.depth, Depth::None);
        assert!(!e.theme.colour);
        assert_eq!(e.theme.scheme, Scheme::Light);
        assert!(!e.mouse);
        assert!(e.theme.ascii);
        assert!(e.table.contains(&("colour", "none".into(), From::NoColor)));
        let flags = Flags {
            colour: Some(Colour::Is(Depth::C16)),
            theme: Some(Scheme::Dark),
            ..Flags::default()
        };
        let e = effective(&flags, &file, &env);
        assert_eq!(e.theme.depth, Depth::C16);
        assert_eq!(e.theme.scheme, Scheme::Dark);
        let env = Env {
            no_color: None,
            ..env
        };
        let e = effective(&Flags::default(), &File::default(), &env);
        assert_eq!(e.theme.depth, Depth::True);
        assert!(e.mouse, "the mouse is on by default");
        assert_eq!(e.tab, Tab::Dashboard);
        let e = effective(
            &Flags {
                no_mouse: true,
                ..Flags::default()
            },
            &File {
                mouse: Some(true),
                ..File::default()
            },
            &env,
        );
        assert!(!e.mouse);
    }
}
