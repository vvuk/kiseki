// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the flash step prints, in one place (`docs/development.md`, "CLI
//! messages"): short lines, one fact per line, a blank line between
//! phases, bold for the thing a line is about, yellow for a notice.
//!
//! The styles come from the [`Env`], so a test or a pipe sees plain text.

use crate::env::Env;

/// A blank line between two phases.
pub(crate) fn blank(env: &mut dyn Env) {
    env.say("");
}

/// The header of a device: `name: <target>`, after a blank line.
pub(crate) fn header(env: &mut dyn Env, name: &str, target: &str) {
    let s = env.styles();
    let l = format!("{name}: {}", s.bold(target));
    blank(env);
    env.say(&l);
}

/// A notice: the user should read it, the run goes on.
pub(crate) fn note(env: &mut dyn Env, text: &str) {
    let s = env.styles();
    let l = s.warn(text).to_string();
    env.say(&l);
}

/// A list as the last lines of a message, each item indented, under a
/// heading of its own (for a [`crate::Failure`] whose first line is the
/// short reason):
///
/// ```text
/// Katapult nodes on can0:
///   8a456349d7ab
/// ```
///
/// Nothing is added for an empty list.
pub(crate) fn list_lines(heading: &str, items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut s = format!("\n\n{heading}:");
    for i in items {
        s.push_str("\n  ");
        s.push_str(i);
    }
    s
}
