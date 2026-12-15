// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Terminal output of the command-line programs (`docs/development.md`,
//! "CLI messages").
//!
//! Three styles, nothing more: **bold** for the thing a line is about (a
//! path, a device, a hash), yellow for a notice the user should read, red
//! for a failure. Styles are always written into the strings; the
//! streams ([`StdTerm`], through `anstream`) strip them when the stream
//! is not a terminal or `NO_COLOR` is set, so tests, pipes and log files
//! see plain text. Text that leaves for the API, the daemon's state or a
//! log is made plain with [`plain`] (or is a [`Message`]'s `Display`).
//!
//! [`stdout`] and [`stderr`] are `anstream`'s stripping streams, for the
//! program that writes its own lines.
//!
//! Writes are `let _ = writeln!(..)`, never `println!`: after a hangup
//! the write fails with EIO and the macro would panic.
//!
//! ```
//! use kiseki_term::{bold, Message};
//! let m = Message::error("no such board").help("see `ks-fw --help`");
//! assert_eq!(m.to_string(), "no such board\n  help: see `ks-fw --help`");
//! assert_eq!(format!("image: {}", bold("x")), "image: \x1b[1mx\x1b[0m");
//! ```

mod message;
mod term;

/// `println!` that never panics: writes a line to [`stdout`] and ignores
/// a failed write (a closed pipe, `ks-device ... | head -1`, or a
/// hangup). The command goes on to its normal end, so its cleanup runs.
#[macro_export]
macro_rules! outln {
    ($($t:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!($crate::stdout(), $($t)*);
    }};
}

/// `print!` that never panics (see [`outln!`]).
#[macro_export]
macro_rules! out {
    ($($t:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::write!($crate::stdout(), $($t)*);
    }};
}

/// `eprintln!` that never panics (see [`outln!`]), to [`stderr`].
#[macro_export]
macro_rules! errln {
    ($($t:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!($crate::stderr(), $($t)*);
    }};
}

/// `eprint!` that never panics (see [`outln!`]), to [`stderr`].
#[macro_export]
macro_rules! err {
    ($($t:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::write!($crate::stderr(), $($t)*);
    }};
}

pub use anstream::{stderr, stdout};
pub use anstyle::Style;
pub use message::{Level, Message};
pub use term::{StdTerm, Term};

use anstyle::AnsiColor;
use std::fmt;

/// The thing the line is about: a path, a device, a hash.
pub const BOLD: Style = Style::new().bold();
/// A notice: something the user should read, but the run goes on.
pub const NOTICE: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Yellow)));
/// A failure.
pub const FAILURE: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)));

/// A value written in a style, followed by the reset.
#[derive(Clone, Copy, Debug)]
pub struct Styled<T>(Style, T);

impl<T: fmt::Display> fmt::Display for Styled<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}{}", self.0.render(), self.1, self.0.render_reset())
    }
}

/// `x` in [`BOLD`].
pub fn bold<T: fmt::Display>(x: T) -> Styled<T> {
    Styled(BOLD, x)
}

/// `x` in [`NOTICE`].
pub fn notice<T: fmt::Display>(x: T) -> Styled<T> {
    Styled(NOTICE, x)
}

/// `x` in [`FAILURE`].
pub fn failure<T: fmt::Display>(x: T) -> Styled<T> {
    Styled(FAILURE, x)
}

/// `s` without any style: for what leaves the terminal (the API, the
/// daemon's state, logs).
pub fn plain(s: &str) -> String {
    anstream::adapter::strip_str(s).to_string()
}

/// `Kiseki <Program> <major.minor>`, the first line of a program that
/// prints a startup block (`program`: `Printer`, `Firmware Tool`). The
/// version is this package's, which is the workspace's.
pub fn banner(program: &str) -> String {
    let v = env!("CARGO_PKG_VERSION");
    format!(
        "Kiseki {program} {}",
        v.rsplit_once('.').map_or(v, |(major_minor, _)| major_minor)
    )
}

/// A block of `label: value` lines, the labels bold and right-aligned on
/// the longest one.
pub fn labelled<L: AsRef<str>, V: fmt::Display>(rows: &[(L, V)]) -> Vec<String> {
    let width = rows
        .iter()
        .map(|(l, _)| l.as_ref().len())
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(l, v)| {
            let l = l.as_ref();
            format!("{}{}: {v}", " ".repeat(width - l.len()), bold(l))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_wrap_and_reset() {
        assert_eq!(bold("x").to_string(), "\x1b[1mx\x1b[0m");
        assert_eq!(notice("x").to_string(), "\x1b[33mx\x1b[0m");
        assert_eq!(failure("x").to_string(), "\x1b[31mx\x1b[0m");
    }

    #[test]
    fn plain_strips_every_style() {
        let s = format!("a {} b {} c {}", bold(1), notice("two"), failure('3'));
        assert_eq!(plain(&s), "a 1 b two c 3");
        assert_eq!(plain("no styles"), "no styles");
    }

    #[test]
    fn banner_is_major_minor() {
        let b = banner("Printer");
        assert!(b.starts_with("Kiseki Printer "));
        assert_eq!(b.matches('.').count(), 1, "{b}");
    }

    #[test]
    fn labels_align_right() {
        let rows = [("api", "a"), ("web app", "b")];
        let l = labelled(&rows);
        assert_eq!(plain(&l[0]), "    api: a");
        assert_eq!(plain(&l[1]), "web app: b");
    }
}
