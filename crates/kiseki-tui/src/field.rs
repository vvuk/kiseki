// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A field (a number: a heater target, a jog step, a factor; text: a
//! local path to upload, a search; a macro's parameters as a form): it
//! owns the keyboard while open (Ctrl-\ excepted, which the input thread takes
//! before anything else). Enter reads the text with the one parser
//! ([`crate::numbers`]); a text that does not parse is refused with the
//! parser's message, the field stays open and nothing is sent. Esc
//! withdraws it. A field whose Enter was refused, or that was open across
//! a halt, a stop, a lost session or a reconnect, is stale: its Enter is
//! refused until the text is edited (the value was typed for a state that
//! is gone), and it says so.

use crate::macros::macro_line;
use crate::numbers::{Empty, NumSpec, parse_num};
use crate::panel::{KeyId, PanelId};
use kiseki_api::MacroInfo;
use kiseki_cli::editor::Key;

/// What the field is for (the panel that opened it acts on it).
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
    /// A local file to upload (a path, typed).
    Upload,
    /// The Files panel's search (live: never sends).
    Search,
    /// A macro's parameters (the form); the line it gives.
    Macro(String),
    /// A heater's calibration target, by name (then a question).
    Calibrate(String),
}

/// What kind of text the field takes.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    /// A number, read by the field's [`NumSpec`] (at most [`FIELD_MAX`]
    /// characters).
    Number,
    /// Text of at most `max` characters, sent as typed. `live`: every
    /// edit is given to the panel at once (a search); it never sends.
    Text {
        /// The longest text taken.
        max: usize,
        /// A search: given to the panel at every edit.
        live: bool,
    },
    /// A macro's parameters, one row each ([`PARAM_MAX`] characters);
    /// `text` is the row being edited. Enter writes the call
    /// ([`macro_line`]).
    Form {
        /// The macro.
        m: Box<MacroInfo>,
        /// Each parameter's text (the edited row's is in `text`).
        vals: Vec<String>,
        /// The row being edited.
        cur: usize,
    },
}

/// The longest text a number field takes.
pub const FIELD_MAX: usize = 16;

/// The longest local path the upload field takes.
pub const PATH_MAX: usize = 1024;

/// The longest value of one macro parameter.
pub const PARAM_MAX: usize = 255;

/// An open field.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The panel it belongs to.
    pub panel: PanelId,
    /// What it reads (a number field); its label names every field.
    pub spec: NumSpec,
    /// What the field is for.
    pub what: FieldUse,
    /// The text typed (a form: the row being edited).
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
    /// Number, text or a macro's form.
    pub kind: FieldKind,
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
    /// Enter on a text field or a form: the text (a form: the macro's
    /// call line).
    Text(String),
}

/// A label-only spec (text fields use the label alone).
fn label_spec(label: &str) -> NumSpec {
    NumSpec {
        label: label.into(),
        unit: "",
        min: f64::NEG_INFINITY,
        max: f64::INFINITY,
        min_exclusive: false,
        signed: true,
        empty: Empty::Absent,
    }
}

impl Field {
    /// A number field for `what`, read by `spec`, prefilled with `text`.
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
            kind: FieldKind::Number,
        }
    }

    /// A text field labelled `label`, of at most `max` characters; `live`:
    /// a search (every edit goes to the panel, nothing is sent).
    pub fn text(panel: PanelId, label: &str, what: FieldUse, max: usize, live: bool) -> Field {
        Field {
            kind: FieldKind::Text { max, live },
            ..Field::new(panel, label_spec(label), what, "")
        }
    }

    /// The form of macro `m`'s parameters (empty rows: the defaults).
    pub fn form(panel: PanelId, m: &MacroInfo) -> Field {
        Field {
            kind: FieldKind::Form {
                vals: vec![String::new(); m.params.len()],
                m: Box::new(m.clone()),
                cur: 0,
            },
            ..Field::new(
                panel,
                label_spec(&m.name),
                FieldUse::Macro(m.name.clone()),
                "",
            )
        }
    }

    /// The longest text the field (its edited row) takes.
    pub fn max(&self) -> usize {
        match &self.kind {
            FieldKind::Number => FIELD_MAX,
            FieldKind::Text { max, .. } => *max,
            FieldKind::Form { .. } => PARAM_MAX,
        }
    }

    /// A search: edits go to the panel, Enter keeps it, nothing is sent.
    pub fn live(&self) -> bool {
        matches!(self.kind, FieldKind::Text { live: true, .. })
    }

    /// The state the value was typed for is gone (`why`, a whole note):
    /// Enter is refused until the text is edited. A search is never
    /// stale (it sends nothing).
    pub fn mark_stale(&mut self, why: String) {
        if !self.live() {
            self.stale = Some(why);
        }
    }

    /// A form's rows: (parameter, its text), the edited one's from
    /// `text`.
    pub fn rows(&self) -> Vec<(&kiseki_api::MacroParamInfo, &str)> {
        match &self.kind {
            FieldKind::Form { m, vals, cur } => m
                .params
                .iter()
                .zip(vals)
                .enumerate()
                .map(|(i, (p, v))| {
                    (
                        p,
                        if i == *cur {
                            self.text.as_str()
                        } else {
                            v.as_str()
                        },
                    )
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The form's row being edited (0 otherwise).
    pub fn cur(&self) -> usize {
        match &self.kind {
            FieldKind::Form { cur, .. } => *cur,
            _ => 0,
        }
    }

    /// Move the form to row `to` (the text of the row left is kept).
    fn go(&mut self, to: isize) {
        if let FieldKind::Form { vals, cur, .. } = &mut self.kind {
            let n = vals.len() as isize;
            if n == 0 {
                return;
            }
            let next = (*cur as isize + to).rem_euclid(n) as usize;
            if let Some(v) = vals.get_mut(*cur) {
                *v = std::mem::take(&mut self.text);
            }
            *cur = next;
            self.text = vals.get(next).cloned().unwrap_or_default();
            self.over = false;
        }
    }

    fn edited(&mut self) {
        self.error = None;
        self.over = false;
        self.stale = None;
    }

    /// What Enter gives (or why not).
    fn enter(&mut self) -> Result<FieldStep, String> {
        match &mut self.kind {
            FieldKind::Number => parse_num(&self.text, &self.spec).map(FieldStep::Done),
            FieldKind::Text { .. } => Ok(FieldStep::Text(self.text.clone())),
            FieldKind::Form { m, vals, cur } => {
                if let Some(v) = vals.get_mut(*cur) {
                    v.clone_from(&self.text);
                }
                macro_line(m, vals).map(FieldStep::Text)
            }
        }
    }

    /// A key.
    pub fn key(&mut self, k: Key) -> FieldStep {
        let max = self.max();
        match k {
            Key::Esc => return FieldStep::Cancel,
            Key::Enter if self.stale.is_some() => self.error = self.stale.clone(),
            Key::Enter if self.over => {
                self.error = Some(format!(
                    "at most {max} characters: a character typed was left out"
                ));
            }
            Key::Enter => match self.enter() {
                Ok(s) => return s,
                Err(e) => self.error = Some(e),
            },
            Key::Up => self.go(-1),
            Key::Down | Key::Tab => self.go(1),
            Key::Backspace => {
                self.text.pop();
                self.edited();
            }
            Key::Ctrl('u') => {
                self.text.clear();
                self.edited();
            }
            Key::Char(c) if !c.is_control() && self.text.chars().count() < max => {
                self.text.push(c);
                self.error = None;
                self.stale = None;
            }
            // Never cut silently: a character past the longest is refused
            // with a word, the text stays as it was.
            Key::Char(c) if !c.is_control() => {
                self.error = Some(format!("at most {max} characters"));
                self.over = true;
            }
            _ => {}
        }
        FieldStep::Edit
    }

    /// A pasted line: its characters typed (control characters left
    /// out), as an edit.
    pub fn paste(&mut self, t: &str) {
        for c in t.chars().filter(|c| !c.is_control()) {
            self.key(Key::Char(c));
        }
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
