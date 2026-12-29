// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Screens for reviewers and tests: a drawn buffer as plain text (the
//! snapshots), as ANSI (`.ans`, for `cat` in a terminal) and as HTML (one
//! `<pre>` with inline colours), and the fixture screens the screens
//! example and the snapshot tests draw.

use crate::shell::{Note, Screen, Session, StopView, Tab};
use crate::theme::Theme;
use kiseki_api::StateDoc;
use kiseki_cli::console::Kind;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

/// The buffer as text, one string per row.
pub fn text(b: &Buffer) -> Vec<String> {
    (0..b.area.height)
        .map(|y| {
            (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn rgb(c: Color) -> Option<(u8, u8, u8)> {
    Some(match c {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Black => (0, 0, 0),
        Color::Red => (205, 49, 49),
        Color::Green => (13, 188, 121),
        Color::Yellow => (229, 229, 16),
        Color::Blue => (36, 114, 200),
        Color::Magenta => (188, 63, 188),
        Color::Cyan => (17, 168, 205),
        Color::Gray => (229, 229, 229),
        Color::DarkGray => (102, 102, 102),
        Color::White => (255, 255, 255),
        Color::Indexed(i) => crate::theme::xterm(i),
        _ => return None,
    })
}

/// The SGR parameters of a colour as the terminal is sent it (`fg`: the
/// foreground's): 24-bit, an xterm index, or a named colour.
fn sgr(c: Color, fg: bool) -> Option<String> {
    let base = if fg { 30 } else { 40 };
    let named = |i: u8| {
        Some(format!(
            ";{}",
            if i < 8 { base + i } else { base + 60 + i - 8 }
        ))
    };
    match c {
        Color::Reset => None,
        Color::Rgb(r, g, b) => Some(format!(";{};2;{r};{g};{b}", base + 8)),
        Color::Indexed(i) => Some(format!(";{};5;{i}", base + 8)),
        Color::Black => named(0),
        Color::Red => named(1),
        Color::Green => named(2),
        Color::Yellow => named(3),
        Color::Blue => named(4),
        Color::Magenta => named(5),
        Color::Cyan => named(6),
        Color::Gray => named(7),
        Color::DarkGray => named(8),
        Color::LightRed => named(9),
        Color::LightGreen => named(10),
        Color::LightYellow => named(11),
        Color::LightBlue => named(12),
        Color::LightMagenta => named(13),
        Color::LightCyan => named(14),
        Color::White => named(15),
    }
}

/// The buffer as ANSI escapes (the colours as the terminal is sent them:
/// 24-bit, 256 or named), one line per row.
pub fn ansi(b: &Buffer) -> String {
    let mut o = String::new();
    for y in 0..b.area.height {
        let mut last = None;
        for x in 0..b.area.width {
            let c = &b[(x, y)];
            let key = (c.fg, c.bg, c.modifier);
            if last != Some(key) {
                o.push_str("\x1b[0");
                if let Some(p) = sgr(c.fg, true) {
                    o.push_str(&p);
                }
                if let Some(p) = sgr(c.bg, false) {
                    o.push_str(&p);
                }
                if c.modifier.contains(Modifier::BOLD) {
                    o.push_str(";1");
                }
                if c.modifier.contains(Modifier::DIM) {
                    o.push_str(";2");
                }
                if c.modifier.contains(Modifier::REVERSED) {
                    o.push_str(";7");
                }
                o.push('m');
                last = Some(key);
            }
            o.push_str(c.symbol());
        }
        o.push_str("\x1b[0m\n");
    }
    o
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The buffer as one HTML `<pre>` with inline styles (default colours:
/// `fg`, `bg`).
pub fn html(b: &Buffer, fg: (u8, u8, u8), bg: (u8, u8, u8)) -> String {
    let mut o = format!(
        "<pre style=\"font-family:monospace;line-height:1.2;color:rgb{fg:?};background:rgb{bg:?};display:inline-block;padding:4px\">"
    );
    for y in 0..b.area.height {
        let mut x = 0;
        while x < b.area.width {
            let c = &b[(x, y)];
            let key = (c.fg, c.bg, c.modifier);
            let mut run = String::new();
            while x < b.area.width && (b[(x, y)].fg, b[(x, y)].bg, b[(x, y)].modifier) == key {
                run.push_str(b[(x, y)].symbol());
                x += 1;
            }
            let (mut f, mut g) = (rgb(c.fg), rgb(c.bg));
            if c.modifier.contains(Modifier::REVERSED) {
                (f, g) = (g.or(Some(bg)), f.or(Some(fg)));
            }
            let mut st = String::new();
            if let Some(f) = f {
                let _ = write!(st, "color:rgb{f:?};");
            }
            if let Some(g) = g {
                let _ = write!(st, "background:rgb{g:?};");
            }
            if c.modifier.contains(Modifier::BOLD) {
                st.push_str("font-weight:bold;");
            }
            if c.modifier.contains(Modifier::DIM) {
                st.push_str("opacity:0.6;");
            }
            if st.is_empty() {
                o.push_str(&esc(&run));
            } else {
                let _ = write!(o, "<span style=\"{st}\">{}</span>", esc(&run));
            }
        }
        o.push('\n');
    }
    o.push_str("</pre>");
    o
}

/// The fixture states of the screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixture {
    /// Idle, connected.
    Idle,
    /// A job running.
    Printing,
    /// Halted by an emergency stop.
    Halted,
    /// The session lost; the stop line down too.
    Disconnected,
    /// Printing, after a first Ctrl-\ (the hint shown).
    Armed,
}

impl Fixture {
    /// Every fixture.
    pub const ALL: [Fixture; 5] = [
        Fixture::Idle,
        Fixture::Printing,
        Fixture::Halted,
        Fixture::Disconnected,
        Fixture::Armed,
    ];

    /// Its file-name word.
    pub fn word(self) -> &'static str {
        match self {
            Fixture::Idle => "idle",
            Fixture::Printing => "printing",
            Fixture::Halted => "halted",
            Fixture::Disconnected => "disconnected",
            Fixture::Armed => "armed",
        }
    }

    /// The state document it is drawn from (a file in `dir`).
    fn doc_file(self) -> &'static str {
        match self {
            Fixture::Idle | Fixture::Disconnected => "idle.json",
            Fixture::Printing | Fixture::Armed => "printing.json",
            Fixture::Halted => "halted.json",
        }
    }
}

/// The fixtures' directory in the source tree.
pub fn fixture_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
}

/// A fixture state document from `dir`.
pub fn fixture_doc(dir: &Path, name: &str) -> Result<StateDoc, String> {
    let p = dir.join(name);
    let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
}

/// The screen of a fixture at `now` (the Console tab).
pub fn fixture(f: Fixture, dir: &Path, theme: Theme, now: Instant) -> Result<Screen, String> {
    let doc = fixture_doc(dir, f.doc_file())?;
    let mut s = Screen::new("ender3-skr-mini-test-fixture", theme, Tab::Console);
    s.daemon = Some("0.1.0".into());
    s.session = Session::Up;
    s.stop = StopView {
        link: true,
        ..StopView::default()
    };
    let t = doc.t_s;
    s.daemon_at = Some((t, now));
    let log: &[(Kind, f64, &str)] = match f {
        Fixture::Idle | Fixture::Disconnected => &[
            (
                Kind::Info,
                0.0,
                "connected to ender3-skr-mini-test-fixture (idle); `help` for commands, `quit` to leave",
            ),
            (Kind::Echo, 1.0, "status"),
            (Kind::Out, 1.0, "idle: machine ready, no job"),
        ],
        Fixture::Printing | Fixture::Armed => &[
            (Kind::Echo, 1.0, "enable"),
            (
                Kind::Event(kiseki_api::Level::Info),
                1.2,
                "[info] machine: motors enabled",
            ),
            (Kind::Echo, 2.0, "print cube.gcode"),
            (Kind::Out, 2.0, "job cube.gcode started"),
        ],
        Fixture::Halted => &[
            (Kind::Echo, 1.0, "G4 S600"),
            (
                Kind::Event(kiseki_api::Level::Error),
                3.0,
                "STOP sent (Ctrl-\\ twice)",
            ),
            (
                Kind::Event(kiseki_api::Level::Error),
                3.0,
                "[error] emergency stop requested",
            ),
            (Kind::Out, 3.0, "STOP sent: halted"),
            (Kind::Error, 3.0, "error: gcode.run: cancelled"),
        ],
    };
    for (k, ts, l) in log {
        s.model.push(*k, Some(t.min(*ts)), l, 120);
    }
    s.model.doc = Some(doc);
    s.state_fresh = true;
    match f {
        Fixture::Disconnected => {
            s.session =
                Session::Down("the connection to the daemon was lost: the daemon closed it".into());
            s.stop.link = false;
            s.model.push(
                Kind::Error,
                None,
                "connection lost: the connection to the daemon was lost: the daemon closed it; reconnecting every second",
                120,
            );
        }
        Fixture::Armed => {
            s.stop.armed_until = Some(now + Duration::from_millis(1200));
        }
        Fixture::Halted => {
            s.stop.note = Some(Note {
                text: "STOP sent: halted".into(),
                alarm: false,
                until: Some(now + Duration::from_secs(5)),
            });
        }
        _ => {}
    }
    Ok(s)
}

/// Draw `s` at `w` x `h`.
pub fn render(s: &Screen, w: u16, h: u16, now: Instant) -> Buffer {
    let mut b = Buffer::empty(Rect::new(0, 0, w, h));
    crate::shell::draw(&mut b, s, now);
    b
}

/// A Dashboard fixture: the objects captured from the simulator in a
/// state, with the temperatures seen before (`tests/fixtures/dash-*.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashFixture {
    /// Idle, heating, not homed.
    Idle,
    /// A job running.
    Printing,
    /// The job paused.
    Paused,
    /// Halted by an emergency stop.
    Halted,
    /// The printing state, the session lost.
    Disconnected,
}

impl DashFixture {
    /// Every one.
    pub const ALL: [DashFixture; 5] = [
        DashFixture::Idle,
        DashFixture::Printing,
        DashFixture::Paused,
        DashFixture::Halted,
        DashFixture::Disconnected,
    ];

    /// Its file-name word.
    pub fn word(self) -> &'static str {
        match self {
            DashFixture::Idle => "idle",
            DashFixture::Printing => "printing",
            DashFixture::Paused => "paused",
            DashFixture::Halted => "halted",
            DashFixture::Disconnected => "disconnected",
        }
    }

    /// The capture it is drawn from.
    pub fn file(self) -> &'static str {
        match self {
            DashFixture::Idle => "dash-idle.json",
            DashFixture::Printing | DashFixture::Disconnected => "dash-printing.json",
            DashFixture::Paused => "dash-paused.json",
            DashFixture::Halted => "dash-halted.json",
        }
    }
}

/// A capture: the daemon's clock, `objects.list`, `objects.get` of every
/// object, and the heaters seen before it as (seconds before the
/// capture, heater, temperature, target).
pub struct Capture {
    /// The daemon's clock at the capture, s.
    pub t_s: f64,
    /// The objects.
    pub model: kiseki_api::objects::Model,
    /// The history.
    pub hist: Vec<(f64, String, Option<f64>, f64)>,
}

/// Read a capture file.
pub fn capture(dir: &Path, name: &str) -> Result<Capture, String> {
    capture_edit(dir, name, |_| {})
}

/// Read a capture file with `edit` applied to its raw JSON.
pub fn capture_edit(
    dir: &Path,
    name: &str,
    edit: impl FnOnce(&mut serde_json::Value),
) -> Result<Capture, String> {
    use kiseki_api::objects::{Mirror, ObjectsGetResult, ObjectsListResult};
    let p = dir.join(name);
    let e = |x: &dyn std::fmt::Display| format!("{}: {x}", p.display());
    let s = std::fs::read_to_string(&p).map_err(|x| e(&x))?;
    let mut v: serde_json::Value = serde_json::from_str(&s).map_err(|x| e(&x))?;
    edit(&mut v);
    let list: ObjectsListResult = serde_json::from_value(v["list"].clone()).map_err(|x| e(&x))?;
    let get: ObjectsGetResult = serde_json::from_value(v["get"].clone()).map_err(|x| e(&x))?;
    let mut m = Mirror::new(&list);
    m.snapshot(get);
    let model = m.model().map_err(|x| e(&x))?;
    let hist: Vec<(f64, String, Option<f64>, f64)> =
        serde_json::from_value(v["hist"].clone()).map_err(|x| e(&x))?;
    Ok(Capture {
        t_s: v["t_s"].as_f64().unwrap_or(0.0),
        model,
        hist,
    })
}

/// The file names of the stage 2 fixtures: odd ones among them (wide
/// characters, a bidi control, 255 bytes, a leading dash, spaces).
pub fn odd_files() -> Vec<(String, u64)> {
    vec![
        ("cube.gcode".into(), 291),
        ("orca-exclude-object.gcode".into(), 20_480),
        ("benchy_0.2mm_PLA_MK3S_1h32m.gcode".into(), 3_456_789),
        ("-rf --leading-dash.gcode".into(), 1024),
        ("名前の長いファイル_日本語.gcode".into(), 52_000),
        ("\u{202e}edoc.gcode-bidi".into(), 77),
        ("two  spaces  inside .gcode".into(), 4096),
        (format!("{}.gcode", "n".repeat(249)), 1_234_567_890),
    ]
}

/// The visible and hidden macros of the stage 2 fixtures.
pub fn fixture_macros() -> Vec<kiseki_api::MacroInfo> {
    use kiseki_api::{MacroInfo, MacroParamInfo};
    let p = |name: &str,
             ty: &str,
             default: Option<&str>,
             min: Option<&str>,
             max: Option<&str>,
             req: bool| {
        MacroParamInfo {
            name: name.into(),
            ty: ty.into(),
            default: default.map(Into::into),
            min: min.map(Into::into),
            max: max.map(Into::into),
            required: req,
            description: None,
        }
    };
    vec![
        MacroInfo {
            name: "PRINT_START".into(),
            description: "Heat, home and purge before a print".into(),
            visible: true,
            group: Some("print".into()),
            params: vec![
                p("BED", "number", Some("60"), Some("0"), Some("110"), false),
                p(
                    "HOTEND",
                    "number",
                    Some("210"),
                    Some("0"),
                    Some("260"),
                    true,
                ),
                p("MATERIAL", "string", Some("PLA"), None, None, false),
            ],
            plugin: None,
            during_job: false,
        },
        MacroInfo {
            name: "PRINT_END".into(),
            description: "Park, heaters off, motors off".into(),
            visible: true,
            group: Some("print".into()),
            params: vec![],
            plugin: None,
            during_job: false,
        },
        MacroInfo {
            name: "LOAD_FILAMENT".into(),
            description: "Heat and feed 100 mm of filament".into(),
            visible: true,
            group: Some("filament".into()),
            params: vec![p(
                "TEMP",
                "number",
                Some("220"),
                Some("180"),
                Some("260"),
                false,
            )],
            plugin: None,
            during_job: false,
        },
        MacroInfo {
            name: "PARK".into(),
            description: "Move to the back corner".into(),
            visible: true,
            group: None,
            params: vec![],
            plugin: None,
            during_job: false,
        },
        MacroInfo {
            name: "_PURGE_LINE".into(),
            description: "Used by PRINT_START".into(),
            visible: false,
            group: Some("print".into()),
            params: vec![],
            plugin: None,
            during_job: false,
        },
    ]
}

/// The plate of the stage 2 fixtures' job: three objects, the middle one
/// printing, the right one excluded.
pub fn fixture_plate(job: Option<String>) -> kiseki_api::JobObjectsResult {
    use kiseki_api::{BedRange, JobObjectsResult, ObjectState};
    let sq = |x: f64, y: f64, w: f64| vec![[x, y], [x + w, y], [x + w, y + w], [x, y + w]];
    let o = |name: &str, x: f64, y: f64, w: f64, ex: bool, cur: bool| ObjectState {
        name: name.into(),
        center: Some([x + w / 2.0, y + w / 2.0]),
        polygon: sq(x, y, w),
        excluded: ex,
        current: cur,
    };
    JobObjectsResult {
        job,
        objects: vec![
            o("left_cube.stl_id_0_copy_0", 40.0, 100.0, 30.0, false, false),
            o("middle.stl_id_1_copy_0", 100.0, 100.0, 30.0, false, true),
            o("right.stl_id_2_copy_0", 160.0, 100.0, 30.0, true, false),
        ],
        bed: BedRange {
            x: [0.0, 235.0],
            y: [0.0, 235.0],
        },
    }
}

/// The stage 2 additions to a capture's raw JSON: the file list (odd
/// names among them), a fan set by a rule, and while a job runs, its
/// three labelled objects.
pub(crate) fn stage2(v: &mut serde_json::Value, f: DashFixture) {
    use serde_json::json;
    let o = &mut v["get"]["objects"];
    let files: Vec<serde_json::Value> = odd_files()
        .into_iter()
        .map(|(n, s)| json!({"name": n, "size": s}))
        .collect();
    o["files"] = json!({"dir": "/var/lib/kiseki/gcodes", "files": files});
    o["fans.chamber"] = json!({"duty": 0.35, "forced": false, "heater": null,
        "rule": "chamber above 40 °C", "set_duty": 0.0});
    if matches!(
        f,
        DashFixture::Printing | DashFixture::Paused | DashFixture::Disconnected
    ) {
        o["job"]["object_count"] = json!(3);
        o["job"]["current_object"] = json!("middle.stl_id_1_copy_0");
        o["job"]["excluded_objects"] = json!(["right.stl_id_2_copy_0"]);
    }
    if let Some(l) = v["list"]["objects"].as_array_mut() {
        l.push(json!({"id": "fans.chamber", "kind": "fan"}));
    }
}

/// The Dashboard screen of a fixture at `now`.
pub fn dash(f: DashFixture, dir: &Path, theme: Theme, now: Instant) -> Result<Screen, String> {
    dash_with(f, dir, theme, now, &|_| {})
}

/// [`dash`] with the objects edited by `edit` (`v["get"]["objects"]`)
/// after the stage 2 edits.
pub fn dash_with(
    f: DashFixture,
    dir: &Path,
    theme: Theme,
    now: Instant,
    edit: &dyn Fn(&mut serde_json::Value),
) -> Result<Screen, String> {
    let c = capture_edit(dir, f.file(), |v| {
        stage2(v, f);
        edit(&mut v["get"]["objects"]);
    })?;
    let mut s = Screen::new("ender3-skr-mini-test-fixture", theme, Tab::Dashboard);
    s.daemon = Some("0.1.0".into());
    s.session = Session::Up;
    s.stop = StopView {
        link: true,
        ..StopView::default()
    };
    s.daemon_at = Some((c.t_s, now));
    // The history at its ages before `now`, a second apart.
    let mut by_age: std::collections::BTreeMap<u64, Vec<(String, Option<f64>, f64)>> =
        std::collections::BTreeMap::new();
    for (age, name, temp, target) in &c.hist {
        by_age
            .entry((age * 1000.0).round() as u64)
            .or_default()
            .push((name.clone(), *temp, *target));
    }
    for (age_ms, hs) in by_age.iter().rev() {
        if let Some(at) = now.checked_sub(Duration::from_millis(*age_ms)) {
            s.hist.push(at, hs);
        }
    }
    let log: &[(Kind, &str)] = match f {
        DashFixture::Idle => &[
            (
                Kind::Info,
                "connected to ender3-skr-mini-test-fixture (idle); `help` for commands, `quit` to leave",
            ),
            (Kind::Echo, "enable"),
            (Kind::Info, "→ hotend target 60 °C"),
            (Kind::Out, "hotend target 60 °C: done"),
        ],
        DashFixture::Printing | DashFixture::Disconnected => &[
            (Kind::Echo, "G28"),
            (Kind::Echo, "print cube.gcode"),
            (Kind::Out, "job cube.gcode started"),
            (
                Kind::Event(kiseki_api::Level::Info),
                "[info] job cube.gcode: layer 1",
            ),
        ],
        DashFixture::Paused => &[
            (Kind::Echo, "print cube.gcode"),
            (Kind::Out, "job cube.gcode started"),
            (Kind::Info, "→ pause the job"),
            (Kind::Out, "pause the job: done"),
        ],
        DashFixture::Halted => &[
            (
                Kind::Event(kiseki_api::Level::Error),
                "STOP sent (Ctrl-\\ twice)",
            ),
            (
                Kind::Event(kiseki_api::Level::Error),
                "[error] emergency stop requested",
            ),
            (Kind::Out, "STOP sent: halted"),
        ],
    };
    for (k, l) in log {
        s.model.push(*k, Some(c.t_s), l, 120);
    }
    s.model.doc = Some(c.model.state_doc(c.t_s));
    // What the reads beside the objects gave.
    let job = match c.model.get("job") {
        Some(kiseki_api::objects::Object::Job(j)) if j.object_count.unwrap_or(0) > 0 => {
            j.id.clone().map(|id| (id, j.object_count.unwrap_or(0)))
        }
        _ => None,
    };
    s.extra.macros = Some(Ok(fixture_macros()));
    if let Some(k) = job {
        s.extra.plate = Some(crate::panel::Plate {
            got: Ok(fixture_plate(Some(k.0.clone()))),
            key: k,
        });
    }
    s.objs = Some(c.model);
    s.state_fresh = true;
    if f == DashFixture::Disconnected {
        s.session =
            Session::Down("the connection to the daemon was lost: the daemon closed it".into());
        s.stop.link = false;
    }
    Ok(s)
}

/// Press `k` on panel `id` of the tab shown (focused first): what the
/// panel makes of it (`Effect::None` when it is not listed or off).
pub fn press(
    s: &mut Screen,
    id: crate::panel::PanelId,
    k: crate::panel::KeyId,
    now: Instant,
) -> crate::panel::Effect {
    use crate::panel::Effect;
    let cx = crate::shell::cx_parts(
        s.blocked(),
        s.live_doc().map(|d| d.summary),
        s.stale(),
        s.objs.as_ref(),
        &s.theme,
        now,
        &s.hist,
        &s.model,
        &s.extra,
    );
    let Some(b) = crate::shell::board_in(&mut s.dash, &mut s.others, s.tab) else {
        return Effect::None;
    };
    b.focus_on(id);
    match crate::dashboard::press(b, k, &cx) {
        crate::dashboard::Press::Acted(e) => *e,
        _ => Effect::None,
    }
}

/// The Dashboard's extra screens for reviewers (and their snapshot
/// tests): a zoomed panel, the question line, a number field with a
/// refused number, the `/` line with its completion popup, the key
/// reference. Each is (name, screen).
#[allow(clippy::redundant_closure)]
pub fn dash_variants(
    dir: &Path,
    theme: Theme,
    now: Instant,
) -> Result<Vec<(String, Screen)>, String> {
    use crate::panel::{Effect, KeyId, PanelId};
    let mut v = Vec::new();
    let press = |s: &mut Screen, id: PanelId, k: KeyId| -> Effect { press(s, id, k, now) };
    // The zoomed Temperatures panel, 30 minutes.
    let mut s = dash(DashFixture::Printing, dir, theme, now)?;
    s.dash.focus_on(PanelId::Temps);
    s.dash.zoom = true;
    v.push(("zoom-temps".to_string(), s));
    // The zoomed Job panel.
    let mut s = dash(DashFixture::Printing, dir, theme, now)?;
    s.dash.focus_on(PanelId::Job);
    s.dash.zoom = true;
    v.push(("zoom-job".to_string(), s));
    // Cancel asked.
    let mut s = dash(DashFixture::Printing, dir, theme, now)?;
    if let Effect::Ask(mut q) = press(&mut s, PanelId::Job, KeyId::Char('c')) {
        q.opened = now - Duration::from_millis(1800);
        s.question = Some(q);
    }
    v.push(("ask-cancel".to_string(), s));
    // A target typed wrong.
    let mut s = dash(DashFixture::Idle, dir, theme, now)?;
    if let Effect::Field(mut f) = press(&mut s, PanelId::Temps, KeyId::Char('t')) {
        for c in "21o".chars() {
            f.key(kiseki_cli::editor::Key::Char(c));
        }
        f.key(kiseki_cli::editor::Key::Enter);
        s.field = Some(f);
    }
    v.push(("field-refused".to_string(), s));
    // The `/` line with its popup.
    let mut s = dash(DashFixture::Halted, dir, theme, now)?;
    s.line_open = true;
    s.ed.set_line("he");
    let cx = s.cx(now);
    let cands: Vec<(String, String, Option<String>)> = ["heater", "help", "home"]
        .iter()
        .map(|w| {
            (
                w.to_string(),
                crate::app::about(w),
                crate::app::word_why(w, &cx),
            )
        })
        .collect();
    s.popup = Some(crate::shell::Popup { cands, sel: 0 });
    v.push(("line-popup".to_string(), s));
    // The key reference over the idle Dashboard, Toolhead focused.
    let mut s = dash(DashFixture::Idle, dir, theme, now)?;
    s.dash.focus_on(PanelId::Toolhead);
    s.help = true;
    v.push(("help".to_string(), s));
    Ok(v)
}

/// The stage 2 screens for reviewers (and their snapshot tests): the
/// Tune, Files and Machine tabs in the idle, printing and halted states,
/// and their open states (search, delete question, upload under way,
/// macro form, hidden macros, exclude question, Machine actions asked,
/// the fan field). Each is (name, screen).
pub fn stage2_variants(
    dir: &Path,
    theme: Theme,
    now: Instant,
) -> Result<Vec<(String, Screen)>, String> {
    use crate::panel::{Effect, KeyId, PanelId, UploadView};
    let mut v = Vec::new();
    let on = |f: DashFixture, t: Tab| -> Result<Screen, String> {
        let mut s = dash(f, dir, theme, now)?;
        s.tab = t;
        Ok(s)
    };
    let open = |s: &mut Screen, e: Effect| match e {
        Effect::Ask(q) => s.question = Some(q),
        Effect::Field(f) => s.field = Some(f),
        _ => {}
    };
    for f in [
        DashFixture::Idle,
        DashFixture::Printing,
        DashFixture::Halted,
    ] {
        for t in [Tab::Tune, Tab::Files, Tab::Machine] {
            v.push((
                format!("{}-{}", t.names().0.to_lowercase(), f.word()),
                on(f, t)?,
            ));
        }
    }
    // Files: a search typed, the list cut to it.
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    let e = press(&mut s, PanelId::Files, KeyId::Char('f'), now);
    open(&mut s, e);
    if let Some(f) = &mut s.field {
        f.paste("gcode-b");
    }
    if let Some(b) = s.board_mut()
        && let Some(p) = b.panel_mut(PanelId::Files)
    {
        p.live(&crate::field::FieldUse::Search, "gcode-b");
    }
    v.push(("files-search".into(), s));
    // Files: the delete question on the second file (sorted by name).
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    press(&mut s, PanelId::Files, KeyId::Down, now);
    let e = press(&mut s, PanelId::Files, KeyId::Char('d'), now);
    open(&mut s, e);
    v.push(("files-ask-delete".into(), s));
    // Files: an upload under way, the upload field before it.
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    s.extra.upload = Some(UploadView {
        name: "benchy_0.2mm_PLA.gcode".into(),
        sent: 1_300_000,
        total: 3_456_789,
        connecting: None,
    });
    v.push(("files-uploading".into(), s));
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    let e = press(&mut s, PanelId::Files, KeyId::Char('u'), now);
    open(&mut s, e);
    if let Some(f) = &mut s.field {
        f.paste("~/prints/calibration cube (0.2mm).gcode");
    }
    v.push(("files-upload-field".into(), s));
    // Files zoomed: the directory and what is not served.
    let mut s = on(DashFixture::Printing, Tab::Files)?;
    if let Some(b) = s.board_mut() {
        b.focus_on(PanelId::Files);
        b.zoom = true;
    }
    v.push(("files-zoom".into(), s));
    // Macros: the form of PRINT_START, the second row edited.
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    press(&mut s, PanelId::Macros, KeyId::Down, now);
    press(&mut s, PanelId::Macros, KeyId::Down, now);
    let e = press(&mut s, PanelId::Macros, KeyId::Enter, now);
    open(&mut s, e);
    if let Some(f) = &mut s.field {
        f.paste("65");
        f.key(kiseki_cli::editor::Key::Down);
        f.paste("215");
    }
    v.push(("macros-form".into(), s));
    // Macros zoomed: the hidden one too.
    let mut s = on(DashFixture::Idle, Tab::Files)?;
    if let Some(b) = s.board_mut() {
        b.focus_on(PanelId::Macros);
        b.zoom = true;
    }
    v.push(("macros-zoom".into(), s));
    // Objects: the exclude question on the first object (Tune tab), and
    // the Objects panel zoomed with its plate.
    let mut s = on(DashFixture::Printing, Tab::Tune)?;
    let e = press(&mut s, PanelId::Objects, KeyId::Char('x'), now);
    open(&mut s, e);
    v.push(("objects-ask-exclude".into(), s));
    let mut s = on(DashFixture::Printing, Tab::Tune)?;
    if let Some(b) = s.board_mut() {
        b.focus_on(PanelId::Objects);
        b.zoom = true;
    }
    v.push(("objects-zoom".into(), s));
    // Machine: recover asked (halted), release motors asked (idle).
    let mut s = on(DashFixture::Halted, Tab::Machine)?;
    let e = press(&mut s, PanelId::Machine, KeyId::Char('r'), now);
    open(&mut s, e);
    v.push(("machine-ask-recover".into(), s));
    let mut s = on(DashFixture::Idle, Tab::Machine)?;
    let e = press(&mut s, PanelId::Machine, KeyId::Char('m'), now);
    open(&mut s, e);
    v.push(("machine-ask-release".into(), s));
    // Fans: the value field of the part fan.
    let mut s = on(DashFixture::Idle, Tab::Machine)?;
    let e = press(&mut s, PanelId::Fans, KeyId::Char('e'), now);
    open(&mut s, e);
    if let Some(f) = &mut s.field {
        f.paste("40");
    }
    v.push(("fans-field".into(), s));
    Ok(v)
}

/// A bed mesh of `nx` x `ny` points over 220 x 220 mm, a gentle bowl with
/// a tilt (values in mm), as the `mesh` object's `mesh` holds it.
pub fn fixture_mesh(nx: usize, ny: usize) -> serde_json::Value {
    let z: Vec<Vec<f64>> = (0..ny)
        .map(|j| {
            (0..nx)
                .map(|i| {
                    let u = if nx > 1 {
                        i as f64 / (nx - 1) as f64
                    } else {
                        0.5
                    };
                    let w = if ny > 1 {
                        j as f64 / (ny - 1) as f64
                    } else {
                        0.5
                    };
                    let v = 0.08 * ((u - 0.5).powi(2) + (w - 0.45).powi(2)) * 4.0 - 0.05
                        + 0.04 * (u - 0.5)
                        + 0.02 * (u * 6.0).sin() * (w * 4.0).cos();
                    (v * 1000.0).round() / 1000.0
                })
                .collect()
        })
        .collect();
    let all: Vec<f64> = z.iter().flatten().copied().collect();
    let (lo, hi) = all
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(*v), b.max(*v))
        });
    let mean = all.iter().sum::<f64>() / all.len().max(1) as f64;
    serde_json::json!({
        "min": [10.0, 10.0], "max": [230.0, 230.0], "count": [nx, ny], "z": z,
        "reference": [120.0, 120.0], "shift": 0.012, "fade": [1.0, 10.0],
        "stats": {"min": lo, "max": hi, "range": hi - lo, "rms_from_plane": 0.021, "mean": mean},
        "active": true, "text": []
    })
}

/// A resonance result of axis `axis` measured at `t_s`: a strong
/// resonance near 52 Hz and a weaker one near 87 Hz; the three shapers,
/// MZV suggested.
pub fn fixture_resonance(axis: &str, t_s: f64) -> kiseki_api::ResonanceResult {
    let n = 130;
    let f: Vec<f64> = (0..n).map(|k| 5.0 + k as f64).collect();
    let peak = |x: f64, f0: f64, w: f64| 1.0 / (1.0 + ((x - f0) / w).powi(2));
    let g: Vec<f64> = f
        .iter()
        .map(|x| 0.05 + 0.9 * peak(*x, 52.0, 4.0) + 0.3 * peak(*x, 87.0, 6.0))
        .collect();
    let shaped = |k: f64| -> Vec<f64> {
        f.iter()
            .zip(&g)
            .map(|(x, g)| g * (1.0 - (1.0 - k) * peak(*x, 52.0, 18.0)).max(0.02) * k.max(0.15))
            .collect()
    };
    let cand = |s: &str, freq: f64, rem: f64, worst: f64, len: f64, cut: f64| {
        kiseki_api::ResonanceCandidate {
            shaper: s.into(),
            frequency: freq,
            damping: 0.08,
            remaining: rem,
            worst,
            passes: rem <= 0.1 && worst <= 0.1,
            length_ms: len,
            corner_cut_mm: cut,
            config_line: format!("{s} {freq}"),
        }
    };
    let check = kiseki_api::ResonanceCheckResult {
        axis: axis.into(),
        accel: "adxl".into(),
        device: "toolhead".into(),
        sample_rate: 3200,
        band: [5.0, 134.0],
        max_accel: 5000.0,
        accel_per_hz: None,
        glide_distance: None,
        glide_accel: None,
        peak_velocity: 80.0,
        travel: [-2.5, 2.5],
        start: 110.0,
        duration_s: 58.0,
        segment_rate: 400.0,
        segment_capacity: 2000.0,
        min_lobe_usteps: 4.0,
        stream_s: 70,
        chip_id: None,
    };
    kiseki_api::ResonanceResult {
        axis: axis.into(),
        t_s,
        check,
        modes: vec![kiseki_api::ResonanceMode {
            frequency: 52.3,
            damping: 0.07,
            peak_gain: 0.95,
            damping_unresolved: false,
            poorly_resolved: false,
        }],
        candidates: vec![
            cand("zv", 53.1, 0.081, 0.142, 9.4, 0.031),
            cand("mzv", 50.8, 0.016, 0.064, 14.7, 0.058),
            cand("zvd", 55.0, 0.009, 0.031, 18.2, 0.089),
        ],
        suggested: 1,
        flagged: false,
        unresolved: false,
        warning: None,
        tolerance: 0.05,
        config_text: String::new(),
        direction: [1.0, 0.0, 0.0],
        gain: 1.0,
        scale: 1.0,
        samples: 185_000,
        lost: 0,
        overflows: 0,
        alignment_ms: 0.4,
        by_magnitude: false,
        advice: None,
        plot: kiseki_api::ResonancePlot {
            frequency: f.clone(),
            gain: g.clone(),
            coherence: vec![0.95; n],
            used: vec![true; n],
            shaped: vec![shaped(0.4), shaped(0.12), shaped(0.08)],
        },
        output: Vec::new(),
    }
}

/// The objects of the Calibrate fixtures: a 9 x 9 mesh held, MZV in
/// force on X, the eddy probe calibrated (`session`: a session open).
pub fn stage3(o: &mut serde_json::Value, session: bool) {
    o["mesh"]["mesh"] = fixture_mesh(9, 9);
    o["shaper"]["x"] = serde_json::json!({"type": "mzv", "frequency": 50.8, "damping": 0.08});
    o["toolhead"]["homed"] = serde_json::json!({"x": true, "y": true, "z": true});
    if session {
        o["calibration.eddy"]["session"] =
            serde_json::json!({"id": 7, "started_by": 1, "step": "open"});
        o["calibration.eddy"]["last_reading"] = serde_json::json!({
            "freq_hz": 3_041_220.5, "std_hz": 2.1, "samples": 100, "errors": 0, "far": 0,
            "at": "height", "height_mm": 2.214, "text": "2.214 mm (3041220.5 Hz ± 2.1)"});
    }
}

/// The eddy probe with a `tap` block: Z homed by tap, a correction in force,
/// a point probed by tap, the sensitivity measured, a live Z offset.
pub fn tapped(o: &mut serde_json::Value) {
    o["calibration.eddy"]["correction"] =
        serde_json::json!({"at_mm": 2.0, "offset_mm": -0.084, "scale": 1.031});
    o["calibration.eddy"]["tap"] = serde_json::json!({
        "sensitivity_hz": 800.0, "adjust_mm": -0.02,
        "homed": {"x": 117.5, "y": 110.0, "z": 0.012, "spread": 0.006,
                  "samples": 3, "taps": 4, "pressed": 0.11},
        "measured": {"lowest_hz": 390.0, "highest_hz": 980.0, "recommended_hz": 730.0,
                     "press_mm": 0.041, "press_max_mm": 0.058, "touches": 6, "above_bed": 9}});
    o["gcode_offset"]["z"] = 0.05.into();
    o["probes.eddy"]["last"] = serde_json::json!({
        "x": 60.0, "y": 60.0, "z": 0.031, "spread": 0.004, "samples": 3, "method": "tap"});
}

/// A PID calibration of the hotend as `heater.last` gives it; `saved`: in
/// the saved data, else refused by it.
pub fn fixture_heat(saved: bool) -> kiseki_api::HeaterLastResult {
    let g = |kp, ki, kd| kiseki_api::HeaterPidGains { kp, ki, kd };
    kiseki_api::HeaterLastResult {
        heaters: vec![kiseki_api::HeaterLast {
            heater: "hotend".into(),
            result: Some(kiseki_api::HeaterCalibrateResult {
                heater: "hotend".into(),
                model: None,
                rms: None,
                pid: Some(kiseki_api::HeaterPid {
                    gains: g(0.1673, 0.006861, 0.294),
                    ziegler_nichols: g(0.2208, 0.039847, 0.306),
                    period: 11.1,
                    swing: 3.5,
                }),
                seconds: 134.0,
                samples: None,
                config_text: "control \"pid\" { kp 0.1673; ki 0.006861; kd 0.294; }".into(),
                saved: saved.then(|| "/etc/kiseki/ender3.saved-data.kdl".into()),
                not_saved: (!saved).then(|| {
                    "cannot write /etc/kiseki/ender3.saved-data.kdl: Permission denied".into()
                }),
                output: Vec::new(),
            }),
            error: None,
            gains: saved.then_some(kiseki_api::HeaterGains::Standard),
            cleared: false,
        }],
    }
}

/// The daemon's answer to `LOAD_CELL_READ`, its mean `mean`: one output
/// string with every line in it.
pub fn fixture_cell(mean: f64) -> serde_json::Value {
    let text = [
        "load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 0 failed, 0 dropped".into(),
        "interval of good readings: mean 12.501 ms, 80.0 readings/s, min 12.002 ms, max 13.001 ms"
            .into(),
        format!("raw: mean {mean:.1}, std dev 177.9, min -200300, max -199706, spread 594 counts"),
        "drift: +12.4 counts/min".into(),
    ]
    .join("\n");
    serde_json::json!({ "output": [text] })
}

/// The Calibrate tab's screens for reviewers (and their tests): each tool
/// idle, empty and during a print, the questions and the target field, a
/// heater calibration running (in its tool, behind another tool and as the
/// shell's line on the Dashboard), its result saved and not saved, one
/// halted, the eddy session open and its result, the load cell's readings.
pub fn stage3_variants(
    dir: &Path,
    theme: Theme,
    now: Instant,
) -> Result<Vec<(String, Screen)>, String> {
    use crate::oper::{Long, OpEnd, start};
    use crate::panel::{Effect, KeyId, PanelId};
    let mut v = Vec::new();
    let on = |f: DashFixture, session: bool| -> Result<Screen, String> {
        let mut s = dash_with(f, dir, theme, now, &|o| stage3(o, session))?;
        s.tab = Tab::Calibrate;
        s.extra.resonance = Some(Ok(kiseki_api::ResonanceLastResult {
            x: kiseki_api::ResonanceAxisLast {
                result: Some(fixture_resonance("x", 734.0)),
                error: None,
                response: None,
                samples: 0,
                cleared: false,
            },
            ..Default::default()
        }));
        crate::app::sync_for_dump(&mut s, now);
        Ok(s)
    };
    let open = |s: &mut Screen, e: Effect| match e {
        Effect::Ask(q) => s.question = Some(q),
        Effect::Field(f) => s.field = Some(f),
        _ => {}
    };
    v.push(("calibrate-idle".into(), on(DashFixture::Idle, false)?));
    let mut s = dash(DashFixture::Idle, dir, theme, now)?;
    s.tab = Tab::Calibrate;
    s.extra.resonance = Some(Ok(kiseki_api::ResonanceLastResult::default()));
    crate::app::sync_for_dump(&mut s, now);
    v.push(("calibrate-empty".into(), s));
    v.push((
        "calibrate-printing".into(),
        on(DashFixture::Printing, false)?,
    ));
    let show = |s: &mut Screen, id: PanelId| {
        if let Some(b) = s.board_mut() {
            b.focus_on(id);
        }
    };
    for (id, name, session) in [
        (PanelId::Mesh, "mesh", false),
        (PanelId::Shaper, "shaper", false),
        (PanelId::Probe, "eddy", false),
        (PanelId::Probe, "eddy-lowering", true),
    ] {
        let mut s = on(DashFixture::Idle, session)?;
        show(&mut s, id);
        v.push((name.into(), s));
    }
    let mut s = on(DashFixture::Idle, false)?;
    show(&mut s, PanelId::Mesh);
    press(&mut s, PanelId::Mesh, KeyId::Char('b'), now);
    v.push(("mesh-points".into(), s));
    let mut s = on(DashFixture::Idle, false)?;
    let e = press(&mut s, PanelId::Mesh, KeyId::Char('m'), now);
    open(&mut s, e);
    v.push(("mesh-ask-measure".into(), s));
    let mut s = on(DashFixture::Idle, false)?;
    let e = press(&mut s, PanelId::Shaper, KeyId::Char('r'), now);
    open(&mut s, e);
    v.push(("shaper-ask-measure".into(), s));
    let mut s = on(DashFixture::Idle, true)?;
    let e = press(&mut s, PanelId::Probe, KeyId::Char('s'), now);
    open(&mut s, e);
    v.push(("eddy-ask-accept".into(), s));
    let mut s = dash_with(DashFixture::Idle, dir, theme, now, &|o| {
        stage3(o, false);
        o["toolhead"]["homed"]["z"] = false.into();
        o["calibration.eddy"]["last_result"] = serde_json::json!({
            "ok": true, "t_s": 700.0,
            "message": "51 points, 0.0 to 5.0 mm, RMS 0.0009 mm, saved to /etc/kiseki/ender3.saved-data.kdl"});
    })?;
    s.tab = Tab::Calibrate;
    crate::app::sync_for_dump(&mut s, now);
    show(&mut s, PanelId::Probe);
    v.push(("eddy-result".into(), s));
    let tap = || -> Result<Screen, String> {
        let mut s = dash_with(DashFixture::Idle, dir, theme, now, &|o| {
            stage3(o, false);
            tapped(o);
        })?;
        s.tab = Tab::Calibrate;
        crate::app::sync_for_dump(&mut s, now);
        show(&mut s, PanelId::Probe);
        Ok(s)
    };
    v.push(("eddy-tap".into(), tap()?));
    let mut s = tap()?;
    let e = press(&mut s, PanelId::Probe, KeyId::Char('m'), now);
    open(&mut s, e);
    v.push(("eddy-ask-sensitivity".into(), s));
    let cell = |homed: bool| -> Result<Screen, String> {
        let mut s = dash_with(DashFixture::Idle, dir, theme, now, &|o| {
            stage3(o, false);
            o["toolhead"]["homed"] = serde_json::json!({"x": homed, "y": homed, "z": homed});
            o["probes.nozzle"] = serde_json::json!({"kind": "load_cell"});
        })?;
        s.tab = Tab::Calibrate;
        crate::app::sync_for_dump(&mut s, now);
        show(&mut s, PanelId::LoadCell);
        Ok(s)
    };
    v.push(("load-cell".into(), cell(false)?));
    let mut s = cell(false)?;
    for mean in [-200_025.3, -198_410.7] {
        let l = Long {
            panel: PanelId::LoadCell,
            what: "read the load cell".into(),
            name: Some(crate::oper::CELL_READ),
            heater: None,
        };
        let mut o = start(&l, Some(98), now - Duration::from_secs(12));
        o.finish(now, OpEnd::Done(crate::oper::output(&fixture_cell(mean))));
        s.extra.op = Some(o);
        crate::app::sync_for_dump(&mut s, now);
    }
    v.push(("load-cell-read".into(), s));
    let mut s = on(DashFixture::Idle, false)?;
    let e = press(&mut s, PanelId::Models, KeyId::Char('t'), now);
    open(&mut s, e);
    if let Some(f) = &mut s.field {
        f.origin = Some(KeyId::Char('t'));
        f.paste("210");
    }
    v.push(("heaters-field".into(), s));
    for (saved, name) in [(true, "heaters-result"), (false, "heaters-not-saved")] {
        let mut s = dash_with(DashFixture::Idle, dir, theme, now, &|o| {
            stage3(o, false);
            o["heaters.hotend"]["target"] = 0.0.into();
            if saved {
                o["heaters.hotend"]["control"] = "pid".into();
            }
        })?;
        s.tab = Tab::Calibrate;
        s.extra.heat_last = Some(Ok(fixture_heat(saved)));
        crate::app::sync_for_dump(&mut s, now);
        show(&mut s, PanelId::Models);
        press(&mut s, PanelId::Models, KeyId::Char('p'), now);
        v.push((name.into(), s));
    }
    // A heater calibration running, with its progress lines.
    let running = |s: &mut Screen| {
        let l = Long {
            panel: PanelId::Models,
            what: "calibrate hotend at 210 °C".into(),
            name: Some("heater-calibrate"),
            heater: Some(("hotend".into(), 210.0)),
        };
        let mut o = start(&l, Some(99), now - Duration::from_secs(143));
        o.method = Some("heater.calibrate");
        for t in [
            "heater-calibrate: heating hotend to 210 °C",
            "heater-calibrate: 120.4 °C, 1.9 °C/s",
            "heater-calibrate: 208.7 °C: holding",
            "heater-calibrate: hold 40 s of 120",
        ] {
            o.push(t);
        }
        o.seen_running = true;
        s.extra.op = Some(o);
    };
    let mut s = on(DashFixture::Idle, false)?;
    running(&mut s);
    if let Some(b) = s.board_mut() {
        b.focus_on(PanelId::Models);
    }
    v.push(("heaters-calibrating".into(), s));
    let mut s = on(DashFixture::Idle, false)?;
    running(&mut s);
    show(&mut s, PanelId::Mesh);
    v.push(("calibrate-other-tool".into(), s));
    let mut s = on(DashFixture::Idle, false)?;
    running(&mut s);
    s.tab = Tab::Dashboard;
    v.push(("dashboard-op-line".into(), s));
    let mut s = on(DashFixture::Halted, false)?;
    running(&mut s);
    if let Some(o) = &mut s.extra.op {
        o.halt("emergency stop requested");
        o.finish(
            now - Duration::from_secs(2),
            OpEnd::Failed {
                code: kiseki_api::ErrorCode::Fault,
                why: "fault: machine faulted: emergency stop requested".into(),
            },
        );
    }
    if let Some(b) = s.board_mut() {
        b.focus_on(PanelId::Models);
    }
    v.push(("heaters-halted".into(), s));
    Ok(v)
}

/// The Monitor tab (stage 4) over the recorded stream of a simulated
/// print (`kiseki-monitor`'s sample): live, each panel zoomed, paused
/// with the cursor, stale, connecting, refused, no monitor configured.
pub fn stage4_variants(
    dir: &Path,
    theme: Theme,
    now: Instant,
) -> Result<Vec<(String, Screen)>, String> {
    use crate::feed::Link;
    use crate::monitor::MonAct;
    let rec = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../kiseki-monitor/testdata/trident-sim-print.jsonl.gz");
    let records = kiseki_monitor::recording::read_recording(&rec)
        .map_err(|e| format!("{}: {e}", rec.display()))?;
    let base = |link: Link, fed: bool, url: bool| -> Result<Screen, String> {
        let mut s = dash(DashFixture::Printing, dir, theme, now)?;
        s.tab = Tab::Monitor;
        let m = &mut s.extra.mon;
        m.url = url.then(|| "ws://127.0.0.1:8780/monitor/ws".to_string());
        if fed {
            // The hello, then the rest as live records.
            for (i, r) in records.iter().enumerate() {
                m.push(r.clone(), std::sync::Arc::from(r.to_line().as_str()), now);
                if i == 0 {
                    let end = kiseki_telemetry::Record::BacklogEnd;
                    m.push(
                        end.clone(),
                        std::sync::Arc::from(end.to_line().as_str()),
                        now,
                    );
                }
            }
        }
        m.link = link;
        // The session's printer is the feed's (the fixture's top bar is
        // another printer's).
        if let Some(h) = &m.hist.hello {
            s.model.printer = h.printer.clone();
        }
        Ok(s)
    };
    let live = || base(Link::Live { since: now }, true, true);
    let mut v = Vec::new();
    v.push(("monitor-live".into(), live()?));
    // The feed is another printer than the session's: said on every
    // panel, with what the stop acts on.
    let mut s = live()?;
    s.model.printer = "ender3-skr-mini".into();
    v.push(("monitor-other-printer".into(), s));
    // A recording (`ks-printer replay`): never "live".
    let mut s = live()?;
    s.extra.mon.status = Some(kiseki_monitor::feed::MonitorStatus {
        mode: "replay".into(),
        status: "playing".into(),
        ..Default::default()
    });
    v.push(("monitor-recording".into(), s));
    // Another computer's feed with a token: said in the tab strip.
    let mut s = live()?;
    s.extra.mon.url = Some("ws://10.0.0.2:8780/monitor/ws".into());
    s.extra.mon.cred = crate::monitor::Cred::Given;
    v.push(("monitor-remote".into(), s));
    // A reconnect whose backlog does not continue the history held.
    let mut s = live()?;
    s.extra.mon.reset_note = Some(
        "feed reconnected: the feed's sequence went back, so the history held was cleared (it \
         may have been another run)"
            .into(),
    );
    if let Some(b) = s.board_mut() {
        b.focus = 5;
    }
    v.push(("monitor-reconnected".into(), s));
    v.push((
        "monitor-waiting".into(),
        base(Link::Live { since: now }, false, true)?,
    ));
    for (i, name) in ["queue", "speed", "segments", "heaters", "links", "events"]
        .iter()
        .enumerate()
    {
        let mut s = live()?;
        if let Some(b) = s.board_mut() {
            b.focus = i;
            b.zoom = true;
        }
        v.push((format!("monitor-zoom-{name}"), s));
    }
    let mut s = live()?;
    s.extra.mon.act(MonAct::Wider);
    for _ in 0..12 {
        s.extra.mon.act(MonAct::Back);
    }
    v.push(("monitor-paused-cursor".into(), s));
    // Stale: the last record 7 s ago, the feed reconnecting.
    let mut s = base(
        Link::Retrying {
            why: "127.0.0.1:8780: Connection refused (os error 111)".into(),
            next: now + Duration::from_secs(2),
        },
        true,
        true,
    )?;
    s.extra.mon.last_rx = now.checked_sub(Duration::from_secs(7));
    v.push(("monitor-stale".into(), s));
    v.push((
        "monitor-connecting".into(),
        base(
            Link::Retrying {
                why: "127.0.0.1:8780: Connection refused (os error 111)".into(),
                next: now + Duration::from_secs(4),
            },
            false,
            true,
        )?,
    ));
    v.push((
        "monitor-refused".into(),
        base(
            Link::Refused {
                why: "401: the daemon refused the token or password: start ks-tui with \
                      --token-file FILE (or KISEKI_TOKEN)"
                    .into(),
                next: now + Duration::from_secs(28),
            },
            false,
            true,
        )?,
    ));
    v.push((
        "monitor-not-configured".into(),
        base(Link::Connecting, false, false)?,
    ));
    Ok(v)
}
