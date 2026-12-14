// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `server.history.*`: the shim's own record of the prints it watched.
//!
//! The daemon keeps no history, so the shim builds one from what it can
//! see: the job the object model reports, look by look. A job that is
//! `printing` or `paused` and is not the one being recorded opens an
//! entry; the job's own end state (`done`, `cancelled`, `failed`,
//! `interrupted` — the daemon's word for a job its process was stopped
//! in) closes it. Entries are told apart by the daemon's job id, which
//! is unique across daemon restarts, so printing the same file twice
//! gives two entries.
//!
//! The record is a JSON file in the shim's data directory, replaced
//! atomically, written when an entry is opened or closed (not while a
//! print runs, which would write every delta). A shim stopped mid-print
//! therefore leaves one `in_progress` entry behind; the first look after
//! it starts again resolves it: the same job still running is adopted
//! and goes on, anything else closes it as `interrupted`.
//!
//! The list is bounded ([`MAX_JOBS`]); the oldest entry goes when it is
//! full.

use crate::view::JobSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Entries kept.
pub const MAX_JOBS: usize = 1000;
/// Jobs one `server.history.list` answers by default.
pub const DEFAULT_LIMIT: usize = 50;
/// The status of an entry that has not finished.
pub const IN_PROGRESS: &str = "in_progress";

/// One print, as `server.history.list` reports it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    /// The entry's own id (Moonraker's six hex digits).
    pub job_id: String,
    /// The file that was printed.
    pub filename: String,
    /// `in_progress`, `completed`, `cancelled`, `error` or
    /// `interrupted`.
    pub status: String,
    /// When it started, UNIX seconds.
    pub start_time: f64,
    /// When it ended, UNIX seconds (`None` while it runs).
    pub end_time: Option<f64>,
    /// Seconds printing (time paused taken off).
    pub print_duration: f64,
    /// Seconds from start to end, time paused included.
    pub total_duration: f64,
    /// Filament used, mm (a placeholder: the daemon does not count it).
    pub filament_used: f64,
    /// The file's metadata as it was when the job started.
    pub metadata: Map<String, Value>,
    /// The daemon's own job id, to tell one job from the next.
    #[serde(default)]
    pub daemon_id: Option<String>,
}

impl Job {
    /// As a front end reads it. `exists` says whether the file is still
    /// in the store with the size it had.
    pub fn to_value(&self, exists: bool) -> Value {
        json!({
            "job_id": self.job_id,
            // No users in this stage (`access.info` says so), so no job
            // has one.
            "user": Value::Null,
            "filename": self.filename,
            "exists": exists,
            "status": self.status,
            "start_time": self.start_time,
            "end_time": self.end_time,
            "print_duration": self.print_duration,
            "total_duration": self.total_duration,
            "filament_used": self.filament_used,
            "metadata": Value::Object(self.metadata.clone()),
            "auxiliary_data": [],
        })
    }

    /// Is `snap` this same print?
    fn is(&self, snap: &JobSnapshot) -> bool {
        match (&self.daemon_id, &snap.id) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => self.filename == snap.filename,
        }
    }

    /// The size the file had when the job started, if its metadata says.
    fn recorded_size(&self) -> Option<u64> {
        self.metadata.get("size")?.as_u64()
    }
}

/// What the totals say.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Totals {
    /// Jobs finished.
    pub total_jobs: u64,
    /// Seconds of work, time paused included.
    pub total_time: f64,
    /// Seconds of printing.
    pub total_print_time: f64,
    /// Filament, mm.
    pub total_filament_used: f64,
    /// The longest single job, seconds.
    pub longest_job: f64,
    /// The longest single print, seconds.
    pub longest_print: f64,
}

impl Totals {
    /// As a front end reads them.
    pub fn to_value(&self) -> Value {
        json!({
            "total_jobs": self.total_jobs,
            "total_time": self.total_time,
            "total_print_time": self.total_print_time,
            "total_filament_used": self.total_filament_used,
            "longest_job": self.longest_job,
            "longest_print": self.longest_print,
        })
    }

    fn add(&mut self, job: &Job) {
        self.total_jobs += 1;
        self.total_time += job.total_duration;
        self.total_print_time += job.print_duration;
        self.total_filament_used += job.filament_used;
        self.longest_job = self.longest_job.max(job.total_duration);
        self.longest_print = self.longest_print.max(job.print_duration);
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    jobs: VecDeque<Job>,
    totals: Totals,
    next_id: u64,
}

/// What changed, for `notify_history_changed`.
#[derive(Debug, Clone)]
pub struct Change {
    /// `added` or `finished`.
    pub action: &'static str,
    /// The entry.
    pub job: Job,
}

/// The shim's record of the prints it watched.
#[derive(Debug)]
pub struct History {
    dir: Mutex<Option<PathBuf>>,
    state: Mutex<State>,
    /// Held across serialising and renaming, so two writers (the reader
    /// thread, a delete) cannot publish out of order: the last one to
    /// serialise is the last one on disk.
    write_lock: Mutex<()>,
}

/// The status an ended job gets, from the daemon's own job state.
fn ended_as(kiseki_state: &str) -> &'static str {
    match kiseki_state {
        "done" => "completed",
        "cancelled" => "cancelled",
        "interrupted" => "interrupted",
        // `failed`, and anything new.
        _ => "error",
    }
}

impl History {
    /// A record kept in `dir`, reading what is already there.
    pub fn open(dir: Option<&Path>) -> History {
        let history = History {
            dir: Mutex::new(None),
            state: Mutex::new(State::default()),
            write_lock: Mutex::new(()),
        };
        if let Some(d) = dir {
            history.use_dir(d);
        }
        history
    }

    /// Keep the record in `dir` from now on (with the default data
    /// directory this is only known once the daemon has said hello).
    pub fn use_dir(&self, dir: &Path) {
        let mut held = self.dir.lock().unwrap_or_else(|e| e.into_inner());
        if held.as_deref() == Some(dir) {
            return;
        }
        let path = dir.join("history.json");
        if let Ok(text) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<State>(&text) {
                Ok(mut state) => {
                    while state.jobs.len() > MAX_JOBS {
                        state.jobs.pop_front();
                    }
                    *self.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
                }
                Err(e) => {
                    // Keep it: a record is a user's own print history,
                    // and overwriting it in silence would be worse than
                    // starting empty with a word about it.
                    let bad = path.with_extension("json.bad");
                    let kept = std::fs::rename(&path, &bad);
                    eprintln!(
                        "ks-moonraker: {}: {e}; it was {} and the history starts empty",
                        path.display(),
                        match kept {
                            Ok(()) => format!("kept as {}", bad.display()),
                            Err(e) => format!("not kept aside ({e})"),
                        }
                    );
                }
            }
        }
        *held = Some(dir.to_path_buf());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Write the record (atomically). A failure is reported and the
    /// entries stay in memory: the next write may well work.
    fn write(&self) {
        let Some(dir) = self.dir.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return;
        };
        let path = dir.join("history.json");
        let _writing = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = match serde_json::to_vec(&*self.lock()) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("ks-moonraker: the history could not be written: {e}");
                return;
            }
        };
        if let Err(e) = crate::write_atomic(&path, &bytes) {
            eprintln!("ks-moonraker: {}: {e}", path.display());
        }
    }

    /// Take one look at the job layer: open, update or close an entry.
    /// `now` is UNIX seconds, `metadata` answers the file's metadata
    /// (from the cache alone: this runs on the daemon's reader thread
    /// and must not read a file).
    pub fn update(
        &self,
        snap: Option<&JobSnapshot>,
        now: f64,
        metadata: impl Fn(&str) -> Option<Map<String, Value>>,
    ) -> Vec<Change> {
        let Some(snap) = snap else {
            return Vec::new();
        };
        let mut changes = Vec::new();
        {
            let mut state = self.lock();
            let open = state
                .jobs
                .iter()
                .rposition(|j| j.status == IN_PROGRESS)
                .map(|i| (i, state.jobs[i].clone()));
            match snap.state {
                "printing" | "paused" => match open {
                    Some((i, job)) if job.is(snap) => {
                        if let Some(j) = state.jobs.get_mut(i) {
                            j.total_duration = snap.total_duration;
                            j.print_duration = snap.print_duration;
                            j.filament_used = snap.filament_used;
                        }
                        // Not a change a front end hears about: the
                        // live figures are in `print_stats`.
                        return Vec::new();
                    }
                    other => {
                        if let Some((i, _)) = other
                            && let Some(c) = finish(&mut state, i, "interrupted", now, None)
                        {
                            changes.push(c);
                        }
                        let id = next_id(&mut state);
                        let job = Job {
                            job_id: id,
                            filename: snap.filename.clone(),
                            status: IN_PROGRESS.into(),
                            // A job the shim found already running
                            // started before it: take it from the
                            // daemon's own figure.
                            start_time: now - snap.total_duration.max(0.0),
                            end_time: None,
                            print_duration: snap.print_duration,
                            total_duration: snap.total_duration,
                            filament_used: snap.filament_used,
                            metadata: metadata(&snap.filename).unwrap_or_default(),
                            daemon_id: snap.id.clone(),
                        };
                        state.jobs.push_back(job.clone());
                        while state.jobs.len() > MAX_JOBS {
                            state.jobs.pop_front();
                        }
                        changes.push(Change {
                            action: "added",
                            job,
                        });
                    }
                },
                "complete" | "cancelled" | "error" => {
                    if let Some((i, job)) = open {
                        let (status, figures) = if job.is(snap) {
                            (
                                ended_as(&snap.kiseki_state),
                                Some((
                                    snap.total_duration,
                                    snap.print_duration,
                                    snap.filament_used,
                                )),
                            )
                        } else {
                            // An entry the shim left open (it was
                            // stopped mid-print) and the daemon's last
                            // job is another one: this one was lost.
                            ("interrupted", None)
                        };
                        if let Some(c) = finish(&mut state, i, status, now, figures) {
                            changes.push(c);
                        }
                    }
                }
                // `standby`: the daemon has no job at all. An entry
                // still open was lost sight of (the daemon was
                // restarted, or the shim was down while it ended).
                _ => {
                    if let Some((i, _)) = open
                        && let Some(c) = finish(&mut state, i, "interrupted", now, None)
                    {
                        changes.push(c);
                    }
                }
            }
        }
        if !changes.is_empty() {
            self.write();
        }
        changes
    }

    /// `server.history.list`.
    pub fn list(
        &self,
        start: usize,
        limit: usize,
        since: Option<f64>,
        before: Option<f64>,
        ascending: bool,
    ) -> Vec<Job> {
        let state = self.lock();
        let mut jobs: Vec<Job> = state
            .jobs
            .iter()
            .filter(|j| since.is_none_or(|t| j.start_time >= t))
            .filter(|j| before.is_none_or(|t| j.start_time < t))
            .cloned()
            .collect();
        if !ascending {
            jobs.reverse();
        }
        jobs.into_iter().skip(start).take(limit).collect()
    }

    /// One entry by its id.
    pub fn get(&self, uid: &str) -> Option<Job> {
        self.lock().jobs.iter().find(|j| j.job_id == uid).cloned()
    }

    /// The newest entry for `filename`: what a file's metadata reports
    /// as the job that printed it.
    pub fn last_for(&self, filename: &str) -> Option<(String, f64)> {
        self.lock()
            .jobs
            .iter()
            .rev()
            .find(|j| j.filename == filename)
            .map(|j| (j.job_id.clone(), j.start_time))
    }

    /// Remove one entry, or every one of them; the ids removed. An entry
    /// that is still running is not removed (the next look would open it
    /// again as a second entry): `Err` names it.
    pub fn delete(&self, uid: Option<&str>, all: bool) -> Result<Vec<String>, String> {
        let removed = {
            let mut state = self.lock();
            let mut removed = Vec::new();
            if all {
                // The running entry stays: it is the print in progress.
                removed = state
                    .jobs
                    .iter()
                    .filter(|j| j.status != IN_PROGRESS)
                    .map(|j| j.job_id.clone())
                    .collect();
                state.jobs.retain(|j| j.status == IN_PROGRESS);
            } else if let Some(uid) = uid
                && let Some(i) = state.jobs.iter().position(|j| j.job_id == uid)
            {
                if state.jobs[i].status == IN_PROGRESS {
                    return Err(format!("{uid}: the print is still running"));
                }
                removed.push(uid.to_string());
                state.jobs.remove(i);
            }
            removed
        };
        if !removed.is_empty() {
            self.write();
        }
        Ok(removed)
    }

    /// The totals.
    pub fn totals(&self) -> Totals {
        self.lock().totals.clone()
    }

    /// Set the totals back to zero; what they were.
    pub fn reset_totals(&self) -> Totals {
        let last = {
            let mut state = self.lock();
            let last = state.totals.clone();
            state.totals = Totals::default();
            last
        };
        self.write();
        last
    }

    /// Does `name` match the file an entry recorded (same size)? Used
    /// for the `exists` field.
    pub fn file_matches(&self, job: &Job, size: Option<u64>) -> bool {
        match (size, job.recorded_size()) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(now), Some(then)) => now == then,
        }
    }
}

/// The next entry id, in Moonraker's shape (six hex digits).
fn next_id(state: &mut State) -> String {
    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1);
    format!("{id:06X}")
}

/// Close entry `i`, add it to the totals and answer the change.
fn finish(
    state: &mut State,
    i: usize,
    status: &str,
    now: f64,
    figures: Option<(f64, f64, f64)>,
) -> Option<Change> {
    let job = state.jobs.get_mut(i)?;
    if job.status != IN_PROGRESS {
        return None;
    }
    if let Some((total, print, filament)) = figures {
        job.total_duration = total;
        job.print_duration = print;
        job.filament_used = filament;
    }
    job.status = status.to_string();
    job.end_time = Some(now);
    let job = job.clone();
    state.totals.add(&job);
    Some(Change {
        action: "finished",
        job,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(state: &'static str, kiseki: &str, id: &str, total: f64, print: f64) -> JobSnapshot {
        JobSnapshot {
            filename: "a.gcode".into(),
            id: Some(id.into()),
            state,
            kiseki_state: kiseki.into(),
            message: None,
            layer: None,
            total_duration: total,
            print_duration: print,
            filament_used: 0.0,
        }
    }

    fn no_metadata(_: &str) -> Option<Map<String, Value>> {
        None
    }

    #[test]
    fn a_print_from_start_to_finish_becomes_one_entry() {
        let h = History::open(None);
        let added = h.update(
            Some(&snap("printing", "running", "j1", 0.0, 0.0)),
            1000.0,
            no_metadata,
        );
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].action, "added");
        assert_eq!(added[0].job.status, IN_PROGRESS);
        assert_eq!(added[0].job.start_time, 1000.0);
        // Running: the figures move, and nobody is told.
        assert!(
            h.update(
                Some(&snap("printing", "running", "j1", 10.0, 9.0)),
                1010.0,
                no_metadata
            )
            .is_empty()
        );
        assert!(
            h.update(
                Some(&snap("paused", "paused", "j1", 20.0, 15.0)),
                1020.0,
                no_metadata
            )
            .is_empty()
        );
        let done = h.update(
            Some(&snap("complete", "done", "j1", 30.0, 24.0)),
            1030.0,
            no_metadata,
        );
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].action, "finished");
        assert_eq!(done[0].job.status, "completed");
        assert_eq!(done[0].job.end_time, Some(1030.0));
        assert_eq!(done[0].job.total_duration, 30.0);
        assert_eq!(done[0].job.print_duration, 24.0);
        // Saying it again changes nothing.
        assert!(
            h.update(
                Some(&snap("complete", "done", "j1", 30.0, 24.0)),
                1040.0,
                no_metadata
            )
            .is_empty()
        );
        let totals = h.totals();
        assert_eq!(totals.total_jobs, 1);
        assert_eq!(totals.total_time, 30.0);
        assert_eq!(totals.total_print_time, 24.0);
        assert_eq!(totals.longest_job, 30.0);
        assert_eq!(h.list(0, 50, None, None, false).len(), 1);
    }

    #[test]
    fn every_way_a_job_can_end_is_recorded() {
        for (state, kiseki, status) in [
            ("complete", "done", "completed"),
            ("cancelled", "cancelled", "cancelled"),
            ("error", "failed", "error"),
            ("error", "interrupted", "interrupted"),
        ] {
            let h = History::open(None);
            h.update(
                Some(&snap("printing", "running", "j", 0.0, 0.0)),
                10.0,
                no_metadata,
            );
            let end = h.update(Some(&snap(state, kiseki, "j", 5.0, 5.0)), 20.0, no_metadata);
            assert_eq!(end.len(), 1, "{kiseki}");
            assert_eq!(end[0].job.status, status, "{kiseki}");
        }
    }

    #[test]
    fn a_second_print_of_the_same_file_is_a_second_entry() {
        let h = History::open(None);
        h.update(
            Some(&snap("printing", "running", "j1", 0.0, 0.0)),
            10.0,
            no_metadata,
        );
        h.update(
            Some(&snap("complete", "done", "j1", 5.0, 5.0)),
            20.0,
            no_metadata,
        );
        let added = h.update(
            Some(&snap("printing", "running", "j2", 0.0, 0.0)),
            30.0,
            no_metadata,
        );
        assert_eq!(added.len(), 1);
        let jobs = h.list(0, 50, None, None, false);
        assert_eq!(jobs.len(), 2);
        assert_ne!(jobs[0].job_id, jobs[1].job_id);
        assert_eq!(jobs[0].status, IN_PROGRESS, "newest first by default");
        assert_eq!(jobs[1].status, "completed");
    }

    /// A job the shim finds already running is recorded from where it
    /// is, with the start time the daemon's own figure implies.
    #[test]
    fn a_job_already_running_when_the_shim_starts_is_adopted() {
        let h = History::open(None);
        let added = h.update(
            Some(&snap("printing", "running", "j1", 120.0, 100.0)),
            1000.0,
            no_metadata,
        );
        assert_eq!(added[0].job.start_time, 880.0, "120 s ago");
        assert_eq!(added[0].job.total_duration, 120.0);
    }

    /// A shim stopped mid-print leaves an open entry; the first look
    /// after it starts again either continues it or closes it.
    #[test]
    fn an_entry_left_open_by_a_restart_is_resolved() {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let h = History::open(Some(&dir));
            h.update(
                Some(&snap("printing", "running", "j1", 10.0, 10.0)),
                1000.0,
                no_metadata,
            );
        }
        // The same job is still running: it goes on, with no second
        // entry and no duplicate notification.
        let h = History::open(Some(&dir));
        assert_eq!(h.list(0, 50, None, None, false).len(), 1);
        assert!(
            h.update(
                Some(&snap("printing", "running", "j1", 60.0, 60.0)),
                1050.0,
                no_metadata
            )
            .is_empty()
        );
        assert_eq!(h.list(0, 50, None, None, false)[0].total_duration, 60.0);
        let done = h.update(
            Some(&snap("complete", "done", "j1", 90.0, 90.0)),
            1080.0,
            no_metadata,
        );
        assert_eq!(done.len(), 1);
        assert_eq!(h.list(0, 50, None, None, false)[0].status, "completed");

        // The other way: the daemon knows nothing of it any more.
        {
            let h = History::open(Some(&dir));
            h.update(
                Some(&snap("printing", "running", "j2", 10.0, 10.0)),
                2000.0,
                no_metadata,
            );
        }
        let h = History::open(Some(&dir));
        let resolved = h.update(
            Some(&JobSnapshot {
                state: "standby",
                kiseki_state: "none".into(),
                ..snap("standby", "none", "", 0.0, 0.0)
            }),
            2100.0,
            no_metadata,
        );
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].job.status, "interrupted");
        assert_eq!(resolved[0].job.end_time, Some(2100.0));
        // Two jobs in all, and the file holds them both.
        let h = History::open(Some(&dir));
        assert_eq!(h.list(0, 50, None, None, false).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job that starts while another is still open closes that one.
    #[test]
    fn a_new_job_closes_one_left_open() {
        let h = History::open(None);
        h.update(
            Some(&snap("printing", "running", "j1", 0.0, 0.0)),
            10.0,
            no_metadata,
        );
        let changes = h.update(
            Some(&snap("printing", "running", "j2", 0.0, 0.0)),
            20.0,
            no_metadata,
        );
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].action, "finished");
        assert_eq!(changes[0].job.status, "interrupted");
        assert_eq!(changes[1].action, "added");
    }

    #[test]
    fn the_list_is_paged_filtered_and_ordered() {
        let h = History::open(None);
        for i in 0..5u64 {
            let id = format!("j{i}");
            let t = 1000.0 + (i as f64) * 100.0;
            h.update(
                Some(&snap("printing", "running", &id, 0.0, 0.0)),
                t,
                no_metadata,
            );
            h.update(
                Some(&snap("complete", "done", &id, 10.0, 10.0)),
                t + 10.0,
                no_metadata,
            );
        }
        assert_eq!(h.list(0, 50, None, None, false).len(), 5);
        assert_eq!(h.list(0, 2, None, None, false).len(), 2);
        assert_eq!(h.list(4, 50, None, None, false).len(), 1);
        let newest_first = h.list(0, 1, None, None, false);
        let oldest_first = h.list(0, 1, None, None, true);
        assert!(newest_first[0].start_time > oldest_first[0].start_time);
        assert_eq!(h.list(0, 50, Some(1200.0), None, false).len(), 3);
        assert_eq!(h.list(0, 50, None, Some(1200.0), false).len(), 2);
        // One by its id, and deleting it.
        let one = h.list(0, 1, None, None, true).remove(0);
        assert_eq!(
            h.get(&one.job_id).map(|j| j.job_id),
            Some(one.job_id.clone())
        );
        assert_eq!(
            h.delete(Some(&one.job_id), false),
            Ok(vec![one.job_id.clone()])
        );
        assert!(h.get(&one.job_id).is_none());
        assert_eq!(h.delete(Some("nope"), false), Ok(vec![]));
        assert_eq!(h.delete(None, true).map(|v| v.len()), Ok(4));
        assert!(h.list(0, 50, None, None, false).is_empty());
    }

    /// An entry left open by a stopped shim is closed even when the
    /// daemon's last job is another one that has already ended.
    #[test]
    fn an_open_entry_is_closed_when_the_last_job_is_another_one() {
        let dir =
            std::env::temp_dir().join(format!("ks-moonraker-hist-orph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let h = History::open(Some(&dir));
            h.update(
                Some(&snap("printing", "running", "jA", 10.0, 10.0)),
                1000.0,
                no_metadata,
            );
        }
        let h = History::open(Some(&dir));
        let changes = h.update(
            Some(&snap("complete", "done", "jB", 90.0, 90.0)),
            2000.0,
            no_metadata,
        );
        assert_eq!(changes.len(), 1, "the orphan was closed");
        assert_eq!(changes[0].job.status, "interrupted");
        assert_eq!(changes[0].job.end_time, Some(2000.0));
        let jobs = h.list(0, 50, None, None, false);
        assert!(jobs.iter().all(|j| j.status != IN_PROGRESS), "{jobs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The running print's entry cannot be deleted (the next look would
    /// open a second one for the same job); the finished ones can, and
    /// `all` leaves the running one.
    #[test]
    fn the_running_prints_entry_is_not_deleted() {
        let h = History::open(None);
        h.update(
            Some(&snap("printing", "running", "old", 0.0, 0.0)),
            10.0,
            no_metadata,
        );
        h.update(
            Some(&snap("complete", "done", "old", 5.0, 5.0)),
            15.0,
            no_metadata,
        );
        h.update(
            Some(&snap("printing", "running", "j1", 0.0, 0.0)),
            20.0,
            no_metadata,
        );
        let running = h.list(0, 1, None, None, false).remove(0);
        assert_eq!(running.status, IN_PROGRESS);
        let err = h.delete(Some(&running.job_id), false).unwrap_err();
        assert!(err.contains("still running"), "{err}");
        assert_eq!(
            h.delete(None, true).map(|v| v.len()),
            Ok(1),
            "only the old one"
        );
        // The next look finds the same entry and opens no second one.
        assert!(
            h.update(
                Some(&snap("printing", "running", "j1", 30.0, 30.0)),
                50.0,
                no_metadata
            )
            .is_empty()
        );
        assert_eq!(h.list(0, 50, None, None, false).len(), 1);
    }

    /// Writers of one file do not trample each other's temporary file:
    /// every write succeeds and the file stays whole.
    #[test]
    fn concurrent_writes_all_succeed_and_the_file_parses() {
        let dir =
            std::env::temp_dir().join(format!("ks-moonraker-hist-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.json");
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let body =
                            format!("{{\"t\":{t},\"i\":{i},\"pad\":\"{}\"}}", "x".repeat(20_000));
                        crate::write_atomic(&path, body.as_bytes()).expect("a write");
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(serde_json::from_str::<Value>(&text).is_ok(), "whole");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file is left: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_totals_add_up_and_can_be_reset() {
        let h = History::open(None);
        for (i, (total, print)) in [(30.0, 25.0), (100.0, 90.0)].into_iter().enumerate() {
            let id = format!("j{i}");
            h.update(
                Some(&snap("printing", "running", &id, 0.0, 0.0)),
                0.0,
                no_metadata,
            );
            h.update(
                Some(&snap("complete", "done", &id, total, print)),
                total,
                no_metadata,
            );
        }
        let t = h.totals();
        assert_eq!(t.total_jobs, 2);
        assert_eq!(t.total_time, 130.0);
        assert_eq!(t.total_print_time, 115.0);
        assert_eq!(t.longest_job, 100.0);
        assert_eq!(t.longest_print, 90.0);
        let last = h.reset_totals();
        assert_eq!(last.total_jobs, 2);
        assert_eq!(h.totals().total_jobs, 0);
        assert_eq!(
            h.list(0, 50, None, None, false).len(),
            2,
            "the entries stay"
        );
    }

    #[test]
    fn an_entry_carries_the_files_metadata_and_whether_it_still_exists() {
        let h = History::open(None);
        let meta = |_: &str| -> Option<Map<String, Value>> {
            match json!({"size": 1234, "layer_count": 7}) {
                Value::Object(o) => Some(o),
                _ => None,
            }
        };
        h.update(
            Some(&snap("printing", "running", "j1", 0.0, 0.0)),
            10.0,
            meta,
        );
        let job = h.list(0, 1, None, None, false).remove(0);
        assert_eq!(job.metadata["layer_count"], json!(7));
        assert!(h.file_matches(&job, Some(1234)), "the same file");
        assert!(!h.file_matches(&job, Some(99)), "replaced since");
        assert!(!h.file_matches(&job, None), "gone");
        let value = job.to_value(true);
        assert_eq!(value["status"], json!(IN_PROGRESS));
        assert_eq!(value["exists"], json!(true));
        assert_eq!(value["user"], Value::Null);
        assert_eq!(value["metadata"]["layer_count"], json!(7));
        assert_eq!(value["auxiliary_data"], json!([]));
        assert_eq!(value["end_time"], Value::Null);
    }

    #[test]
    fn the_record_is_bounded() {
        let h = History::open(None);
        for i in 0..MAX_JOBS + 10 {
            let id = format!("j{i}");
            h.update(
                Some(&snap("printing", "running", &id, 0.0, 0.0)),
                i as f64,
                no_metadata,
            );
            h.update(
                Some(&snap("complete", "done", &id, 1.0, 1.0)),
                i as f64,
                no_metadata,
            );
        }
        assert_eq!(h.list(0, MAX_JOBS * 2, None, None, false).len(), MAX_JOBS);
    }

    #[test]
    fn no_job_at_all_records_nothing() {
        let h = History::open(None);
        assert!(h.update(None, 10.0, no_metadata).is_empty());
        assert!(h.list(0, 50, None, None, false).is_empty());
    }
}
