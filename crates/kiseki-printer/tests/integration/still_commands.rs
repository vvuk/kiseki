// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! Plugin commands with `during-job` that go wrong during a print, end to end
//! in virtual time: slow ones, hung ones and very many of them. The print does
//! not stop for them, and one that was given up changes nothing any more.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::host_process::{Rig, again, idle, kill, log, logged, ready, run};
use crate::stages::{NEEDS, config, gains, job, last_job, lead, skipped_in, traced, up, up_with};
use kiseki_api::ext::HostStatus;
use kiseki_api::{Call, ErrorCode, Summary};
use kiseki_machine::{Machine, TraceSample};
use kiseki_printer::LocalClient;
use std::sync::Arc;
use std::time::Duration;

fn machine(r: &Rig) -> Arc<Machine> {
    r.daemon.as_ref().unwrap().handle().machine().unwrap()
}

/// At X 10 and at rest.
fn start(c: &LocalClient) {
    run(c, "G1 X10 F6000").unwrap();
    run(c, "M400").unwrap();
}

/// `n` moves of `step` mm from X 10, each with `line` behind it.
fn moves(n: u32, step: f64, line: &str) -> String {
    let one = |i: u32| format!("G1 X{:.3}\n{line}\n", 10.0 + f64::from(i) * step);
    (1..=n).map(one).collect()
}

/// Run `text` from X 10 as a print, with `meanwhile` a second after its start:
/// how long it took, and in how many runs of motion.
fn print(r: &Rig, c: &LocalClient, text: &str, meanwhile: impl FnOnce()) -> (f64, u64) {
    start(c);
    let m = machine(r);
    let (runs, t) = (m.motion_stats().runs, r.clock.now());
    job(r, c, text);
    r.clock.sleep(Duration::from_secs(1));
    meanwhile();
    idle(c);
    let last = last_job(c);
    assert!(last.contains("\"state\":\"done\""), "{last}");
    let took = r.clock.elapsed(t).as_secs_f64();
    (took, m.motion_stats().runs - runs)
}

/// A line that one print gave up changes nothing in the next one, and what
/// that one sets itself holds.
#[test]
fn a_command_that_was_given_up_changes_nothing_later() {
    let (r, c) = up("late");
    lead(&c, "DO=configure").unwrap();
    // The program is at work until after the start of the second print.
    print(
        &r,
        &c,
        "G90\nG1 X20 F1200\nSTILL DO=deaf N=4\nG1 X30\n",
        || {},
    );
    assert_eq!(skipped_in(&last_job(&c)), 1);
    let text = format!(
        "G90\nG1 F1200\n{}STILL N=0.8\nG1 X130\n",
        moves(500, 0.2, "")
    );
    let t = traced(&r, || {
        print(&r, &c, &text, || {});
    });
    let g: Vec<f64> = gains(&t).iter().map(|g| g.0).collect();
    assert_eq!(g, [1.0, 0.8], "{:#?}", log(&c));
    assert_eq!(skipped_in(&last_job(&c)), 0);
    assert_eq!(logged(&c, "late Err(Cancelled("), 1, "{:#?}", log(&c));
    assert_eq!(logged(&c, "late set Err(Cancelled("), 1);
    assert_eq!(lead(&c, "").unwrap().controls["gain"], 0.8);

    // What it had set before it was given up holds, and the report says so.
    print(
        &r,
        &c,
        "G90\nG1 X20 F1200\nSTILL DO=gain-deaf N=6\nG1 X30\n",
        || {},
    );
    let last = last_job(&c);
    assert!(
        last.contains("STILL 1 (1 after it had set a control, which holds)"),
        "{last}"
    );
    assert_eq!(lead(&c, "").unwrap().controls["gain"], 0.4);
}

/// A program that does not answer what was broken off is not locked out for
/// good: its next command ends that, and the log says it once.
#[test]
fn a_program_that_owes_an_answer_goes_on_with_its_next_command() {
    let (r, c) = up("mute");
    lead(&c, "DO=configure").unwrap();
    again(&r, &c, "mute");
    r.wait(&c, HostStatus::Ready);
    let hung = "G90\nG1 X20 F1200\nSTILL DO=sleep N=3\nG1 X30\n";
    let never = || logged(&c, "it never answered the command of session");
    for (n, line) in [(1, "STAGE DO=set GAIN=0.5"), (2, "STILL N=0.5")] {
        print(&r, &c, hung, || {});
        assert_eq!(skipped_in(&last_job(&c)), 1);
        let what_to_do = || logged(&c, "call one of its commands while nothing prints");
        assert_eq!(what_to_do(), n - 1);
        r.clock.sleep(Duration::from_secs(11));
        // In a print it is known to be busy, and by now the log says what to do.
        print(&r, &c, "G90\nG1 X20 F1200\nSTILL N=0.7\nG1 X30\n", || {});
        assert!(last_job(&c).contains("still works on a command that was broken off"));
        assert_eq!((never(), what_to_do()), (n - 1, n), "{:#?}", log(&c));
        // Nothing shows yet that the program has taken this one.
        let e = run(&c, line).unwrap_err();
        assert!(e.message.contains("was broken off"), "{e:?}");
        assert_eq!(never(), n, "{:#?}", log(&c));
        run(&c, line).unwrap();
        assert_eq!(lead(&c, "").unwrap().controls["gain"], 0.5);
        assert_eq!(never(), n);
        lead(&c, "DO=set GAIN=1").unwrap();
    }
    // A command that moves shows it with its first call.
    print(&r, &c, hung, || {});
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(run(&c, "TUNE N=2").unwrap(), ["2 moves"]);
    assert_eq!(never(), 3);
}

/// Two hundred moves of 10 ms, each with a command behind it that is answered,
/// but slowly: the print does not stop once and takes as long as with `M105`.
/// So it is with a macro, called from the file and from the console.
#[test]
fn many_slow_commands_do_not_stop_a_print() {
    let (r, c) = up("many");
    lead(&c, "DO=configure").unwrap();
    let text = |line: &str| format!("G90\nG1 F2400\n{}", moves(200, 0.4, line));
    let (plain, _) = print(&r, &c, &text("M105"), || {});
    let is_as_plain = |what: &str, (took, runs): (f64, u64), plain: f64, some: Option<bool>| {
        let skipped = skipped_in(&last_job(&c));
        println!("{what}: {took:.2} s, {runs} run, {skipped} skipped; M105 {plain:.2} s");
        assert_eq!(runs, 1, "{what}");
        // The start is held back for a moment, once, however long the print.
        assert!((took - plain).abs() < 0.12, "{what}: {took} {plain}");
        if let Some(some) = some {
            assert_eq!(skipped > 0, some, "{what}: {skipped}");
        }
    };
    for (line, some) in [
        ("STILL N=1", Some(false)),
        // About as long as its move: either will do.
        ("STILL DO=sleep N=0.005", None),
        ("STILL DO=sleep N=0.02", Some(true)),
        ("STILL DO=sleep N=0.05", Some(true)),
        ("STILL DO=sleep N=0.09", Some(true)),
    ] {
        is_as_plain(line, print(&r, &c, &text(line), || {}), plain, some);
    }
    let around = |line: &str| {
        let (a, b) = (moves(400, 0.1, ""), moves(800, 0.1, ""));
        format!("G90\nG1 F1200\n{a}{line}\n{}", &b[a.len()..])
    };
    let (plain, _) = print(&r, &c, &around("M105"), || {});
    let took = print(&r, &c, &around("MANY"), || {});
    is_as_plain("a macro in the file", took, plain, Some(true));
    let mut out = Vec::new();
    let took = print(&r, &c, &around(""), || out = run(&c, "MANY").unwrap());
    is_as_plain("a macro in the console", took, plain, Some(true));
    let warned = out.iter().flat_map(|o| o.lines());
    let warned = warned.filter(|l| l.starts_with("warning: STILL: ")).count();
    assert_eq!(warned, skipped_in(&last_job(&c)), "{out:#?}");
}

/// Thirty pieces of 0.2 s that each end at rest: every one has its own time for
/// commands at its start, so none of a healthy program is lost, and one that
/// hangs costs only the lines that it holds up.
#[test]
fn a_print_that_stops_often_loses_no_command() {
    let (r, c) = up("pieces");
    lead(&c, "DO=configure").unwrap();
    let text = |line: &str| {
        let piece = |i: u32| {
            let at = |n: u32| format!("G1 X{:.1}\n", 10.0 + 0.4 * f64::from(i % 10 * 20 + n));
            let rest: String = (2..=20).map(at).collect();
            format!("{}{}{rest}M400\n", at(1), line.repeat(3))
        };
        let all: String = (0..30).map(piece).collect();
        format!("G90\nG1 F2400\n{all}")
    };
    let (plain, runs) = print(&r, &c, &text("M105\n"), || {});
    for n in ["0.001", "0.01"] {
        let (took, n_runs) = print(&r, &c, &text(&format!("STILL DO=sleep N={n}\n")), || {});
        let skipped = skipped_in(&last_job(&c));
        println!(
            "{n} s: {took:.2} s, {n_runs} runs, {skipped} of 90 skipped; M105 {plain:.2} s, {runs}"
        );
        assert_eq!((skipped, n_runs), (0, runs), "{n} s");
        // At most 0.1 s for each start.
        assert!(took - plain < 3.0, "{took} {plain}");
    }
    // The first line of all takes too long, and the pieces after it do not pay.
    let slow = text("STILL N=1\n").replacen("N=1", "DO=sleep N=0.3", 1);
    print(&r, &c, &slow, || {});
    let skipped = skipped_in(&last_job(&c));
    assert!((1..=3).contains(&skipped), "{skipped}");
}

/// At a high speed and a low acceleration the slowing down at the end of what
/// is queued takes many moves: the wait ends before the first of them.
#[test]
fn a_hung_command_does_not_slow_fast_moves_down() {
    let (r, c) = up("fast");
    lead(&c, "DO=configure").unwrap();
    for after in [120, 200, 240] {
        let all = moves(400, 0.5, "");
        let a = moves(after, 0.5, "");
        let text = format!(
            "G90\nSET_VELOCITY_LIMIT ACCEL=500\nG1 F9000\n{a}STILL DO=sleep N=30\n{}",
            &all[a.len()..]
        );
        start(&c);
        let t = traced(&r, || {
            print(&r, &c, &text, || {});
        });
        let inside = |s: &&TraceSample| (30.0..170.0).contains(&((s.pos - t[0].pos).abs() / 80.0));
        let slowest = t.iter().filter(inside).map(|s| s.vel.abs());
        let slowest = slowest.fold(f64::INFINITY, f64::min) / 80.0;
        assert!(slowest > 141.0, "after {after} moves: {slowest} mm/s");
        assert_eq!(skipped_in(&last_job(&c)), 1);
    }
}

/// Thousands of commands, answered or not, leave the event log to others.
#[test]
fn many_commands_do_not_fill_the_log() {
    let (r, c) = up("log");
    lead(&c, "DO=configure").unwrap();
    let before = log(&c).len();
    let many = "STILL N=0.5\n".repeat(3000);
    print(&r, &c, &format!("G90\nG1 X20 F1200\n{many}G1 X30\n"), || {});
    let l = log(&c);
    assert!(l.len() < before + 12, "{l:#?}");
    let text = format!(
        "G90\nG1 F1200\nG1 X10.1\nSTILL DO=deaf N=20\n{}",
        moves(1500, 0.05, "STILL N=1")
    );
    let before = log(&c).len();
    print(&r, &c, &text, || {});
    let l = log(&c);
    assert!(l.len() < before + 16, "{l:#?}");
    assert_eq!(logged(&c, "no answer within"), 1, "{l:#?}");
    let n = skipped_in(&last_job(&c));
    assert!(n > 1400, "{n}");
    assert_eq!(logged(&c, &format!("went on without them: STILL {n}")), 1);
    assert!(last_job(&c).len() < 4000);
}

/// What arrives while a job waits for such a command is acted on at once, or
/// as soon as the wait is over.
#[test]
fn stops_that_arrive_during_a_command() {
    let (r, c) = up("stops");
    lead(&c, "DO=configure").unwrap();
    // The queue is full when the line is read.
    let text = |line: &str| {
        let (a, all) = (moves(400, 0.2, ""), moves(500, 0.2, ""));
        format!("G90\nG1 F1200\n{a}{line}\n{}", &all[a.len()..])
    };
    let hung = text("STILL DO=sleep N=30");
    let begin = || {
        start(&c);
        let sleeps = logged(&c, "plugin tune: sleeps");
        job(&r, &c, &hung);
        while logged(&c, "plugin tune: sleeps") == sleeps {
            r.clock.sleep(Duration::from_millis(20));
        }
    };
    let since = |t| r.clock.elapsed(t).as_secs_f64();

    // A pause: the motion runs out, the print goes on after it.
    begin();
    c.call(Call::JobPause).unwrap();
    c.wait_state(Duration::from_secs(10), |d| d.summary == Summary::Paused)
        .unwrap();
    assert_eq!(
        run(&c, "STILL N=0.9").unwrap(),
        ["done"],
        "answered while paused"
    );
    c.call(Call::JobResume).unwrap();
    idle(&c);
    assert!(last_job(&c).contains("\"state\":\"done\""));
    assert_eq!(skipped_in(&last_job(&c)), 1);

    // A reload is refused in a job, as ever.
    begin();
    let e = c.call(Call::ConfigReload).unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    // A cancel ends the wait.
    let t = r.clock.now();
    c.call(Call::JobCancel).unwrap();
    idle(&c);
    assert!(last_job(&c).contains("\"state\":\"cancelled\""));
    assert!(since(t) < 1.0, "{}", since(t));

    // An emergency stop, from outside and from the command itself.
    for own in [false, true] {
        if own {
            start(&c);
            job(&r, &c, &text("STILL DO=estop"));
        } else {
            begin();
            let t = r.clock.now();
            c.call(Call::Estop).unwrap();
            c.wait_state(Duration::from_secs(10), |d| d.summary == Summary::Faulted)
                .unwrap();
            assert!(since(t) < 0.5, "{}", since(t));
        }
        c.wait_state(Duration::from_secs(10), |d| {
            d.summary == Summary::Faulted && d.job.is_none()
        })
        .unwrap();
        let last = last_job(&c);
        assert!(
            last.contains("\"state\":\"failed\"") && last.contains("emergency stop"),
            "{last}"
        );
        assert_eq!(skipped_in(&last), 0, "it did not go on: {last}");
        c.call(Call::MachineRecover).unwrap();
        r.clock.sleep(Duration::from_secs(3));
        ready(&c);
        // The machine is a new one, and the command of before is over.
        lead(&c, "DO=configure").unwrap();
        run(&c, "STILL N=0.9").unwrap();
    }

    // A fault that the machine finds itself: a board stops answering.
    begin();
    r.sim.lock().unwrap().as_ref().unwrap().unplug_device(0);
    c.wait_state(Duration::from_secs(20), |d| d.job.is_none())
        .unwrap();
    let last = last_job(&c);
    assert!(
        last.contains("\"state\":\"failed\"") && last.contains("machine faulted"),
        "{last}"
    );
}

/// With no job: a reload that changes the plugin while its command runs waits
/// for the command, and the program that is killed in one frees the console.
#[test]
fn a_reload_and_a_kill_with_no_job() {
    let (r, c) = up("reload");
    lead(&c, "DO=configure").unwrap();
    let long = c.send(crate::host_process::line("STILL DO=sleep N=3"));
    r.clock.sleep(Duration::from_millis(500));
    *r.next.lock().unwrap() = config(&r.dir, "again", NEEDS);
    let reload = c.send(Call::ConfigReload);
    let wait = Duration::from_secs(30);
    c.wait(Some(long), wait).unwrap().into_result().unwrap();
    c.wait(Some(reload), wait).unwrap().into_result().unwrap();
    ready(&c);
    r.wait(&c, HostStatus::Ready);
    run(&c, "STILL DO=sleep N=0.1").unwrap();
    let pid = r.host(&c)["pid"].as_u64().unwrap();
    let long = c.send(crate::host_process::line("STILL DO=sleep N=30"));
    r.clock.sleep(Duration::from_millis(500));
    kill(u32::try_from(pid).unwrap());
    let e = c.wait(Some(long), Duration::from_secs(2)).unwrap();
    assert!(e.into_result().is_err());
}

/// Front ends learn which commands they may offer during a print.
#[test]
fn the_list_of_commands_says_which_run_during_a_job() {
    let (_r, c) = up_with("list", "ok", NEEDS, Some("test_stage"));
    let l: kiseki_api::MacrosResult =
        serde_json::from_value(c.call(Call::MacrosList).unwrap()).unwrap();
    let during: Vec<_> = l.macros.iter().filter(|m| m.during_job).collect();
    assert!(during.len() == 1 && during[0].name == "STILL", "{during:?}");
    assert!(l.macros.iter().any(|m| m.name == "STAGE"));
}
