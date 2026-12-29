// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclude object: cancel one labelled
//! object of a running print while the rest of the plate prints.
//!
//! - The slicer's markers `EXCLUDE_OBJECT_DEFINE` / `_START` / `_END`
//!   ([`ObjectCommand`]) fill a job's [`ObjectTable`] and name the current
//!   object. A marker that cannot be read is skipped with a note: label
//!   metadata never stops a print (user decision 2026-12-06).
//! - `EXCLUDE_OBJECT NAME=<name>` (console, file, macro) or
//!   [`crate::job::JobHandle::exclude_object`] adds an object to the
//!   excluded set (never the last one still printing).
//! - While the current object is excluded, the interpreter is *dropping*:
//!   motion lines queue nothing, and the file's own position `V`, its E
//!   and its firmware-retraction state are tracked instead. Throughout a
//!   job the interpreter keeps the file's retraction depth (a retracting E
//!   adds, any forward E takes off, never below 0); the retraction
//!   balance `B` is its change over the stretch. The first line that
//!   moves X or Y once the object is no longer current ends the stretch
//!   with a *rejoin*: the balance replayed as one E move, Z up first, the
//!   travel folded into that line (or a separate travel before an
//!   extruding line), never at print height over the skipped area. At the
//!   end of the file, or before the motors are released, the stretch ends
//!   where the toolhead waits (retract side and Z up only); before `G28`
//!   of every axis, without the travel.

use crate::{Command, Interpreter};
use kiseki_config::Axis;
use kiseki_config::macros::{Arg, ArgValue};
use kiseki_machine::{Machine, MachineError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Objects one job's table holds at most; later ones are printed but
/// cannot be excluded (one note). PROPOSED.
pub const MAX_OBJECTS: usize = 1024;

/// Longest object name a label line may give, in bytes (OrcaSlicer's
/// `<file>_id_N_copy_M` names are about 30). A longer name makes the line
/// malformed: skipped with a note. It bounds the excluded names in every
/// state document and `job` notification.
pub const MAX_NAME_LEN: usize = 128;
/// Points one outline keeps at most; a longer one is dropped (the object
/// stays, without outline; one note). PROPOSED.
pub const MAX_OUTLINE_POINTS: usize = 512;
/// Outline points one job keeps at most, all objects together. PROPOSED.
pub const MAX_JOB_OUTLINE_POINTS: usize = 65_536;
/// Names listed in an "unknown object" refusal at most.
const LIST_NAMES: usize = 20;
/// Distinct notes on object labels one job gives at most; then one note
/// says the rest are not shown (a file with many bad markers neither
/// floods the output nor slows the job).
pub const MAX_LABEL_NOTES: usize = 20;
/// The note after [`MAX_LABEL_NOTES`].
pub const MORE_NOTES: &str = "note: more notes on object labels in this job are not shown";

/// The refusal for a file that labels no objects.
pub const NO_LABELS: &str = "this job's file labels no objects (slicer: enable \"Label objects: Firmware-specific\" with the Klipper flavour, or \"Exclude objects\")";

/// The marker names.
pub const MARKERS: [&str; 3] = [
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
];

/// The request's name.
pub const REQUEST: &str = "EXCLUDE_OBJECT";

/// A marker or the request, parsed.
#[derive(Debug, Clone, PartialEq)]
pub enum ObjectCommand {
    /// `EXCLUDE_OBJECT_DEFINE NAME= [CENTER=x,y] [POLYGON=[[x,y],...]]`.
    Define {
        /// `NAME`, quotes stripped.
        name: String,
        /// `CENTER`, if it read.
        center: Option<[f64; 2]>,
        /// `POLYGON` (closing repeat of the first point removed), if it
        /// read.
        polygon: Option<Vec<[f64; 2]>>,
        /// Notes on what was not read (unknown keys, a bad centre or
        /// outline).
        notes: Vec<String>,
    },
    /// `EXCLUDE_OBJECT_START NAME=`.
    Start {
        /// `NAME`.
        name: String,
        /// Notes (unknown keys).
        notes: Vec<String>,
    },
    /// `EXCLUDE_OBJECT_END [NAME=]`.
    End {
        /// `NAME`, if given.
        name: Option<String>,
        /// Notes (unknown keys).
        notes: Vec<String>,
    },
    /// `EXCLUDE_OBJECT [NAME=]`: exclude, or (no name) list the table.
    Exclude(Option<String>),
    /// A marker that cannot be read: skipped; the note says why.
    Malformed(String),
}

/// `'text'` without its one pair of outer single quotes.
fn unquote(s: &str) -> &str {
    s.strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .unwrap_or(s)
}

/// A value that opens a single quote and does not close it.
fn open_quote(v: &str) -> bool {
    v.starts_with('\'') && (v.len() == 1 || !v.ends_with('\''))
}

/// The arguments as `(KEY, value)`, keys in upper case, and whether a
/// single-quoted name was joined from words. Tolerant where it costs
/// nothing: bare words after `CENTER=` or `POLYGON=` continue that value
/// (whitespace inside a list), and bare words after a `NAME='...` value
/// that has not closed its single quote continue the name with one space
/// (the lexer keeps no whitespace, so a run of spaces becomes one). Other
/// bare words are returned apart.
fn pairs(args: &[Arg]) -> (Vec<(String, String)>, Vec<String>, bool) {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut bare = Vec::new();
    let mut joined = false;
    for a in args {
        let text = a.value.text();
        match &a.key {
            Some(k) => out.push((k.to_ascii_uppercase(), text)),
            None => match out.last_mut() {
                Some((k, v)) if (k == "CENTER" || k == "POLYGON") && !v.is_empty() => {
                    v.push_str(&text)
                }
                Some((k, v))
                    if k == "NAME" && open_quote(v) && !matches!(a.value, ArgValue::Quoted(_)) =>
                {
                    v.push(' ');
                    v.push_str(&text);
                    joined = true;
                }
                _ => bare.push(text),
            },
        }
    }
    (out, bare, joined)
}

/// Two finite numbers separated by a comma.
fn point(s: &str) -> Option<[f64; 2]> {
    let (x, y) = s.split_once(',')?;
    let f = |v: &str| v.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    Some([f(x)?, f(y)?])
}

/// `[[x,y],[x,y],...]` (whitespace anywhere), at least three points after
/// a closing repeat of the first point is removed.
fn polygon(s: &str) -> Result<Vec<[f64; 2]>, String> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let inner = t
        .strip_prefix("[[")
        .and_then(|t| t.strip_suffix("]]"))
        .ok_or("not a list `[[x,y],...]`")?;
    let mut pts = Vec::new();
    for p in inner.split("],[") {
        pts.push(point(p).ok_or_else(|| format!("`[{p}]` is not a point `[x,y]`"))?);
    }
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    if pts.len() < 3 {
        return Err(format!("{} point(s), at least 3 are needed", pts.len()));
    }
    Ok(pts)
}

/// Parse a marker or the request from its arguments (`name` upper case,
/// one of [`MARKERS`] or [`REQUEST`]). A marker never fails: what cannot
/// be read becomes a note. The request fails on a key other than `NAME`,
/// a second `NAME` and a single quote that does not close. A marker with
/// a second `NAME` keeps the first (a note); one whose `NAME` opens a
/// single quote and does not close it is skipped (a note).
pub fn parse(name: &str, args: &[Arg]) -> Result<ObjectCommand, String> {
    let (kv, bare, joined) = pairs(args);
    if name == REQUEST {
        if let Some(w) = bare.first() {
            return Err(format!("{REQUEST}: `{w}` is not KEY=VALUE (NAME=<object>)"));
        }
        let mut n = None;
        for (k, v) in kv {
            if k != "NAME" {
                return Err(format!(
                    "{REQUEST}: unknown parameter `{k}` (NAME=<object>; no parameters lists the objects)"
                ));
            }
            if n.is_some() {
                return Err(format!("{REQUEST}: NAME given twice"));
            }
            if open_quote(&v) {
                return Err(format!("{REQUEST}: NAME {v} has no closing single quote"));
            }
            n = Some(unquote(&v).to_string());
        }
        return match n {
            Some(n) if n.is_empty() => Err(format!("{REQUEST}: NAME is empty")),
            n => Ok(ObjectCommand::Exclude(n)),
        };
    }
    let allowed: &[&str] = match name {
        "EXCLUDE_OBJECT_DEFINE" => &["NAME", "CENTER", "POLYGON"],
        _ => &["NAME"],
    };
    let mut notes = Vec::new();
    for w in &bare {
        notes.push(format!("note: {name}: word `{w}` ignored"));
    }
    let (mut obj, mut center, mut poly) = (None::<String>, None, None);
    for (k, v) in kv {
        match k.as_str() {
            "NAME" if obj.is_some() => notes.push(format!(
                "note: {name}: a second NAME ignored (the first counts)"
            )),
            "NAME" if open_quote(&v) => {
                return Ok(ObjectCommand::Malformed(format!(
                    "note: {name}: NAME {v} has no closing single quote: skipped"
                )));
            }
            "NAME" => obj = Some(unquote(&v).to_string()),
            "CENTER" if allowed.contains(&"CENTER") => center = Some(v),
            "POLYGON" if allowed.contains(&"POLYGON") => poly = Some(v),
            _ => notes.push(format!("note: {name}: parameter `{k}` ignored")),
        }
    }
    let obj = obj.filter(|n| !n.is_empty());
    if let Some(n) = obj.as_ref().filter(|n| n.len() > MAX_NAME_LEN) {
        return Ok(ObjectCommand::Malformed(format!(
            "note: {name}: NAME of {} bytes is longer than {MAX_NAME_LEN}: skipped",
            n.len()
        )));
    }
    if joined && let Some(n) = &obj {
        notes.push(format!(
            "note: {name}: NAME `{n}` read with single spaces between its words"
        ));
    }
    match name {
        "EXCLUDE_OBJECT_END" => Ok(ObjectCommand::End { name: obj, notes }),
        "EXCLUDE_OBJECT_START" => Ok(match obj {
            Some(name) => ObjectCommand::Start { name, notes },
            None => ObjectCommand::Malformed(format!(
                "note: {name} without NAME skipped (no object is current)"
            )),
        }),
        _ => {
            let Some(obj) = obj else {
                return Ok(ObjectCommand::Malformed(format!(
                    "note: {name} without NAME skipped"
                )));
            };
            let center = center.and_then(|c| {
                let p = point(unquote(&c));
                if p.is_none() {
                    notes.push(format!(
                        "note: {name} `{obj}`: CENTER `{c}` not read (x,y): no centre"
                    ));
                }
                p
            });
            let polygon = poly.and_then(|p| match polygon(unquote(&p)) {
                Ok(v) => Some(v),
                Err(e) => {
                    notes.push(format!(
                        "note: {name} `{obj}`: POLYGON not read ({e}): no outline"
                    ));
                    None
                }
            });
            Ok(ObjectCommand::Define {
                name: obj,
                center,
                polygon,
                notes,
            })
        }
    }
}

/// One labelled object.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectInfo {
    /// Name as the file gives it (quotes stripped).
    pub name: String,
    /// Centre, mm (logical frame), if given.
    pub center: Option<[f64; 2]>,
    /// Outline, mm (logical frame; closes implicitly; empty: none).
    pub polygon: Vec<[f64; 2]>,
}

/// The bounds of one labelled object, mm in the file's frame: from its
/// centre and outline only (X/Y; no label, no X/Y bound), and the Z from
/// the extruding moves inside its START/END markers (a label has no Z).
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectBounds {
    /// Name as the file gives it.
    pub name: String,
    /// Minimum per axis (x, y, z), `None`: no bound from the file.
    pub lo: [Option<f64>; 3],
    /// Maximum per axis (x, y, z).
    pub hi: [Option<f64>; 3],
}

impl ObjectBounds {
    /// An empty bound for `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            lo: [None; 3],
            hi: [None; 3],
        }
    }

    /// Include a point; a non-finite axis is not a bound.
    pub fn include(&mut self, p: [f64; 3]) {
        for (i, v) in p.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            self.lo[i] = Some(self.lo[i].map_or(*v, |x| x.min(*v)));
            self.hi[i] = Some(self.hi[i].map_or(*v, |x| x.max(*v)));
        }
    }
}

/// One object as a client sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectView {
    /// The object.
    pub info: ObjectInfo,
    /// In the excluded set.
    pub excluded: bool,
    /// Between its START and END now (as read by the job, ahead of the
    /// motion).
    pub current: bool,
}

/// What a state document needs of a job's objects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectSummary {
    /// Objects in the table.
    pub count: usize,
    /// The current object's name.
    pub current: Option<String>,
    /// Names of the excluded objects, in file order.
    pub excluded: Vec<String>,
}

/// A job's objects: the table, the current object, the excluded set.
#[derive(Debug, Clone, Default)]
pub struct ObjectTable {
    objects: Vec<ObjectInfo>,
    excluded: Vec<bool>,
    /// Dropping it was announced.
    announced: Vec<bool>,
    current: Option<usize>,
    points: usize,
    /// Label notes given in this job (capped at [`MAX_LABEL_NOTES`]).
    notes: usize,
}

impl ObjectTable {
    fn find(&self, name: &str) -> Option<usize> {
        self.objects.iter().position(|o| o.name == name)
    }

    /// The index of `name`, entered if new (`None`: the table is full).
    fn enter(&mut self, name: &str, notes: &mut Vec<String>) -> Option<usize> {
        if let Some(i) = self.find(name) {
            return Some(i);
        }
        if self.objects.len() >= MAX_OBJECTS {
            notes.push(format!(
                "note: more than {MAX_OBJECTS} objects: later ones print but cannot be excluded"
            ));
            return None;
        }
        self.objects.push(ObjectInfo {
            name: name.to_string(),
            center: None,
            polygon: Vec::new(),
        });
        self.excluded.push(false);
        self.announced.push(false);
        Some(self.objects.len() - 1)
    }

    fn define(
        &mut self,
        name: &str,
        center: Option<[f64; 2]>,
        polygon: Option<Vec<[f64; 2]>>,
        notes: &mut Vec<String>,
    ) {
        let Some(i) = self.enter(name, notes) else {
            return;
        };
        if center.is_some() {
            self.objects[i].center = center;
        }
        if let Some(p) = polygon {
            let old = self.objects[i].polygon.len();
            if p.len() > MAX_OUTLINE_POINTS {
                notes.push(format!(
                    "note: outline of `{name}` has {} points (more than {MAX_OUTLINE_POINTS}): no outline",
                    p.len()
                ));
            } else if self.points - old + p.len() > MAX_JOB_OUTLINE_POINTS {
                notes.push(format!(
                    "note: more than {MAX_JOB_OUTLINE_POINTS} outline points in this job: later outlines are dropped"
                ));
            } else {
                self.points = self.points - old + p.len();
                self.objects[i].polygon = p;
            }
        }
    }

    fn start(&mut self, name: &str, notes: &mut Vec<String>) {
        self.current = self.enter(name, notes);
    }

    fn end(&mut self, name: Option<&str>, notes: &mut Vec<String>) {
        if let (Some(n), Some(c)) = (name, self.current)
            && self.objects[c].name != n
        {
            notes.push(format!(
                "note: EXCLUDE_OBJECT_END NAME={n} while `{}` is current: `{}` ends",
                self.objects[c].name, self.objects[c].name
            ));
        }
        self.current = None;
    }

    /// Whether the current object is excluded; on the first time for that
    /// object, the note that says so.
    fn dropping(&mut self) -> (bool, Option<String>) {
        let Some(c) = self.current.filter(|c| self.excluded[*c]) else {
            return (false, None);
        };
        let note = (!self.announced[c]).then(|| {
            self.announced[c] = true;
            format!(
                "exclude-object: skipping `{}` from here",
                self.objects[c].name
            )
        });
        (true, note)
    }

    /// Exclude `name`: `Ok(true)` newly excluded, `Ok(false)` already;
    /// refused when the file labels no objects, the name is unknown, or it
    /// is the last object not excluded among those the file has named so
    /// far (by `EXCLUDE_OBJECT_DEFINE` or `_START`). The job cannot see
    /// ahead in the file, so an object counts as still printing whether or
    /// not it has more to print.
    pub fn exclude(&mut self, name: &str) -> Result<bool, String> {
        if self.objects.is_empty() {
            return Err(NO_LABELS.into());
        }
        let Some(i) = self.find(name) else {
            let known: Vec<&str> = self
                .objects
                .iter()
                .take(LIST_NAMES)
                .map(|o| o.name.as_str())
                .collect();
            let more = self.objects.len().saturating_sub(LIST_NAMES);
            let tail = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            return Err(format!(
                "no object `{name}` in this job (objects: {}{tail})",
                known.join(", ")
            ));
        };
        if self.excluded[i] {
            return Ok(false);
        }
        if self.excluded.iter().filter(|e| !**e).count() <= 1 {
            return Err(format!(
                "`{name}` is the last object still printing (the last one not excluded of those the file has named so far): cancel the job instead"
            ));
        }
        self.excluded[i] = true;
        Ok(true)
    }

    /// Every object, in file order.
    pub fn views(&self) -> Vec<ObjectView> {
        self.objects
            .iter()
            .enumerate()
            .map(|(i, o)| ObjectView {
                info: o.clone(),
                excluded: self.excluded[i],
                current: self.current == Some(i),
            })
            .collect()
    }

    /// Names of the excluded objects, in file order.
    pub fn excluded_names(&self) -> Vec<String> {
        self.objects
            .iter()
            .zip(&self.excluded)
            .filter(|(_, e)| **e)
            .map(|(o, _)| o.name.clone())
            .collect()
    }

    /// Count, current name and excluded names: no outlines copied.
    pub fn summary(&self) -> ObjectSummary {
        ObjectSummary {
            count: self.objects.len(),
            current: self.current.map(|c| self.objects[c].name.clone()),
            excluded: self.excluded_names(),
        }
    }

    /// The `EXCLUDE_OBJECT` listing: one line per object.
    fn listing(&self) -> String {
        if self.objects.is_empty() {
            return NO_LABELS.into();
        }
        self.views()
            .iter()
            .map(|v| {
                let mut s = v.info.name.clone();
                if v.excluded {
                    s.push_str(" [excluded]");
                }
                if v.current {
                    s.push_str(" [current]");
                }
                s
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A job's object table, shared by its interpreter (markers, dropping)
/// and its [`crate::job::JobHandle`] (read, exclude). Cheap to clone;
/// clones share the table.
#[derive(Debug, Clone, Default)]
pub struct ObjectCell(Arc<Mutex<ObjectTable>>);

impl ObjectCell {
    /// The table, locked (a poisoned lock still holds a consistent
    /// table: every change is one assignment group under the lock).
    pub fn lock(&self) -> MutexGuard<'_, ObjectTable> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every object, in file order.
    pub fn views(&self) -> Vec<ObjectView> {
        self.lock().views()
    }

    /// [`ObjectTable::summary`], under one short lock.
    pub fn summary(&self) -> ObjectSummary {
        self.lock().summary()
    }

    /// [`ObjectTable::exclude`].
    pub fn exclude(&self, name: &str) -> Result<bool, String> {
        self.lock().exclude(name)
    }

    /// [`ObjectTable::excluded_names`].
    pub fn excluded_names(&self) -> Vec<String> {
        self.lock().excluded_names()
    }
}

/// The dropped stretch: what the file believes while the toolhead waits
/// at the real position `R` (the queued pose).
#[derive(Debug, Clone)]
pub struct Stretch {
    /// The file's logical X/Y/Z.
    v: [f64; 3],
    /// [`Interpreter::retraction_depth`] when the stretch opened: the
    /// rejoin replays the change since (the retraction balance).
    depth0: f64,
    /// Retraction depth change (positive: pushed forward) made outside the
    /// excluded objects' markers: the lines absorbed between an object's
    /// end and the next X/Y move or excluded object. Only used with
    /// `retraction-correction #false`, which replays this and drops the
    /// rest.
    kept: f64,
    /// The retraction depth when the current excluded object ended (the
    /// stretch stays open for the absorbed lines); `None` while dropping.
    out_since: Option<f64>,
    /// The file's G10/G11 state.
    file_retracted: bool,
    /// F (mm/min) of the last move without E.
    f_travel: Option<f64>,
    /// F (mm/min) of the last E-only move.
    f_eonly: Option<f64>,
}

impl Stretch {
    /// The file's logical X/Y/Z.
    pub fn file_position(&self) -> [f64; 3] {
        self.v
    }

    /// The retraction depth when the stretch opened, mm of filament.
    pub fn start_depth(&self) -> f64 {
        self.depth0
    }
}

/// How a stretch is left.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    /// At a line or command that needs the file's position: Z up, the
    /// travel (folded or separate), Z down, the whole balance.
    Travel,
    /// Before a command that moves the toolhead to a defined place itself
    /// (`G28` of every axis): Z up and the whole balance, no travel.
    Park,
    /// Where the print ends (the end of the file, the motors released):
    /// the retract side of the balance and Z up only.
    End,
}

/// What the gate decided for a command.
pub(crate) enum Gate {
    /// Run the command as usual.
    Run,
    /// Handled here; the reply.
    Done(Option<String>),
}

const EPS: f64 = 1e-9;

/// A G0/G1's X/Y/Z, E and F words.
type MoveWords = ([Option<f64>; 3], Option<f64>, Option<f64>);

impl Interpreter {
    /// A marker or the request.
    pub(crate) fn object_command(
        &mut self,
        oc: ObjectCommand,
    ) -> Result<Option<String>, MachineError> {
        let Some(cell) = self.objects.clone() else {
            return match oc {
                ObjectCommand::Exclude(_) => Err(MachineError::Refused(format!(
                    "{REQUEST}: no job (objects exist only while a print job runs)"
                ))),
                _ => Ok(self
                    .note_once("note: object labels are only used by a print job: skipped".into())),
            };
        };
        let mut notes = Vec::new();
        match oc {
            ObjectCommand::Define {
                name,
                center,
                polygon,
                notes: n,
            } => {
                notes = n;
                cell.lock().define(&name, center, polygon, &mut notes);
            }
            ObjectCommand::Start { name, notes: n } => {
                notes = n;
                cell.lock().start(&name, &mut notes);
            }
            ObjectCommand::End { name, notes: n } => {
                notes = n;
                cell.lock().end(name.as_deref(), &mut notes);
            }
            ObjectCommand::Malformed(n) => notes.push(n),
            ObjectCommand::Exclude(None) => return Ok(Some(cell.lock().listing())),
            ObjectCommand::Exclude(Some(n)) => {
                let new = cell
                    .exclude(&n)
                    .map_err(|e| MachineError::Refused(format!("{REQUEST}: {e}")))?;
                return Ok(Some(if new {
                    format!("exclude-object: `{n}` excluded")
                } else {
                    format!("exclude-object: `{n}` was already excluded")
                }));
            }
        }
        let out: Vec<String> = notes
            .into_iter()
            .filter_map(|n| self.label_note(&cell, n))
            .collect();
        Ok((!out.is_empty()).then(|| out.join("\n")))
    }

    /// A label note: once each, at most [`MAX_LABEL_NOTES`] in a job, then
    /// [`MORE_NOTES`] once and nothing after (no lookup either).
    fn label_note(&mut self, cell: &ObjectCell, note: String) -> Option<String> {
        let given = cell.lock().notes;
        if given > MAX_LABEL_NOTES || self.noted.contains(&note) {
            return None;
        }
        cell.lock().notes += 1;
        if given == MAX_LABEL_NOTES {
            return Some(MORE_NOTES.into());
        }
        self.noted.push(note.clone());
        Some(note)
    }

    /// `note` the first time, `None` after.
    fn note_once(&mut self, note: String) -> Option<String> {
        if self.noted.contains(&note) {
            return None;
        }
        self.noted.push(note.clone());
        Some(note)
    }

    /// Before a command runs: drop it while the current object is
    /// excluded, track it while a stretch is open, or rejoin first. In a
    /// job, every G0-G3 with E also updates
    /// [`Interpreter::retraction_depth`] (after the gate, so a rejoin
    /// replays the change up to the line before).
    pub(crate) fn object_gate(&mut self, m: &Machine, c: &Command) -> Result<Gate, MachineError> {
        let Some(cell) = self.objects.clone() else {
            return Ok(Gate::Run);
        };
        let d = match c {
            Command::Move { e, .. } | Command::Arc { e, .. } => self.e_delta(*e),
            _ => None,
        };
        let g = self.gate(m, c, &cell);
        if let Some(d) = d {
            // A retraction (E-only or a wipe) pulls back; any forward E
            // fills the retraction first, the rest is plastic.
            self.retraction_depth = (self.retraction_depth - d).max(0.0);
        }
        g
    }

    /// The end of a job's file with a stretch open (after an excluded
    /// object, or inside one): left where the toolhead waits, as at the
    /// end of a print: the retract side of the balance, the file's G10,
    /// Z up to the file's Z; no X/Y travel, no push.
    pub fn end_stretch(&mut self, m: &Machine) -> Result<(), MachineError> {
        if let Some(cell) = self.objects.clone() {
            let dropping = cell.lock().dropping().0;
            self.track_outside(dropping);
        }
        self.rejoin(m, None, Leave::End).map(|_| ())
    }

    fn gate(&mut self, m: &Machine, c: &Command, cell: &ObjectCell) -> Result<Gate, MachineError> {
        let motion = matches!(
            c,
            Command::Move { .. }
                | Command::Arc { .. }
                | Command::Dwell(_)
                | Command::Retract
                | Command::Unretract
                | Command::SetPosition { .. }
                | Command::ReportPosition
                | Command::Home(_)
                | Command::HomeZ(_)
                | Command::ForceMove(..)
                | Command::ForceMoveStepper { .. }
                | Command::StepperBuzz(_)
                | Command::ZTiltAdjust(_)
                | Command::QuadGantryLevel(_)
                | Command::BedMeshCalibrate { .. }
                | Command::Probe(_)
                | Command::BedMeshClear
                | Command::Disable
                | Command::Enable
        );
        if !motion {
            return Ok(Gate::Run);
        }
        let (dropping, note) = cell.lock().dropping();
        self.track_outside(dropping);
        if !dropping && self.stretch.is_none() {
            return Ok(Gate::Run);
        }
        match c {
            Command::Move { xyz, e, feed } => {
                if dropping {
                    self.begin_stretch(m)?;
                    self.track(*xyz, *e, *feed, false);
                    return Ok(Gate::Done(note));
                }
                if self.absorbs(*xyz, *e) {
                    self.track(*xyz, *e, *feed, false);
                    return Ok(Gate::Done(None));
                }
                self.rejoin(m, Some((*xyz, *e, *feed)), Leave::Travel)
            }
            Command::Arc { xyz, e, feed, .. } => {
                if dropping {
                    self.begin_stretch(m)?;
                    self.track(*xyz, *e, *feed, true);
                    return Ok(Gate::Done(note));
                }
                self.rejoin(m, None, Leave::Travel)
            }
            Command::Dwell(_) if dropping => Ok(Gate::Done(note)),
            Command::Retract | Command::Unretract => {
                let retract = matches!(c, Command::Retract);
                Self::retraction(m, if retract { "G10" } else { "G11" })?;
                self.begin_stretch(m)?;
                if let Some(s) = self.stretch.as_mut() {
                    s.file_retracted = retract;
                }
                Ok(Gate::Done(note))
            }
            Command::SetPosition { xyz, e } => {
                let Some(s) = self.stretch.as_mut() else {
                    // Dropping with nothing dropped yet: the file and the
                    // toolhead agree, G92 runs as usual.
                    return Ok(Gate::Run);
                };
                for (i, w) in xyz.iter().enumerate() {
                    if let Some(v) = *w {
                        self.offset[i] += s.v[i] - v;
                        s.v[i] = v;
                    }
                }
                if let Some(v) = e {
                    self.e = *v;
                }
                Ok(Gate::Done(note))
            }
            Command::ReportPosition => match &self.stretch {
                Some(s) => {
                    let mut out = format!("X:{:.4} Y:{:.4} Z:{:.4}", s.v[0], s.v[1], s.v[2]);
                    if m.active_toolhead().is_some_and(|t| t.extruder.is_some()) {
                        out.push_str(&format!(" E:{:.4}", self.e));
                    }
                    Ok(Gate::Done(Some(out)))
                }
                None => Ok(Gate::Run),
            },
            // Releasing the motors ends the print: no travel to the
            // skipped object, nothing lowered (review finding 3).
            Command::Disable => self.rejoin(m, None, Leave::End),
            // Homing every axis moves the toolhead to a defined place
            // itself: no travel to the skipped object first.
            Command::Home(axes)
                if axes.is_empty()
                    || [Axis::X, Axis::Y, Axis::Z].iter().all(|a| axes.contains(a)) =>
            {
                self.rejoin(m, None, Leave::Park)
            }
            // Refused in a job: nothing moves first.
            Command::StepperBuzz(_) if self.in_job => Ok(Gate::Run),
            // Partial homing, probing and the like: the machine is made
            // consistent first (the file's X/Y/Z), then the command runs.
            Command::Home(_)
            | Command::HomeZ(_)
            | Command::ForceMove(..)
            | Command::ForceMoveStepper { .. }
            | Command::StepperBuzz(_)
            | Command::ZTiltAdjust(_)
            | Command::QuadGantryLevel(_)
            | Command::BedMeshCalibrate { .. }
            | Command::Probe(_)
            | Command::BedMeshClear
            | Command::Enable => self.rejoin(m, None, Leave::Travel),
            _ => Ok(Gate::Run),
        }
    }

    /// With a stretch open, note where the excluded object's markers end
    /// and begin again, for the part of the retraction balance made
    /// outside them (`kept`). Called before each motion command (the
    /// retraction depth only changes there) and before a stretch is left.
    fn track_outside(&mut self, dropping: bool) {
        let depth = self.retraction_depth;
        let Some(s) = self.stretch.as_mut() else {
            return;
        };
        match (dropping, s.out_since) {
            (true, Some(d)) => {
                s.kept += d - depth;
                s.out_since = None;
            }
            (false, None) => s.out_since = Some(depth),
            _ => {}
        }
    }

    /// Open a stretch at the real position if none is open.
    fn begin_stretch(&mut self, m: &Machine) -> Result<(), MachineError> {
        if self.stretch.is_none() {
            let q = m.queued_pose()?;
            self.stretch = Some(Stretch {
                v: std::array::from_fn(|i| self.logical(&q, i)),
                depth0: self.retraction_depth,
                kept: 0.0,
                out_since: None,
                file_retracted: self.retracted,
                f_travel: None,
                f_eonly: None,
            });
        }
        Ok(())
    }

    fn e_delta(&self, e: Option<f64>) -> Option<f64> {
        let relative = self.relative_e || !self.absolute;
        e.map(|v| if relative { v } else { v - self.e })
    }

    /// A line read after the object ended, while a stretch is open, that
    /// moves neither X nor Y and deposits nothing (a Z move, an E-only
    /// retract or prime, an F word): it joins the stretch, so the rejoin
    /// happens at the next line that moves X or Y, never at the skipped
    /// object's last X/Y.
    fn absorbs(&self, xyz: [Option<f64>; 3], e: Option<f64>) -> bool {
        let Some(s) = &self.stretch else {
            return false;
        };
        if xyz[0].is_some() || xyz[1].is_some() {
            return false;
        }
        let z_moves = xyz[2].is_some_and(|v| {
            let t = if self.absolute { v } else { s.v[2] + v };
            (t - s.v[2]).abs() > EPS
        });
        !(z_moves && self.e_delta(e).is_some_and(|d| d > 0.0))
    }

    /// Track one skipped line (a G0/G1, or an arc: `arc` counts as X/Y
    /// motion even when it ends where it began).
    fn track(&mut self, xyz: [Option<f64>; 3], e: Option<f64>, feed: Option<f64>, arc: bool) {
        if let Some(f) = feed {
            self.feed = f;
        }
        let delta = self.e_delta(e);
        let absolute = self.absolute;
        let Some(s) = self.stretch.as_mut() else {
            return;
        };
        let mut moved = arc;
        for (i, w) in xyz.iter().enumerate() {
            if let Some(v) = *w {
                let t = if absolute { v } else { s.v[i] + v };
                moved |= (t - s.v[i]).abs() > EPS;
                s.v[i] = t;
            }
        }
        match delta {
            Some(d) => {
                self.e += d;
                if !moved {
                    s.f_eonly = Some(self.feed);
                }
            }
            None if moved => s.f_travel = Some(self.feed),
            None => {}
        }
    }

    /// Leave the stretch (proposal section 5.3). `line`: the line that
    /// ends it (a G0/G1 that moves X or Y), or `None` (an arc, a command
    /// that needs the machine consistent first, the end of the print). A
    /// travel line (no E, or a retracting E) is folded: planned from the
    /// real position straight to its target. Otherwise ([`Leave::Travel`])
    /// a separate travel to the file's position comes first and the line
    /// then runs as usual ([`Gate::Run`]). The balance replayed is the
    /// change of [`Interpreter::retraction_depth`] over the stretch (its
    /// lines up to the one before `line`).
    fn rejoin(
        &mut self,
        m: &Machine,
        line: Option<MoveWords>,
        leave: Leave,
    ) -> Result<Gate, MachineError> {
        let Some(s) = self.stretch.take() else {
            return Ok(Gate::Run);
        };
        let q = m.queued_pose()?;
        let r: [f64; 3] = std::array::from_fn(|i| self.logical(&q, i));
        let f_travel = s.f_travel.unwrap_or(self.feed);
        let f_e = s.f_eonly.unwrap_or(self.feed);
        // Positive: the file pushed the filament forward over the stretch.
        // With `exclude-object { retraction-correction #false }` only the
        // change made inside the excluded objects' markers is dropped: the
        // part outside them (absorbed lines after an object's end) is still
        // replayed. The firmware-retraction state below is modal state and
        // is reconciled either way.
        let b = if m.config().exclude_object.retraction_correction {
            s.depth0 - self.retraction_depth
        } else {
            s.kept + s.out_since.map_or(0.0, |d| d - self.retraction_depth)
        };
        // 1. Retract side.
        if b < -EPS {
            self.raw_e(m, b, f_e)?;
        }
        if s.file_retracted && !self.retracted {
            self.retract(m)?;
        }
        if leave != Leave::Travel {
            // Z up to the file's Z, where the toolhead waits.
            let z = r[2].max(s.v[2]);
            if z > r[2] + EPS {
                self.rejoin_move(m, [None, None, Some(z)], f_travel)?;
            }
            if leave == Leave::End {
                return Ok(Gate::Run);
            }
        }
        let relative_e = self.relative_e || !self.absolute;
        let fold = line.filter(|(_, e, _)| self.e_delta(*e).is_none_or(|d| d <= 0.0));
        let gate = if leave == Leave::Park {
            Gate::Run
        } else if let Some((xyz, e, feed)) = fold {
            if let Some(f) = feed {
                self.feed = f;
            }
            let t: [f64; 3] = std::array::from_fn(|i| match xyz[i] {
                Some(v) if self.absolute => v,
                Some(v) => s.v[i] + v,
                None => s.v[i],
            });
            // 2. Z up; 3. the line from R to its target; 4. Z down.
            let z = r[2].max(t[2]);
            if z > r[2] + EPS {
                self.rejoin_move(m, [None, None, Some(z)], f_travel)?;
            }
            let u = self.gcode_offset.get();
            self.linear(m, [Some(t[0]), Some(t[1]), Some(z)], e, true, relative_e, u)?;
            if t[2] < z - EPS {
                self.rejoin_move(m, [None, None, Some(t[2])], f_travel)?;
            }
            Gate::Done(None)
        } else {
            let z = r[2].max(s.v[2]);
            if z > r[2] + EPS {
                self.rejoin_move(m, [None, None, Some(z)], f_travel)?;
            }
            if (s.v[0] - r[0]).abs() > EPS || (s.v[1] - r[1]).abs() > EPS {
                self.rejoin_move(m, [Some(s.v[0]), Some(s.v[1]), None], f_travel)?;
            }
            if s.v[2] < z - EPS {
                self.rejoin_move(m, [None, None, Some(s.v[2])], f_travel)?;
            }
            Gate::Run
        };
        // 5. Unretract side.
        if b > EPS {
            self.raw_e(m, b, f_e)?;
        }
        if self.retracted && !s.file_retracted {
            self.unretract(m)?;
        }
        Ok(gate)
    }

    /// A rejoin travel: absolute logical targets at `feed` (mm/min).
    fn rejoin_move(
        &mut self,
        m: &Machine,
        xyz: [Option<f64>; 3],
        feed: f64,
    ) -> Result<(), MachineError> {
        let old = self.feed;
        self.feed = feed;
        let u = self.gcode_offset.get();
        let r = self.linear(m, xyz, None, true, true, u);
        self.feed = old;
        r
    }

    /// An E-only move of `d` mm of filament at `feed` (mm/min) that leaves
    /// the G-code E alone (it already counts the skipped lines).
    fn raw_e(&mut self, m: &Machine, d: f64, feed: f64) -> Result<(), MachineError> {
        let q = m.queued_pose()?;
        m.queue_move([None; 3], Some(q[3] + d), feed / 60.0)?;
        self.moves += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(l: &str) -> ObjectCommand {
        match crate::parse_line(l).unwrap() {
            Some(Command::Object(o)) => o,
            o => panic!("{l}: {o:?}"),
        }
    }

    #[test]
    fn orca_markers_parse() {
        assert_eq!(
            p(
                "EXCLUDE_OBJECT_DEFINE NAME=left_cube.stl_id_0_copy_0 CENTER=81.4995,81.4995 POLYGON=[[76.4995,76.4995],[86.4995,76.4995],[86.4995,86.4995],[76.4995,86.4995],[76.4995,76.4995]]"
            ),
            ObjectCommand::Define {
                name: "left_cube.stl_id_0_copy_0".into(),
                center: Some([81.4995, 81.4995]),
                polygon: Some(vec![
                    [76.4995, 76.4995],
                    [86.4995, 76.4995],
                    [86.4995, 86.4995],
                    [76.4995, 86.4995]
                ]),
                notes: vec![],
            }
        );
        assert_eq!(
            p("EXCLUDE_OBJECT_START NAME=right.stl_id_2_copy_0"),
            ObjectCommand::Start {
                name: "right.stl_id_2_copy_0".into(),
                notes: vec![]
            }
        );
        assert_eq!(
            p("exclude_object_end name=a"),
            ObjectCommand::End {
                name: Some("a".into()),
                notes: vec![]
            }
        );
        assert_eq!(
            p("EXCLUDE_OBJECT_END"),
            ObjectCommand::End {
                name: None,
                notes: vec![]
            }
        );
    }

    #[test]
    fn tolerant_forms() {
        // Single and double quotes, whitespace inside the lists, a single-
        // quoted name with a space.
        let want = ObjectCommand::Define {
            name: "my part".into(),
            center: Some([1.0, 2.0]),
            polygon: Some(vec![[0.0, 0.0], [2.0, 0.0], [2.0, 4.0]]),
            notes: vec![],
        };
        let ObjectCommand::Define {
            name,
            center,
            polygon,
            notes,
        } = p("EXCLUDE_OBJECT_DEFINE NAME='my part' CENTER=1,2 POLYGON=[[0,0], [2,0], [2,4]]")
        else {
            panic!()
        };
        // Joined from words: a note says how it was read.
        assert_eq!(
            ObjectCommand::Define {
                name,
                center,
                polygon,
                notes: vec![]
            },
            want
        );
        assert!(
            notes.len() == 1 && notes[0].contains("single spaces"),
            "{notes:?}"
        );
        assert_eq!(
            p(
                "EXCLUDE_OBJECT_DEFINE NAME=\"my part\" CENTER=1, 2 POLYGON=[[0, 0],[2,0],[2,4],[0,0]]"
            ),
            want
        );
        assert_eq!(
            p("EXCLUDE_OBJECT_START NAME='a'"),
            ObjectCommand::Start {
                name: "a".into(),
                notes: vec![]
            }
        );
    }

    #[test]
    fn malformed_markers_are_notes() {
        for l in [
            "EXCLUDE_OBJECT_DEFINE",
            "EXCLUDE_OBJECT_DEFINE CENTER=1,2",
            "EXCLUDE_OBJECT_START",
            "EXCLUDE_OBJECT_START NAME=",
            "EXCLUDE_OBJECT_START NAME=\"unterminated",
            "EXCLUDE_OBJECT_DEFINE NAME= POLYGON=[[1,2]]",
        ] {
            assert!(matches!(p(l), ObjectCommand::Malformed(_)), "{l}");
        }
        let ObjectCommand::Define {
            center,
            polygon,
            notes,
            ..
        } = p("EXCLUDE_OBJECT_DEFINE NAME=a CENTER=x,1 POLYGON=[[1,2]] FOO=1 stray")
        else {
            panic!()
        };
        assert_eq!((center, polygon), (None, None));
        assert_eq!(notes.len(), 4, "{notes:?}");
        for bad in [
            "[1,2],[3,4],[5,6]",
            "[[1,2],[3,4]]",
            "[[1,2],[3],[5,6]]",
            "[[a,b]]",
            "[[1,inf],[2,2],[3,3]]",
        ] {
            assert!(super::polygon(bad).is_err(), "{bad}");
        }
        // The request is strict.
        assert!(crate::parse_line("EXCLUDE_OBJECT FOO=1").is_err());
        assert!(crate::parse_line("EXCLUDE_OBJECT a").is_err());
        assert_eq!(p("EXCLUDE_OBJECT"), ObjectCommand::Exclude(None));
        assert_eq!(
            p("EXCLUDE_OBJECT NAME='b c'"),
            ObjectCommand::Exclude(Some("b c".into()))
        );
    }

    /// Review findings 4 and 5: a second NAME, an unclosed single quote,
    /// a single-quoted name joined from words.
    #[test]
    fn duplicate_and_unclosed_names() {
        let e = crate::parse_line("EXCLUDE_OBJECT NAME=a NAME=b").unwrap_err();
        assert!(e.contains("NAME given twice"), "{e}");
        let e = crate::parse_line("EXCLUDE_OBJECT NAME='a").unwrap_err();
        assert!(e.contains("no closing single quote"), "{e}");
        let ObjectCommand::Start { name, notes } = p("EXCLUDE_OBJECT_START NAME=a NAME=b") else {
            panic!()
        };
        assert_eq!(name, "a");
        assert!(notes[0].contains("second NAME ignored"), "{notes:?}");
        for l in [
            "EXCLUDE_OBJECT_DEFINE NAME='a CENTER=1,2",
            "EXCLUDE_OBJECT_START NAME='a",
            "EXCLUDE_OBJECT_START NAME='",
            "EXCLUDE_OBJECT_END NAME='a b",
        ] {
            match p(l) {
                ObjectCommand::Malformed(n) => {
                    assert!(n.contains("no closing single quote"), "{n}")
                }
                o => panic!("{l}: {o:?}"),
            }
        }
        let ObjectCommand::Define { name, notes, .. } =
            p("EXCLUDE_OBJECT_DEFINE NAME='a  b' CENTER=1,2")
        else {
            panic!()
        };
        assert_eq!(name, "a b");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("single spaces"), "{notes:?}");
    }

    /// Review finding 7: a file with many different bad markers gives
    /// at most `MAX_LABEL_NOTES` notes and one more, and keeps no more.
    #[test]
    fn label_notes_are_capped() {
        let cell = ObjectCell::default();
        let mut it = Interpreter {
            objects: Some(cell.clone()),
            ..Interpreter::default()
        };
        let mut out = Vec::new();
        for i in 0..1000 {
            let oc = p(&format!("EXCLUDE_OBJECT_DEFINE NAME=o{i} CENTER=x{i}"));
            out.extend(it.object_command(oc).unwrap());
            // The same note again is not repeated.
            let oc = p(&format!("EXCLUDE_OBJECT_DEFINE NAME=o{i} CENTER=x{i}"));
            assert!(it.object_command(oc).unwrap().is_none());
        }
        assert_eq!(out.len(), MAX_LABEL_NOTES + 1, "{out:?}");
        assert_eq!(out.last().unwrap(), MORE_NOTES);
        assert_eq!(it.noted.len(), MAX_LABEL_NOTES);
        assert_eq!(cell.views().len(), 1000);
    }

    #[test]
    fn table_rules() {
        let mut t = ObjectTable::default();
        assert_eq!(t.exclude("a"), Err(NO_LABELS.into()));
        let mut n = Vec::new();
        t.define("a", None, None, &mut n);
        t.define("b", Some([1.0, 1.0]), None, &mut n);
        t.start("c", &mut n); // entered by START
        assert_eq!(t.views().len(), 3);
        assert!(t.views()[2].current);
        assert!(t.exclude("x").unwrap_err().contains("objects: a, b, c"));
        assert_eq!(t.exclude("c"), Ok(true));
        assert!(t.dropping().0);
        assert!(t.dropping().1.is_none(), "announced once");
        assert_eq!(t.exclude("c"), Ok(false));
        assert_eq!(t.exclude("a"), Ok(true));
        assert!(
            t.exclude("b")
                .unwrap_err()
                .contains("last object still printing")
        );
        t.start("b", &mut n); // implicitly ends c
        assert!(!t.dropping().0);
        t.end(Some("zz"), &mut n);
        assert_eq!(n.len(), 1, "{n:?}");
        assert_eq!(t.excluded_names(), vec!["a".to_string(), "c".into()]);
        assert_eq!(t.listing(), "a [excluded]\nb\nc [excluded]");
    }

    #[test]
    fn name_length_is_bounded() {
        let ok = "n".repeat(MAX_NAME_LEN);
        let long = "n".repeat(MAX_NAME_LEN + 1);
        for m in ["DEFINE", "START", "END"] {
            assert!(
                !matches!(
                    p(&format!("EXCLUDE_OBJECT_{m} NAME={ok}")),
                    ObjectCommand::Malformed(_)
                ),
                "{m}"
            );
            let ObjectCommand::Malformed(n) = p(&format!("EXCLUDE_OBJECT_{m} NAME={long}")) else {
                panic!("{m}")
            };
            assert!(n.contains("longer than 128"), "{n}");
        }
    }

    #[test]
    fn summary_matches_the_views() {
        let mut t = ObjectTable::default();
        assert_eq!(t.summary(), ObjectSummary::default());
        let mut n = Vec::new();
        t.define(
            "a",
            None,
            Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]),
            &mut n,
        );
        t.define("b", None, None, &mut n);
        t.start("b", &mut n);
        assert_eq!(t.exclude("a"), Ok(true));
        let v = t.views();
        let want = ObjectSummary {
            count: v.len(),
            current: v.iter().find(|o| o.current).map(|o| o.info.name.clone()),
            excluded: v
                .iter()
                .filter(|o| o.excluded)
                .map(|o| o.info.name.clone())
                .collect(),
        };
        assert_eq!(t.summary(), want);
        assert_eq!(want.excluded, ["a"]);
        assert_eq!(want.current.as_deref(), Some("b"));
    }

    #[test]
    fn table_limits() {
        let mut t = ObjectTable::default();
        let mut n = Vec::new();
        let big: Vec<[f64; 2]> = (0..=MAX_OUTLINE_POINTS).map(|i| [i as f64, 0.0]).collect();
        t.define("big", None, Some(big), &mut n);
        assert!(t.views()[0].info.polygon.is_empty() && n.len() == 1);
        let ok: Vec<[f64; 2]> = (0..MAX_OUTLINE_POINTS).map(|i| [i as f64, 1.0]).collect();
        for i in 0..MAX_OBJECTS + 1 {
            t.define(&format!("o{i}"), None, Some(ok.clone()), &mut n);
        }
        assert_eq!(t.views().len(), MAX_OBJECTS);
        assert!(t.points <= MAX_JOB_OUTLINE_POINTS);
        assert!(n.iter().any(|x| x.contains("outline points in this job")));
        assert!(n.iter().any(|x| x.contains("cannot be excluded")));
    }
}
