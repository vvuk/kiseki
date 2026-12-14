// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where a program's lines go: [`Term`], the real streams ([`StdTerm`])
//! (tests implement [`Term`] themselves).

use crate::{Message, bold, notice};
use std::io::{BufRead, IsTerminal, Write};

/// What a program (or a layer that talks to the user) says. Lines may
/// hold styles ([`crate::bold`] and the like); an implementation that
/// cannot show them strips them.
pub trait Term {
    /// One line of output (no newline in it).
    fn line(&mut self, text: &str);

    /// A blank line between two phases.
    fn gap(&mut self) {
        self.line("");
    }

    /// The header of a part of the run, after a blank line:
    /// `name: **what**`.
    fn heading(&mut self, name: &str, what: &str) {
        self.gap();
        self.line(&format!("{name}: {}", bold(what)));
    }

    /// Something the user should read; the run goes on (yellow).
    fn notice(&mut self, text: &str) {
        self.line(&notice(text).to_string());
    }

    /// A message, line by line ([`Message::lines`]).
    fn message(&mut self, m: &Message) {
        for l in m.lines() {
            self.line(&l);
        }
    }

    /// Ask a yes/no question (`Continue? [y/N] `); true only for `y` or
    /// `yes`. False when nobody can answer.
    fn confirm(&mut self, question: &str) -> bool;
}

/// Which standard stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

/// Standard output or error through `anstream`: styles are kept when
/// the stream is a terminal (and `NO_COLOR` / `CLICOLOR` allow), stripped
/// otherwise. A failed write (a closed pipe, a hangup) is ignored.
#[derive(Clone, Copy, Debug)]
pub struct StdTerm(Stream);

impl StdTerm {
    /// Standard output.
    pub fn stdout() -> Self {
        StdTerm(Stream::Out)
    }

    /// Standard error.
    pub fn stderr() -> Self {
        StdTerm(Stream::Err)
    }

    /// Ask without checking that standard input is a terminal (the
    /// caller did): the question, `[y/N]`, one line read.
    pub fn prompt(&mut self, question: &str) -> bool {
        self.write(&format!("{question} [y/N] "), false);
        let mut l = String::new();
        if std::io::stdin().lock().read_line(&mut l).is_err() {
            return false;
        }
        matches!(l.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }

    fn write(&self, text: &str, newline: bool) {
        // Never `println!`/`eprintln!` (nor anstream's): they panic when
        // the write fails with EIO after a hangup.
        match self.0 {
            Stream::Out => {
                let mut o = anstream::stdout();
                let _ = if newline {
                    writeln!(o, "{text}")
                } else {
                    write!(o, "{text}").and_then(|()| o.flush())
                };
            }
            Stream::Err => {
                let mut o = anstream::stderr();
                let _ = if newline {
                    writeln!(o, "{text}")
                } else {
                    write!(o, "{text}").and_then(|()| o.flush())
                };
            }
        }
    }
}

impl Term for StdTerm {
    fn line(&mut self, text: &str) {
        self.write(text, true);
    }

    fn confirm(&mut self, question: &str) -> bool {
        std::io::stdin().is_terminal() && self.prompt(question)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plain;

    struct Lines(Vec<String>);

    impl Term for Lines {
        fn line(&mut self, text: &str) {
            self.0.push(plain(text));
        }
        fn confirm(&mut self, _: &str) -> bool {
            false
        }
    }

    #[test]
    fn provided_methods_say_plain_lines() {
        let mut r = Lines(Vec::new());
        r.heading("dev", "x");
        r.notice("careful");
        r.message(&Message::error("bad").help("fix"));
        assert_eq!(r.0, ["", "dev: x", "careful", "bad", "  help: fix"]);
    }
}
