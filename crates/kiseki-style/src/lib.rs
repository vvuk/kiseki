// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Terminal styles for the command-line programs (`docs/development.md`,
//! "CLI messages").
//!
//! Three roles, nothing more: **bold** for the thing the line is about (a
//! path, a device, a hash), yellow for a notice the user should read, red
//! for a failure. Styles are written only when the stream they go to is a
//! terminal and `NO_COLOR` is unset, so tests, pipes and log files see
//! plain text.
//!
//! A program (or a layer that prints) holds one [`Styles`] for the stream
//! it writes to and wraps the parts of a line with it:
//!
//! ```
//! # use kiseki_style::Styles;
//! let s = Styles::plain(); // Styles::for_stdout() in a program
//! assert_eq!(format!("image: {}", s.bold("fw/main.elf")), "image: fw/main.elf");
//! ```

use std::fmt;
use std::io::IsTerminal;
use std::sync::OnceLock;

/// The reset sequence after every styled run.
const RESET: &str = "\x1b[0m";

/// Whether styles are written, for one output stream. Copy: pass it by
/// value, keep one per program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Styles {
    on: bool,
}

impl Styles {
    /// No styles at all: what tests, pipes and files get.
    pub fn plain() -> Styles {
        Styles { on: false }
    }

    /// Styles as `on` says (`true` forces them on, whatever the stream is:
    /// for a sample or a test).
    pub fn with(on: bool) -> Styles {
        Styles { on }
    }

    /// For standard output: on when it is a terminal and `NO_COLOR` is
    /// unset or empty. Decided once per process.
    pub fn for_stdout() -> Styles {
        static ON: OnceLock<bool> = OnceLock::new();
        Styles {
            on: *ON.get_or_init(|| colour_wanted() && std::io::stdout().is_terminal()),
        }
    }

    /// For standard error, by the same rule as [`Styles::for_stdout`].
    pub fn for_stderr() -> Styles {
        static ON: OnceLock<bool> = OnceLock::new();
        Styles {
            on: *ON.get_or_init(|| colour_wanted() && std::io::stderr().is_terminal()),
        }
    }

    /// Whether styles are written.
    pub fn on(self) -> bool {
        self.on
    }

    /// The thing the line is about: a path, a device, a hash.
    pub fn bold<'a>(self, text: &'a str) -> Styled<'a> {
        self.wrap(text, "\x1b[1m")
    }

    /// A notice: something the user should read, but the run goes on.
    pub fn warn<'a>(self, text: &'a str) -> Styled<'a> {
        self.wrap(text, "\x1b[33m")
    }

    /// A failure.
    pub fn error<'a>(self, text: &'a str) -> Styled<'a> {
        self.wrap(text, "\x1b[31m")
    }

    fn wrap<'a>(self, text: &'a str, code: &'static str) -> Styled<'a> {
        Styled {
            text,
            code: if self.on { Some(code) } else { None },
        }
    }
}

/// `NO_COLOR` unset or empty (<https://no-color.org>).
fn colour_wanted() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// A piece of text with a style, written when it is shown.
#[derive(Clone, Copy, Debug)]
pub struct Styled<'a> {
    text: &'a str,
    code: Option<&'static str>,
}

impl fmt::Display for Styled<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(c) => write!(f, "{c}{}{RESET}", self.text),
            None => f.write_str(self.text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_has_no_escapes() {
        let s = Styles::plain();
        assert_eq!(s.bold("x").to_string(), "x");
        assert_eq!(s.warn("x").to_string(), "x");
        assert_eq!(s.error("x").to_string(), "x");
        assert!(!s.on());
    }

    #[test]
    fn styled_text_wraps_and_resets() {
        let s = Styles::with(true);
        assert_eq!(s.bold("x").to_string(), "\x1b[1mx\x1b[0m");
        assert_eq!(s.warn("x").to_string(), "\x1b[33mx\x1b[0m");
        assert_eq!(s.error("x").to_string(), "\x1b[31mx\x1b[0m");
        assert!(s.on());
    }

    #[test]
    fn a_pipe_is_never_styled() {
        // The test harness captures both streams: neither is a terminal.
        assert!(!Styles::for_stdout().on());
        assert!(!Styles::for_stderr().on());
    }
}
