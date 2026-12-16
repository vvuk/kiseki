// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A number field (a heater target, a jog step, a factor): it owns the
//! keyboard while open (Ctrl-\ excepted, which the input thread takes
//! before anything else). Enter reads the text with the one parser
//! ([`crate::numbers`]); a text that does not parse is refused with the
//! parser's message, the field stays open and nothing is sent. Esc
//! withdraws it. A field whose Enter was refused, or that was open across
//! a halt, a stop, a lost session or a reconnect, is stale: its Enter is
//! refused until the text is edited (the value was typed for a state that
//! is gone), and it says so.

use crate::numbers::{NumSpec, parse_num};
use crate::panel::{KeyId, PanelId};
use kiseki_cli::editor::Key;

/// What the number is for (the panel that opened the field acts on it).
#[derive(Debug, Clone, PartialEq)]
pub enum FieldUse {
    /// A heater's target, by name.
    Target(String),
    /// The Toolhead's jog step.
    JogStep,
    /// The speed (`true`) or flow factor.
    Factor(bool),
    /// A fan's duty, by name (object id `fans.<name>`).
    Fan(String),
}

/// The longest text a field takes.
pub const FIELD_MAX: usize = 16;

/// An open number field.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The panel it belongs to.
    pub panel: PanelId,
    /// What it reads.
    pub spec: NumSpec,
    /// What the number is for.
    pub what: FieldUse,
    /// The text typed.
    pub text: String,
    /// Why the last Enter was refused.
    pub error: Option<String>,
    /// The key that opened it (set by the app): its Enter sends only
    /// while that key is still enabled in the panel's table.
    pub origin: Option<KeyId>,
    /// A character was refused for length: Enter is refused until the
    /// text is edited (the text is not what was typed).
    over: bool,
    /// Stale (why, as the field shows it): Enter is refused until an edit.
    pub stale: Option<String>,
}

/// What a key did to the field.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldStep {
    /// Still open.
    Edit,
    /// Withdrawn (Esc): nothing done.
    Cancel,
    /// Enter with a number that parsed (`None`: empty and optional).
    Done(Option<f64>),
}

impl Field {
    /// A field for `what`, read by `spec`, prefilled with `text`.
    pub fn new(panel: PanelId, spec: NumSpec, what: FieldUse, text: &str) -> Field {
        Field {
            panel,
            spec,
            what,
            text: text.chars().take(FIELD_MAX).collect(),
            error: None,
            origin: None,
            over: false,
            stale: None,
        }
    }

    /// The state the value was typed for is gone (`why`, a whole note):
    /// Enter is refused until the text is edited.
    pub fn mark_stale(&mut self, why: String) {
        self.stale = Some(why);
    }

    /// A key.
    pub fn key(&mut self, k: Key) -> FieldStep {
        match k {
            Key::Esc => return FieldStep::Cancel,
            Key::Enter if self.stale.is_some() => self.error = self.stale.clone(),
            Key::Enter if self.over => {
                self.error = Some(format!(
                    "at most {FIELD_MAX} characters: a character typed was left out"
                ));
            }
            Key::Enter => match parse_num(&self.text, &self.spec) {
                Ok(v) => return FieldStep::Done(v),
                Err(e) => self.error = Some(e),
            },
            Key::Backspace => {
                self.text.pop();
                self.error = None;
                self.over = false;
                self.stale = None;
            }
            Key::Ctrl('u') => {
                self.text.clear();
                self.error = None;
                self.over = false;
                self.stale = None;
            }
            Key::Char(c) if !c.is_control() && self.text.chars().count() < FIELD_MAX => {
                self.text.push(c);
                self.error = None;
                self.stale = None;
            }
            // Never cut silently: the 17th character is refused with a
            // word, the text stays as it was.
            Key::Char(c) if !c.is_control() => {
                self.error = Some(format!("at most {FIELD_MAX} characters"));
                self.over = true;
            }
            _ => {}
        }
        FieldStep::Edit
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::numbers::target_spec;

    fn typed(f: &mut Field, s: &str) {
        for c in s.chars() {
            assert_eq!(f.key(Key::Char(c)), FieldStep::Edit);
        }
    }

    #[test]
    fn a_bad_number_is_refused_and_the_field_stays() {
        let mut f = Field::new(
            PanelId::Temps,
            target_spec("hotend", Some(300.0)),
            FieldUse::Target("hotend".into()),
            "",
        );
        typed(&mut f, "21x");
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        assert_eq!(
            f.error.as_deref(),
            Some("hotend target: \"21x\" is not a plain number (0 to 300 °C)")
        );
        assert_eq!(f.key(Key::Backspace), FieldStep::Edit);
        assert_eq!(f.error, None);
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(21.0)));
        typed(&mut f, "0,5");
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        assert!(f.error.as_deref().unwrap().contains("not a comma"));
        assert_eq!(f.key(Key::Ctrl('u')), FieldStep::Edit);
        // Empty is 0 (off) for a target.
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(0.0)));
        assert_eq!(f.key(Key::Esc), FieldStep::Cancel);
        typed(&mut f, &"0".repeat(14));
        typed(&mut f, "21");
        assert_eq!(f.text.len(), FIELD_MAX);
        assert_eq!(f.error, None);
        typed(&mut f, "0");
        assert_eq!(f.text, format!("{}21", "0".repeat(14)));
        assert_eq!(f.error.as_deref(), Some("at most 16 characters"));
        // Enter does not send the cut text.
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        assert!(f.error.as_deref().unwrap().contains("left out"));
        assert_eq!(f.key(Key::Backspace), FieldStep::Edit);
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(2.0)));
    }

    /// A stale field refuses Enter, saying why, until any edit.
    #[test]
    fn a_stale_field_takes_enter_only_after_an_edit() {
        let mut f = Field::new(
            PanelId::Temps,
            target_spec("hotend", Some(300.0)),
            FieldUse::Target("hotend".into()),
            "",
        );
        typed(&mut f, "250");
        f.mark_stale("the machine halted since it was typed; edit it to send".into());
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        assert!(f.error.as_deref().unwrap().contains("halted"));
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        // A refused 17th character is not an edit.
        typed(&mut f, &"0".repeat(13));
        f.mark_stale("x".into());
        typed(&mut f, "0");
        assert!(f.stale.is_some());
        assert_eq!(f.key(Key::Ctrl('u')), FieldStep::Edit);
        assert_eq!(f.stale, None);
        typed(&mut f, "21");
        f.mark_stale("x".into());
        assert_eq!(f.key(Key::Enter), FieldStep::Edit);
        typed(&mut f, "0");
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(210.0)));
        f.mark_stale("x".into());
        assert_eq!(f.key(Key::Backspace), FieldStep::Edit);
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(21.0)));
        f.mark_stale("x".into());
        assert_eq!(f.key(Key::Ctrl('u')), FieldStep::Edit);
        assert_eq!(f.key(Key::Enter), FieldStep::Done(Some(0.0)));
    }
}
