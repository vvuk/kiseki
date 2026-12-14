// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The list of a message, until `Failure` carries a `kiseki_term::Message`.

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
