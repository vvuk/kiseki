// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-monitor`: live telemetry of a Kiseki host (`docs/monitor.md`).
//!
//! ```text
//! kiseki-monitor [PATH|HOST:PORT] [--record FILE[.gz]] [--web [ADDR]] [--static DIR] [--plain]
//! kiseki-monitor --replay FILE [--speed N] [--record FILE] [--web [ADDR]] [--static DIR] [--plain]
//! ```
//!
//! The tap address defaults to `$XDG_RUNTIME_DIR/kiseki-telemetry.sock`
//! (what `kiseki-cli ... print FILE --telemetry` listens on). The terminal
//! UI is the default; `--web` also serves the WebSocket feed and static
//! files (default `127.0.0.1:8765`); `--plain` (or no terminal) prints a
//! summary line per second instead of the UI. `--replay` plays a recording
//! at its recorded pace times `--speed` (0: as fast as possible).
#![allow(clippy::disallowed_methods)]

use kiseki_monitor::source::{self, Msg, Recorder, Target};
use kiseki_monitor::tui::{self, App, Key};
use kiseki_monitor::web;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Opts {
    target: Target,
    record: Option<PathBuf>,
    replay: Option<PathBuf>,
    speed: f64,
    skip_gaps: bool,
    web: Option<String>,
    static_dir: Option<PathBuf>,
    plain: bool,
}

const USAGE: &str = "usage: kiseki-monitor [PATH|HOST:PORT] [--record FILE] [--replay FILE [--speed N] [--no-skip]] [--web [ADDR]] [--static DIR] [--plain]";

fn parse() -> Result<Opts, String> {
    let mut o = Opts {
        target: Target::Unix(kiseki_telemetry::default_socket()),
        record: None,
        replay: None,
        speed: 1.0,
        skip_gaps: true,
        web: None,
        static_dir: None,
        plain: false,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        let mut val = |k: &str| it.next().cloned().ok_or(format!("{k} needs a value"));
        match a.as_str() {
            "--record" => o.record = Some(val("--record")?.into()),
            "--replay" => o.replay = Some(val("--replay")?.into()),
            "--speed" => {
                o.speed = val("--speed")?
                    .parse()
                    .ok()
                    .filter(|v: &f64| *v >= 0.0)
                    .ok_or("--speed: a number >= 0")?;
            }
            "--static" => o.static_dir = Some(val("--static")?.into()),
            "--plain" => o.plain = true,
            "--no-skip" => o.skip_gaps = false,
            "--web" => {
                let v = it.next_if(|n| !n.starts_with("--"));
                o.web = Some(v.cloned().unwrap_or_else(|| web::DEFAULT_ADDR.into()));
            }
            "-h" | "--help" => return Err(USAGE.into()),
            s if s.starts_with("--") => return Err(format!("unknown option {s}\n{USAGE}")),
            s => o.target = Target::parse(s),
        }
    }
    Ok(o)
}

fn main() {
    let o = match parse() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(o) {
        eprintln!("kiseki-monitor: {e}");
        std::process::exit(1);
    }
}

fn run(o: Opts) -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))?;
    }
    let rec = match &o.record {
        Some(p) => Some(Recorder::create(p).map_err(|e| format!("{}: {e}", p.display()))?),
        None => None,
    };
    let reader = match &o.replay {
        Some(p) => source::spawn_replay(
            p.clone(),
            o.speed,
            o.skip_gaps,
            tx,
            rec.clone(),
            stop.clone(),
        )
        .map_err(|e| format!("{}: {e}", p.display()))?,
        None => source::spawn_live(o.target.clone(), tx, rec.clone(), stop.clone())?,
    };
    let mode = if o.replay.is_some() { "replay" } else { "live" };
    let shared = Arc::new(Mutex::new(kiseki_monitor::history::History::default()));
    let hub = web::Hub::default();
    if let Some(addr) = &o.web {
        if addr
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|a| !a.ip().is_loopback())
        {
            eprintln!(
                "warning: --web {addr} is reachable from the network: no authentication; it serves the stream and the files of --static"
            );
        }
        let dir = o.static_dir.clone().or_else(web::default_static_dir);
        match &dir {
            Some(d) => eprintln!("web: serving {}", d.display()),
            None => eprintln!(
                "web: the web app is not built (see web/README.md); serving a page that says how"
            ),
        }
        let a = web::serve(addr, dir, shared.clone(), hub.clone())?;
        eprintln!("web: http://{a}/ (WebSocket feed at ws://{a}/ws)");
    }
    let tty = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    let r = if o.plain || !tty {
        plain(mode, &rx, &shared, &hub, o.web.is_some(), &stop)
    } else {
        ui(mode, &rx, &shared, &hub, &stop)
    };
    stop.store(true, Ordering::Relaxed);
    drop(rx);
    let _ = reader.join();
    if let Some(w) = rec {
        w.flush();
    }
    r
}

/// Apply one message to the shared history (and the web clients).
fn apply(
    m: Msg,
    app: &mut App,
    shared: &Mutex<kiseki_monitor::history::History>,
    hub: &web::Hub,
    mode: &str,
) {
    match m {
        Msg::Record(r, line) => {
            use kiseki_monitor::history::Pushed;
            // The shared history is for the web clients, the app's for the
            // UI: both hold pointers to the same parsed snapshots.
            let is_snap = matches!(r, kiseki_telemetry::Record::Snap(_));
            let mut stream = None;
            let pushed = if let kiseki_telemetry::Record::Snap(s) = r {
                let s = Arc::new(s);
                if let Ok(mut h) = shared.lock() {
                    h.push_snap(s.clone(), line.clone());
                    stream = Some((h.session, h.dropped));
                }
                app.hist.push_snap(s, line.clone())
            } else {
                if let Ok(mut h) = shared.lock() {
                    h.push(r.clone(), line.clone());
                    stream = Some((h.session, h.dropped));
                }
                app.hist.push(r, line.clone())
            };
            // Before the record: a new session reaches the pages ahead of
            // the new stream's hello (no-op when unchanged).
            if let Some((session, dropped)) = stream {
                hub.set_stream(session, dropped);
            }
            let hello = app.hist.hello_line().cloned();
            match pushed {
                Pushed::Repeat => {}
                Pushed::Added => hub.broadcast(&line),
                Pushed::Reset => {
                    // A new stream: clients are told with its hello (for a
                    // snapshot that restarted the stream, the old hello).
                    if is_snap && let Some(h) = hello {
                        hub.broadcast(&h);
                    }
                    hub.broadcast(&line);
                }
            }
        }
        Msg::Status(s) => {
            hub.set_status(mode, &s, false);
            app.status = s;
        }
        Msg::End => {
            app.ended = true;
            hub.set_status(mode, &app.status, true);
            app.status += " (replay ended)";
        }
    }
}

fn plain(
    mode: &str,
    rx: &Receiver<Msg>,
    shared: &Mutex<kiseki_monitor::history::History>,
    hub: &web::Hub,
    serving: bool,
    stop: &AtomicBool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = App::default();
    let mut last = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(m) => {
                let status = matches!(m, Msg::Status(_));
                apply(m, &mut app, shared, hub, mode);
                if status {
                    eprintln!("{}", app.status);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            // The source is gone (a replay ended): keep serving the web
            // clients what was received until stopped.
            Err(_) if serving => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => break,
        }
        if app.ended && !serving {
            break;
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            if let Some(s) = app.hist.latest() {
                let q: Vec<String> = s
                    .devices
                    .iter()
                    .map(|d| {
                        d.queued_s
                            .map_or("-".into(), |q| format!("{:.0}ms", q * 1e3))
                    })
                    .collect();
                println!(
                    "t {:.1}s {} job {} speed {:.0} mm/s seg {:.0}/s queued [{}] web clients {}",
                    s.t_s,
                    s.state,
                    s.job.as_ref().map_or("-".into(), |j| format!(
                        "{} {:.1}%",
                        j.state,
                        j.progress.unwrap_or(0.0) * 100.0
                    )),
                    s.motion.speed_mm_s.unwrap_or(0.0),
                    s.motion.segments_per_s.unwrap_or(0.0),
                    q.join(" "),
                    hub.clients()
                );
            }
        }
    }
    Ok(())
}

fn ui(
    mode: &str,
    rx: &Receiver<Msg>,
    shared: &Mutex<kiseki_monitor::history::History>,
    hub: &web::Hub,
    stop: &AtomicBool,
) -> Result<(), Box<dyn std::error::Error>> {
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    let mut term = ratatui::init();
    let mut app = App::default();
    let r = (|| -> Result<(), Box<dyn std::error::Error>> {
        while !stop.load(Ordering::SeqCst) {
            // Take everything that arrived, then draw once.
            while let Ok(m) = rx.try_recv() {
                apply(m, &mut app, shared, hub, mode);
            }
            term.draw(|f| tui::draw(f, &app))?;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                let key = match k.code {
                    KeyCode::Char(' ' | 'p') => Some(Key::Pause),
                    KeyCode::Char('+' | '=' | ']') => Some(Key::Wider),
                    KeyCode::Char('-' | '[') => Some(Key::Narrower),
                    KeyCode::Tab | KeyCode::Char('d') => Some(Key::NextDevice),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        Some(Key::Quit)
                    }
                    KeyCode::Char('q') | KeyCode::Esc => Some(Key::Quit),
                    _ => None,
                };
                if key.is_some_and(|k| app.key(k)) {
                    return Ok(());
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    r
}
