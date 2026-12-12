// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one-shot commands of `kiseki-printer` (`run FILE`, `exec LINE...`)
//! as library functions over an in-process [`LocalClient`]
//! (`docs/binaries-proposal.md` sections 2, 3 and 8; slice 1).
//!
//! The binary brings the daemon core up with no listener, waits for the
//! session ([`wait_ready`]), runs one of [`run_job`] or [`exec_lines`] and
//! ends through `Daemon::shutdown` (every device halted, heaters off,
//! motors released). These functions only talk to the core through the
//! client; they block on the daemon's clock, so tests run them in virtual
//! time on a participant thread.
//!
//! Signals reach them through [`Signals`]: the binary's signal thread
//! counts SIGINT/SIGTERM and marks SIGUSR1 (and sends the SIGUSR1 and
//! second-signal emergency stops itself, lock-free); the loops here look
//! at it at least every [`POLL`] of the clock and act: the first stop
//! cancels the job (`run`) or clears the queue and aborts the running line
//! (`exec`).

use crate::core::LocalClient;
use kiseki_api::{
    ApiError, BatchResult, Call, GcodeBatchParams, GcodeRunParams, HeaterState, JobStatus,
    Notification, OutputResult, StateDoc, Summary, Topic, TopicsParams,
    objects::{Mirror, ObjectsGetResult, ObjectsListResult, ObjectsSubscribeParams},
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// Done: `run` job `done`, every `exec` line answered OK, `check` loads.
pub const EXIT_OK: i32 = 0;
/// Failed: a line answered with an error, the job failed, the machine
/// faulted (an emergency stop included), `check` diagnostics.
pub const EXIT_FAILED: i32 = 1;
/// The job was cancelled, not by a signal (a terminal key, another client).
pub const EXIT_CANCELLED: i32 = 2;
/// Not ready: config error, no device, bring-up failed, latched at start,
/// board owned by another process.
pub const EXIT_NOT_READY: i32 = 3;
/// Usage.
pub const EXIT_USAGE: i32 = 64;
/// A daemon thread failed.
pub const EXIT_THREAD_FAILED: i32 = 70;
/// Stopped by the first SIGINT/SIGTERM (clean cancel or abort).
pub const EXIT_SIGNAL: i32 = 130;
/// A second SIGINT/SIGTERM: halted at once (emergency-stop path).
pub const EXIT_HALTED: i32 = 131;

/// How often the loops look at [`Signals`] and the daemon's health at
/// most (daemon clock).
pub const POLL: Duration = Duration::from_millis(100);

/// What the signal thread saw. Any thread; never blocks.
#[derive(Debug, Default)]
pub struct Signals {
    stops: AtomicU32,
    estop: AtomicBool,
}

impl Signals {
    /// A SIGINT or SIGTERM; returns how many there have been.
    pub fn stop(&self) -> u32 {
        self.stops.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// A SIGUSR1 (an emergency stop, sent by the caller).
    pub fn estop(&self) {
        self.estop.store(true, Ordering::SeqCst);
    }

    /// SIGINT/SIGTERM so far.
    pub fn stops(&self) -> u32 {
        self.stops.load(Ordering::SeqCst)
    }

    /// Whether SIGUSR1 came.
    pub fn estopped(&self) -> bool {
        self.estop.load(Ordering::SeqCst)
    }
}

/// What the one-shot shows; the binary prints it (terminal line, plain
/// lines, `--quiet`), tests collect it.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Job progress with the heaters as last published.
    Job(Box<JobStatus>, Vec<HeaterState>),
    /// `exec`: lines processed so far, sent every [`LINES_STEP`] lines and
    /// once more with the final count when at least that many ran.
    Lines(usize),
    /// Output of a line or the job (stdout).
    Text(String),
    /// An error or a note (stderr; shown with `--quiet` too).
    Error(String),
    /// The closing line (shown with `--quiet` too).
    Final(String),
}

/// `exec` reports its line count every this many lines.
pub const LINES_STEP: usize = 100;

/// Report `n` lines done when a step was passed since `last`.
fn note_lines(n: usize, last: &mut usize, out: &mut dyn FnMut(Out)) {
    if n >= *last + LINES_STEP {
        *last = n - n % LINES_STEP;
        out(Out::Lines(n));
    }
}

/// The hint added to a bring-up refused because another process owns a
/// device (`docs/binaries-proposal.md` decision 6).
pub const OWNED_HINT: &str =
    "hint: a running kiseki-printer owns this printer; send it commands with kiseki-cli";

/// Wait until the session is up and idle (bring-up once, no retry).
/// `Err((code, message))`: [`EXIT_NOT_READY`] with the reason, or
/// [`EXIT_SIGNAL`]/[`EXIT_HALTED`] when stopped meanwhile.
pub fn wait_ready(c: &LocalClient, sig: &Signals) -> Result<StateDoc, (i32, String)> {
    let clock = c.handle().clock().clone();
    loop {
        if let Some(code) = stopped_code(sig) {
            return Err((code, "stopped during bring-up".into()));
        }
        let d = c
            .state()
            .map_err(|e| (EXIT_NOT_READY, format!("state.get: {}", e.message)))?;
        match d.summary {
            Summary::Connecting => clock.sleep(Duration::from_millis(20)),
            Summary::Idle => return Ok(d),
            Summary::ConfigError => {
                let why = d.config.errors.join("\n");
                return Err((EXIT_NOT_READY, format!("config: {why}")));
            }
            Summary::Faulted => {
                let why = d
                    .machine
                    .as_ref()
                    .and_then(|m| m.reason.clone())
                    .unwrap_or_else(|| "faulted".into());
                return Err((EXIT_NOT_READY, format!("machine faulted at start: {why}")));
            }
            other => {
                let mut why = d.last_error.clone().unwrap_or_else(|| other.to_string());
                if why.contains("in use by another Kiseki process") {
                    why = format!("{why}\n{OWNED_HINT}");
                }
                return Err((EXIT_NOT_READY, format!("bring-up failed: {why}")));
            }
        }
    }
}

/// 131 after a second stop, else 130 after one, else none.
fn stopped_code(sig: &Signals) -> Option<i32> {
    match sig.stops() {
        0 => None,
        1 => Some(EXIT_SIGNAL),
        _ => Some(EXIT_HALTED),
    }
}

/// `objects.subscribe` to every object, as a [`Mirror`] of the answer;
/// `None` if the daemon refused it (the run then polls `state.get`).
fn follow_objects(c: &LocalClient) -> Option<Mirror> {
    let list: ObjectsListResult = serde_json::from_value(c.call(Call::ObjectsList).ok()?).ok()?;
    let r: ObjectsGetResult = serde_json::from_value(
        c.call(Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select: [("*".to_string(), None)].into(),
            min_interval_s: None,
        }))
        .ok()?,
    )
    .ok()?;
    let mut m = Mirror::new(&list);
    m.snapshot(r);
    Some(m)
}

/// `run FILE` (alias `print FILE`): `path` as a print job through the
/// core (`start_job_path`), progress to `out`, until the job's final state.
/// Returns the exit code.
pub fn run_job(
    c: &LocalClient,
    path: &std::path::Path,
    sig: &Signals,
    out: &mut dyn FnMut(Out),
) -> i32 {
    run_job_with(c, path, sig, follow_objects, out)
}

/// [`run_job`] with the object subscription as an argument, so a test can
/// refuse it (the local daemon never does).
#[doc(hidden)]
pub fn run_job_with(
    c: &LocalClient,
    path: &std::path::Path,
    sig: &Signals,
    follow: fn(&LocalClient) -> Option<Mirror>,
    out: &mut dyn FnMut(Out),
) -> i32 {
    let _ = c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Job],
    }));
    // The heaters and the summary follow the object model; the state
    // document is its view (`Model::state_doc`). A model that fails to
    // parse is reported once and `state.get` is read for each delta; after
    // a refused subscribe (reported once) `state.get` is read on every turn
    // of the loop below, at least every [`POLL`].
    let mut mirror = follow(c);
    if mirror.is_none() {
        out(Out::Error(
            "objects.subscribe refused: the heaters and summary follow state.get".into(),
        ));
    }
    let mut model_error = false;
    let id = c.start_job_path(path);
    let mut cancel_sent = false;
    let mut heaters: Vec<HeaterState> = current_doc(c, mirror.as_ref(), &mut model_error, out)
        .map(|d| d.heaters)
        .unwrap_or_default();
    // The answer to `job.start` (the job has started, or it was refused).
    loop {
        if let Some(code) = health(c, sig) {
            return code;
        }
        if sig.stops() == 1 && !cancel_sent {
            cancel_sent = true;
            c.send(Call::JobCancel);
        }
        if let Some(r) = c.wait(Some(id), POLL) {
            if let Err(e) = r.into_result() {
                out(Out::Error(format!("{}: {}", path.display(), e.message)));
                return stopped_code(sig).unwrap_or(EXIT_FAILED);
            }
            break;
        }
    }
    let mut last: Option<JobStatus> = None;
    let fin = 'run: loop {
        if let Some(code) = health(c, sig) {
            return code;
        }
        if sig.stops() >= 1 && !cancel_sent {
            cancel_sent = true;
            c.send(Call::JobCancel);
        }
        let mut batch: Vec<Notification> = c.next_notification(POLL).into_iter().collect();
        batch.extend(c.take_notifications());
        for n in batch {
            match n {
                Notification::Job(st) => {
                    let done = is_final(&st.state);
                    out(Out::Job(Box::new(st.clone()), heaters.clone()));
                    last = Some(st.clone());
                    if done {
                        break 'run st;
                    }
                }
                Notification::Objects(delta) => {
                    if let Some(m) = mirror.as_mut() {
                        m.apply(&delta);
                    }
                    let Some(d) = current_doc(c, mirror.as_ref(), &mut model_error, out) else {
                        continue;
                    };
                    heaters.clone_from(&d.heaters);
                    // The job's own final notification is the normal end;
                    // this catches one that was missed.
                    if let Some(j) = missed_final(&d, last.as_ref()) {
                        break 'run j;
                    }
                }
                _ => {}
            }
        }
        if mirror.is_none()
            && let Ok(d) = c.state()
        {
            heaters.clone_from(&d.heaters);
            if let Some(j) = missed_final(&d, last.as_ref()) {
                break 'run j;
            }
        }
    };
    let state = c.state().ok();
    let machine = state
        .as_ref()
        .and_then(|d| d.machine.as_ref())
        .map(|m| m.state.clone());
    out(Out::Final(kiseki_api::text::job_end_line(
        &fin,
        machine.as_deref(),
    )));
    // The heater hold summary of the job that just ended.
    if let Some(j) = state.as_ref().and_then(|d| d.last_job.as_ref()) {
        for h in &j.heaters {
            out(Out::Final(kiseki_api::text::hold_line(h)));
        }
    }
    if let Some(code) = stopped_code(sig).filter(|c| *c == EXIT_HALTED) {
        return code;
    }
    let faulted = state
        .as_ref()
        .is_some_and(|d| d.summary == Summary::Faulted);
    if sig.estopped() || faulted {
        return EXIT_FAILED;
    }
    match fin.state.as_str() {
        "done" => EXIT_OK,
        "cancelled" if sig.stops() >= 1 => EXIT_SIGNAL,
        "cancelled" => EXIT_CANCELLED,
        _ => EXIT_FAILED,
    }
}

/// The exit code once the daemon has shut down: a second stop counted
/// after the command had already ended with [`EXIT_SIGNAL`] (during or
/// after the shutdown) exits [`EXIT_HALTED`] as any second stop does.
/// Every other code stands. 131 here means two stops were counted, not
/// that an emergency stop was executed: a halt sent after
/// `Daemon::shutdown` reaches devices that are already halted, heaters
/// off and motors released. A stop after this read still prints
/// `signal: emergency stop` and the process exits 130.
pub fn exit_code_after_shutdown(code: i32, sig: &Signals) -> i32 {
    if code == EXIT_SIGNAL && sig.stops() >= 2 {
        EXIT_HALTED
    } else {
        code
    }
}

fn is_final(state: &str) -> bool {
    matches!(state, "done" | "cancelled" | "failed")
}

/// The current state document for `run`: the mirror's model when it
/// parses, else `state.get` (a model error is reported once to `out`).
fn current_doc(
    c: &LocalClient,
    mirror: Option<&Mirror>,
    err: &mut bool,
    out: &mut dyn FnMut(Out),
) -> Option<StateDoc> {
    if let Some(m) = mirror {
        match m.model() {
            Ok(model) => return Some(model.state_doc(0.0)),
            Err(what) if !*err => {
                *err = true;
                out(Out::Error(format!("objects: {what}; using state.get")));
            }
            Err(_) => {}
        }
    }
    c.state().ok()
}

/// The job ended without its final `job` notification: the document has no
/// running or queued job and its last job is the one `seen` in `job`
/// notifications (a document published before this job started still has an
/// earlier one).
fn missed_final(d: &StateDoc, seen: Option<&JobStatus>) -> Option<JobStatus> {
    if d.job.is_none()
        && !matches!(d.summary, Summary::Printing | Summary::Paused)
        && let Some(j) = d.last_job.as_ref()
        && seen.is_some_and(|s| s.id == j.status.id)
    {
        Some(j.status.clone())
    } else {
        None
    }
}

/// A failed daemon thread (70) or a second stop (131): the loops end at
/// once; the binary then exits through its own paths.
fn health(c: &LocalClient, sig: &Signals) -> Option<i32> {
    if c.handle().failed() {
        return Some(EXIT_THREAD_FAILED);
    }
    (sig.stops() >= 2).then_some(EXIT_HALTED)
}

/// `exec LINE...`: each line as console G-code (`gcode.run`), in order,
/// output to `out`; stops at the first line answered with an error (exit
/// 1, decision 8). Returns the exit code.
pub fn exec_lines(
    c: &LocalClient,
    lines: &[String],
    sig: &Signals,
    out: &mut dyn FnMut(Out),
) -> i32 {
    let mut aborted = false;
    let mut last = 0;
    for (i, line) in lines.iter().enumerate() {
        if let Some(code) = stopped_code(sig) {
            return code;
        }
        note_lines(i, &mut last, out);
        let id = c.send(Call::GcodeRun(GcodeRunParams { line: line.clone() }));
        let r = loop {
            if let Some(code) = health(c, sig) {
                return code;
            }
            if sig.stops() >= 1 && !aborted {
                aborted = true;
                c.send(Call::QueueClear);
                c.send(Call::MachineAbort);
            }
            if let Some(r) = c.wait(Some(id), POLL) {
                break r;
            }
        };
        match r.into_result() {
            Ok(v) => {
                let o: Result<OutputResult, _> = serde_json::from_value(v);
                for l in o.map(|o| o.output).unwrap_or_default() {
                    out(Out::Text(l));
                }
            }
            Err(ApiError { message, .. }) => {
                out(Out::Error(format!("{line}: {message}")));
                return stopped_code(sig).unwrap_or(EXIT_FAILED);
            }
        }
        if sig.estopped() {
            return EXIT_FAILED;
        }
    }
    if lines.len() >= LINES_STEP {
        out(Out::Lines(lines.len()));
    }
    if sig.estopped() {
        return EXIT_FAILED;
    }
    stopped_code(sig).unwrap_or(EXIT_OK)
}

/// `exec --file FILE [--stats]`: the file's lines as one `gcode.batch`
/// (console G-code with continuous lookahead, no job), output to `out`;
/// stops at the first failing line (exit 1). With `stats`, the motion
/// statistics follow as [`Out::Final`] lines. The first stop clears the
/// queue and aborts the batch (130), as for `exec LINE...`.
pub fn exec_batch(
    c: &LocalClient,
    lines: Vec<String>,
    stats: bool,
    sig: &Signals,
    out: &mut dyn FnMut(Out),
) -> i32 {
    if let Some(code) = stopped_code(sig) {
        return code;
    }
    let id = c.send(Call::GcodeBatch(GcodeBatchParams { lines, stats }));
    let mut aborted = false;
    let mut last = 0;
    let r = loop {
        if let Some(code) = health(c, sig) {
            return code;
        }
        if sig.stops() >= 1 && !aborted {
            aborted = true;
            c.send(Call::QueueClear);
            c.send(Call::MachineAbort);
        }
        note_lines(c.handle().batch_lines() as usize, &mut last, out);
        if let Some(r) = c.wait(Some(id), POLL) {
            break r;
        }
    };
    let b: BatchResult = match r.into_result().and_then(|v| {
        serde_json::from_value(v)
            .map_err(|e| ApiError::new(kiseki_api::ErrorCode::Io, e.to_string()))
    }) {
        Ok(b) => b,
        Err(e) => {
            out(Out::Error(format!("gcode.batch: {}", e.message)));
            return stopped_code(sig).unwrap_or(EXIT_FAILED);
        }
    };
    if b.lines >= LINES_STEP {
        out(Out::Lines(b.lines));
    }
    for o in b.output {
        out(Out::Text(o.text));
    }
    if let Some(f) = &b.failed {
        out(Out::Error(format!(
            "line {} `{}`: {}",
            f.line, f.text, f.error.message
        )));
    }
    if let Some(st) = &b.stats {
        out(Out::Final(format!(
            "{} lines ok; machine {}",
            b.lines, b.machine
        )));
        for l in kiseki_api::text::batch_stats_lines(st) {
            out(Out::Final(l));
        }
    }
    if let Some(code) = stopped_code(sig) {
        return code;
    }
    if sig.estopped() || b.failed.is_some() {
        return EXIT_FAILED;
    }
    EXIT_OK
}

/// The daemon's persisted emergency-stop latch as a one-shot on real
/// devices without `--data` sees it (user decision 2026-12-03): `latch` is
/// the file the daemon would use by default. Read only: never written,
/// cleared or created. `Ok(())`: clear (the file, or a directory on its
/// path, does not exist: no daemon kept a latch). `Err(message)`: refuse
/// before any device is opened, exit [`EXIT_NOT_READY`]; a latch that is
/// set, and also one that cannot be read (no permission, an I/O error, a
/// directory at the path), which fails safe as the daemon's own read does.
pub fn check_persisted_latch(latch: &std::path::Path) -> Result<(), String> {
    let why = match std::fs::read_to_string(latch) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(t) => {
            let t = t.trim();
            if t.is_empty() {
                "emergency stop".to_string()
            } else {
                t.to_string()
            }
        }
        Err(e) => format!("the latch file could not be read ({e}); assumed latched"),
    };
    Err(format!(
        "the emergency-stop latch of this printer is set ({}: {why}); a one-shot \
         never clears it: start the daemon (kiseki-printer --config FILE) and run \
         `kiseki-cli recover`, or give --data DIR to come up latched",
        latch.display()
    ))
}

/// The console lines of `exec`'s arguments: each argument is one line,
/// passed as written (a `;` starts a G-code comment, which the interpreter
/// handles; it is not a separator, user decision 2026-12-03); `-` stands
/// for the lines of `stdin`. Blank lines are dropped.
pub fn split_lines(
    args: &[String],
    stdin: &mut dyn std::io::BufRead,
) -> std::io::Result<Vec<String>> {
    let mut v = Vec::new();
    for a in args {
        if a == "-" {
            let mut s = String::new();
            stdin.read_to_string(&mut s)?;
            v.extend(
                s.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from),
            );
        } else {
            let l = a.trim();
            if !l.is_empty() {
                v.push(l.to_string());
            }
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second stop during the shutdown (after the cancel ended the job
    /// with 130) sent the emergency stop: 131. One stop leaves 130, and
    /// codes other than 130 stand (ksk-b3cn).
    #[test]
    fn a_second_stop_during_the_shutdown_turns_130_into_131() {
        let sig = Signals::default();
        assert_eq!(exit_code_after_shutdown(EXIT_OK, &sig), EXIT_OK);
        sig.stop();
        assert_eq!(exit_code_after_shutdown(EXIT_SIGNAL, &sig), EXIT_SIGNAL);
        sig.stop();
        assert_eq!(exit_code_after_shutdown(EXIT_SIGNAL, &sig), EXIT_HALTED);
        assert_eq!(exit_code_after_shutdown(EXIT_HALTED, &sig), EXIT_HALTED);
        assert_eq!(exit_code_after_shutdown(EXIT_OK, &sig), EXIT_OK);
        assert_eq!(exit_code_after_shutdown(EXIT_FAILED, &sig), EXIT_FAILED);
        assert_eq!(
            exit_code_after_shutdown(EXIT_THREAD_FAILED, &sig),
            EXIT_THREAD_FAILED
        );
    }

    #[test]
    fn exec_arguments_are_one_line_each_and_read_stdin() {
        let mut stdin = std::io::Cursor::new("G28 ; home\n\n  M114 \n");
        let v = split_lines(
            &[
                "G90".into(),
                "G1 X1 ; M104 S200".into(),
                "-".into(),
                "  ".into(),
                "M84".into(),
            ],
            &mut stdin,
        )
        .unwrap();
        assert_eq!(v, ["G90", "G1 X1 ; M104 S200", "G28 ; home", "M114", "M84"]);
    }

    #[test]
    fn a_persisted_latch_refuses_a_real_one_shot() {
        let d = std::env::temp_dir().join(format!("kiseki-latch-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // No directory at all (no daemon ever ran): clear, and nothing created.
        let f = d.join("estop-latched");
        assert_eq!(check_persisted_latch(&f), Ok(()));
        assert!(!d.exists());
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(check_persisted_latch(&f), Ok(()));
        // Set: refused, the reason and the recover named; the file stays.
        std::fs::write(&f, "estop from the API\n").unwrap();
        let e = check_persisted_latch(&f).unwrap_err();
        assert!(e.contains("estop from the API"), "{e}");
        assert!(e.contains("kiseki-cli recover"), "{e}");
        assert!(f.exists());
        std::fs::write(&f, "").unwrap();
        assert!(
            check_persisted_latch(&f)
                .unwrap_err()
                .contains("emergency stop")
        );
        // Unreadable (a directory at the path): refused, never assumed clear.
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        assert!(
            check_persisted_latch(&f)
                .unwrap_err()
                .contains("could not be read")
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missed_final_job_notification_is_found_in_the_document() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../web/src/lib/api/fixture.json")).unwrap();
        let mut d: StateDoc =
            serde_json::from_value(fixture["results"]["state.get"].clone()).unwrap();
        let status: JobStatus =
            serde_json::from_value(fixture["notifications"]["job"]["data"].clone()).unwrap();
        d.summary = Summary::Idle;
        d.job = None;
        d.last_job = Some(kiseki_api::JobReport {
            status: status.clone(),
            output: Vec::new(),
            heaters: Vec::new(),
        });
        assert_eq!(missed_final(&d, Some(&status)), Some(status.clone()));
        // No `job` notification seen yet, or the document's last job is an
        // earlier one: not the end of this job.
        assert_eq!(missed_final(&d, None), None);
        let newer = JobStatus {
            id: Some("newer".into()),
            ..status.clone()
        };
        assert_eq!(missed_final(&d, Some(&newer)), None);
        for summary in [Summary::Printing, Summary::Paused] {
            d.summary = summary;
            assert_eq!(missed_final(&d, Some(&status)), None);
        }
        d.summary = Summary::Idle;
        d.job = Some(status.clone());
        assert_eq!(missed_final(&d, Some(&status)), None);
        d.job = None;
        d.last_job = None;
        assert_eq!(missed_final(&d, Some(&status)), None);
    }

    #[test]
    fn signals_count_stops() {
        let s = Signals::default();
        assert_eq!(stopped_code(&s), None);
        assert_eq!(s.stop(), 1);
        assert_eq!(stopped_code(&s), Some(EXIT_SIGNAL));
        assert_eq!(s.stop(), 2);
        assert_eq!(stopped_code(&s), Some(EXIT_HALTED));
        assert!(!s.estopped());
        s.estop();
        assert!(s.estopped());
    }
}
