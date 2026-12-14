// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One message for the user: what happened, how to fix it, what was
//! found. One renderer for every program.

use crate::{bold, failure, notice, plain};
use std::fmt;

/// How serious a message is; the colour of its first line (a failure is
/// red, a warning yellow).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Read this, the run goes on (yellow); the word `warning` in a located line.
    Warning,
    /// The run failed (red).
    Error,
}

impl Level {
    /// The word of a located line (`file:1:2: warning: ...`).
    pub fn word(self) -> &'static str {
        match self {
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
}

/// A message: the first line says what happened, then details, one
/// `  help:` line, and a list of what was found, last.
///
/// ```text
/// no Katapult node answered on can0          (red)
/// the board may be running its firmware
///   help: reset it into Katapult and retry
///
/// Katapult nodes on can0:
///   8a456349d7ab
/// ```
///
/// With a location ([`Message::at`]) the first line is the diagnostic
/// form `**file:1:2**: error: text`. `Display` is the plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// How serious.
    pub level: Level,
    /// Where (`file:line:col`), if the message is about a place.
    pub at: Option<String>,
    /// What happened. May hold several lines; the first is coloured.
    pub text: String,
    /// More lines, as they are.
    pub details: Vec<String>,
    /// How to fix it (usually one line; each is shown as `  help: ...`).
    pub help: Vec<String>,
    /// A heading and its items, the last lines (nothing for no items).
    pub list: Option<(String, Vec<String>)>,
}

impl Message {
    /// A message of `level`.
    pub fn new(level: Level, text: impl Into<String>) -> Self {
        Message {
            level,
            at: None,
            text: text.into(),
            details: Vec::new(),
            help: Vec::new(),
            list: None,
        }
    }
    /// A failure.
    pub fn error(text: impl Into<String>) -> Self {
        Self::new(Level::Error, text)
    }
    /// A warning.
    pub fn warning(text: impl Into<String>) -> Self {
        Self::new(Level::Warning, text)
    }
    /// The place the message is about (`file:line:col`).
    pub fn at(mut self, at: impl Into<String>) -> Self {
        self.at = Some(at.into());
        self
    }
    /// The text with `prefix: ` before it (`device: what happened`).
    pub fn prefixed(mut self, prefix: &str) -> Self {
        self.text = format!("{prefix}: {}", self.text);
        self
    }
    /// One more line after the first.
    pub fn detail(mut self, line: impl Into<String>) -> Self {
        self.details.push(line.into());
        self
    }
    /// One more line after the first, if there is one.
    pub fn detail_opt(self, line: Option<String>) -> Self {
        match line {
            Some(l) => self.detail(l),
            None => self,
        }
    }
    /// How to fix it (one `  help:` line; a second call adds a second).
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help.push(help.into());
        self
    }
    /// Move `other`'s text lines, details and help after this message's,
    /// and its list when this one has none. Level and place stay.
    pub fn absorb(mut self, other: Message) -> Self {
        self.details.extend(other.text.lines().map(String::from));
        self.details.extend(other.details);
        self.help.extend(other.help);
        if self.list.is_none() {
            self.list = other.list;
        }
        self
    }
    /// What was found, under a heading, as the last lines.
    pub fn list(mut self, heading: impl Into<String>, items: Vec<String>) -> Self {
        self.list = Some((heading.into(), items));
        self
    }

    /// The lines, styled (escape sequences in them; a [`crate::Term`]
    /// strips them where they cannot be shown).
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut text = self.text.lines();
        let first = text.next().unwrap_or_default();
        match &self.at {
            Some(at) => {
                let word = match self.level {
                    Level::Error => failure(self.level.word()).to_string(),
                    _ => notice(self.level.word()).to_string(),
                };
                out.push(format!("{}: {word}: {first}", bold(at)));
            }
            None => out.push(match self.level {
                Level::Error => failure(first).to_string(),
                _ => notice(first).to_string(),
            }),
        }
        out.extend(text.map(String::from));
        out.extend(self.details.iter().cloned());
        for h in &self.help {
            out.push(format!("  help: {h}"));
        }
        if let Some((heading, items)) = &self.list
            && !items.is_empty()
        {
            out.push(String::new());
            out.push(format!("{heading}:"));
            out.extend(items.iter().map(|i| format!("  {i}")));
        }
        out
    }
}

impl From<String> for Message {
    /// A failure with just a text.
    fn from(text: String) -> Self {
        Message::error(text)
    }
}

impl From<&str> for Message {
    /// A failure with just a text.
    fn from(text: &str) -> Self {
        Message::error(text)
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&plain(&self.lines().join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn located_error_is_the_diagnostic_form() {
        let m = Message::error("bad value").at("p.kdl:3:4").help("use 1");
        assert_eq!(m.to_string(), "p.kdl:3:4: error: bad value\n  help: use 1");
        let l = m.lines();
        assert_eq!(
            l[0],
            "\x1b[1mp.kdl:3:4\x1b[0m: \x1b[31merror\x1b[0m: bad value"
        );
    }

    #[test]
    fn warning_is_yellow() {
        let m = Message::warning("odd").at("p.kdl");
        assert_eq!(
            m.lines()[0],
            "\x1b[1mp.kdl\x1b[0m: \x1b[33mwarning\x1b[0m: odd"
        );
    }

    #[test]
    fn first_line_coloured_rest_as_is() {
        let m = Message::error("one\ntwo").detail("three").help("h");
        assert_eq!(m.lines()[0], "\x1b[31mone\x1b[0m");
        assert_eq!(m.to_string(), "one\ntwo\nthree\n  help: h");
    }

    #[test]
    fn absorb_moves_everything() {
        let a = Message::error("a").help("ha");
        let b = Message::warning("b1\nb2")
            .detail("bd")
            .help("hb")
            .list("L", vec!["i".into()]);
        let m = a.absorb(b);
        assert_eq!(
            m.to_string(),
            "a\nb1\nb2\nbd\n  help: ha\n  help: hb\n\nL:\n  i"
        );
        let c = Message::error("c").list("Keep", vec!["k".into()]);
        let m = c.absorb(Message::error("d").list("Drop", vec!["x".into()]));
        assert_eq!(m.to_string(), "c\nd\n\nKeep:\n  k");
    }

    #[test]
    fn list_is_last_after_a_blank_line() {
        let m = Message::error("none found")
            .help("h")
            .list("Nodes on can0", vec!["a".into(), "b".into()]);
        assert_eq!(
            m.to_string(),
            "none found\n  help: h\n\nNodes on can0:\n  a\n  b"
        );
        let e = Message::error("x").list("Nodes", vec![]);
        assert_eq!(e.to_string(), "x");
    }
}
