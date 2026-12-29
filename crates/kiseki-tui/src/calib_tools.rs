// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Three tools of the Calibrate tab ([`crate::calib`] has the others and
//! what they share): Heaters (the heater, its method, the target, the
//! result saved), Eddy probe (the session: home, start, lower the nozzle
//! with the arrows, the calibration moves, home Z) and Load cell (read it,
//! home, measure its delay, home Z again).

use crate::ask::{Question, Target};
use crate::calib::{
    HOME_TAP, abort_effect, abort_hint, busy_why, draw_op, home, home_hint, homed_why, lift,
    lift_hint, op_of, press_lines, start_why, steps, unhomed, why, words, z_text,
};
use crate::field::{Field, FieldUse};
use crate::numbers::{self, Empty, NumSpec, TARGET_MAX_UNKNOWN};
use crate::oper::{
    CELL_DELAY, CELL_DELAY_LINE, CELL_READ, CELL_READ_LINE, Op, OpEnd, TAP_HOME_LINE,
};
use crate::panel::{
    Cx, Effect, KeyHint, KeyId, Panel, PanelId, Pick, Req, View, clean, fit, num, pad, strong,
};
use crate::theme;
use kiseki_api::objects::Object;
use kiseki_api::{
    Call, EddyAcceptParams, ForceMoveParams, GcodeRunParams, HeaterApplyParams,
    HeaterCalibrateMethod, HeaterCalibrateParams, HeaterCalibrateResult, HeaterGains, HeaterLast,
    HeaterPidGains,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

/// A row of a label and its value.
fn row(cx: &Cx, w: usize, l: &str, v: &str, st: Style) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{l:<12}"), cx.th.fg(theme::TEXT_3)),
        Span::styled(fit(v, w.saturating_sub(12)), st),
    ])
}

fn put(buf: &mut Buffer, area: Rect, v: Vec<Line<'static>>) {
    Paragraph::new(v).render(area, buf);
}

// ----------------------------------------------------------- Eddy probe

/// The distances one press moves the nozzle, mm. The largest is for a
/// session that starts well above the bed.
pub const NUDGES: [f64; 5] = [0.01, 0.05, 0.10, 0.25, 1.0];

/// The step a session starts with (its index in [`NUDGES`]).
const NUDGE_FIRST: usize = 3;

/// Eddy probe: its calibration session.
#[derive(Debug)]
pub struct ProbePanel {
    /// The step picked, an index into [`NUDGES`].
    pub nudge: usize,
    /// The session it was picked in: a new one starts at the first step.
    session: Option<u64>,
}

impl Default for ProbePanel {
    fn default() -> ProbePanel {
        ProbePanel {
            nudge: NUDGE_FIRST,
            session: None,
        }
    }
}

impl ProbePanel {
    fn base_why(cx: &Cx) -> Option<String> {
        let Some(e) = cx.eddy() else {
            return Some("No eddy probe in this config".into());
        };
        e.problem
            .as_ref()
            .map(|p| format!("The eddy probe is not working: {}", clean(p)))
    }

    /// The step, from the daemon's state.
    fn at(cx: &Cx) -> usize {
        let e = cx.eddy();
        let session = e.and_then(|e| e.session.as_ref());
        if cx.tool_running() == Some(PanelId::Probe) || session.is_some_and(|s| s.step != "open") {
            3
        } else if session.is_some() {
            2
        } else if e.is_some_and(|e| e.last_result.as_ref().is_some_and(|r| r.ok)) {
            4
        } else if unhomed(cx, 2).is_none_or(|u| !u.is_empty()) {
            0
        } else {
            1
        }
    }

    /// What `h` homes now: X and Y first, then Z with a calibrated probe.
    fn homes(cx: &Cx) -> Option<(&'static [&'static str], &'static str)> {
        let e = cx.eddy()?;
        if e.session.is_some() {
            return None;
        }
        if unhomed(cx, 2).is_some_and(|u| !u.is_empty()) {
            Some((&["x", "y"], "home X and Y"))
        } else if e.calibrated.is_some() && unhomed(cx, 3).is_some_and(|u| !u.is_empty()) {
            Some((&["z"], "home Z"))
        } else {
            None
        }
    }

    /// The probe's tap, shown while no calibration session is open (`None`
    /// without a `tap` block).
    fn tap<'a>(cx: &'a Cx) -> Option<&'a kiseki_api::EddyTap> {
        cx.eddy()
            .filter(|e| e.session.is_none())
            .and_then(|e| e.tap.as_ref())
    }

    /// The tap's rows: the last homing by tap, the correction, the last
    /// probed point, the settings with the live offset, the measurement.
    fn tap_rows(cx: &Cx, w: usize) -> Vec<Line<'static>> {
        let Some(t) = Self::tap(cx) else {
            return Vec::new();
        };
        let plain = cx.th.fg(theme::TEXT_2);
        let n = |v: f64, d: usize| num(Some(v), d);
        let mut v = vec![row(
            cx,
            w,
            "last homing",
            &t.homed.as_ref().map_or("none by tap yet".into(), |h| {
                let of = format!(
                    "bed {} mm from the old Z 0, spread {} mm",
                    n(h.z, 3),
                    n(h.spread, 3)
                );
                // The result stays when Z is lost.
                if cx.toolhead().is_some_and(|t| t.homed.z) {
                    format!("{of}, {} of {} taps", h.samples, h.taps)
                } else {
                    format!("Z not homed; {of}")
                }
            }),
            plain,
        )];
        v.push(row(
            cx,
            w,
            "correction",
            &cx.eddy()
                .and_then(|e| e.correction.as_ref())
                .map_or("none in force".into(), |c| {
                    format!(
                        "in force: offset {} mm, scale {}",
                        n(c.offset_mm, 3),
                        n(c.scale, 3)
                    )
                }),
            plain,
        ));
        let last = cx.eddy().and_then(|e| match cx.m?.get(e.probe.as_ref()?)? {
            Object::Probe(p) => p.last.as_ref(),
            _ => None,
        });
        if let Some(l) = last {
            v.push(row(
                cx,
                w,
                "last probe",
                &format!(
                    "bed Z {} mm, spread {} mm, {} readings, by {}",
                    n(l.z, 3),
                    n(l.spread, 3),
                    l.samples,
                    clean(&l.method)
                ),
                plain,
            ));
        }
        let live = cx.m.and_then(|m| m.gcode_offset()).map(|o| o.z);
        v.push(row(
            cx,
            w,
            "tap",
            &format!(
                "sensitivity {} Hz, adjust {} mm, live Z offset {} mm",
                n(t.sensitivity_hz, 0),
                n(t.adjust_mm, 3),
                num(live, 3)
            ),
            plain,
        ));
        if let Some(f) = &t.measured {
            v.push(row(
                cx,
                w,
                "measured",
                &format!(
                    "{} to {} Hz, use {} Hz, press {} mm (at most {})",
                    n(f.lowest_hz, 0),
                    n(f.highest_hz, 0),
                    n(f.recommended_hz, 0),
                    n(f.press_mm, 3),
                    n(f.press_max_mm, 3)
                ),
                plain,
            ));
        }
        v
    }

    /// The tap's keys.
    fn tap_keys(cx: &Cx) -> Vec<KeyHint> {
        let Some(t) = Self::tap(cx) else {
            return Vec::new();
        };
        let why = Self::base_why(cx).or_else(|| start_why(cx));
        let homed = |n, what: &str| why.clone().or_else(|| homed_why(cx, n, what));
        let mut v = vec![
            KeyHint::one('t', "home Z by tap…", homed(2, "a tap")),
            KeyHint::one('m', "measure sensitivity…", homed(3, "the measurement")),
        ];
        if let Some(f) = &t.measured {
            let hz = num(Some(f.recommended_hz), 0);
            v.push(KeyHint::one('a', format!("use {hz} Hz…"), why.clone()));
        }
        v.push(KeyHint::one('o', "save Z offset…", why));
        v
    }

    /// The question of one of [`ProbePanel::tap_keys`].
    fn tap_ask(cx: &Cx, key: char) -> Effect {
        let Some(t) = Self::tap(cx) else {
            return Effect::None;
        };
        let live = cx.m.and_then(|m| m.gcode_offset()).map(|o| o.z);
        let (text, yes, call, what, target) = match (key, &t.measured) {
            ('t', _) => (
                z_text(
                    cx,
                    PanelId::Probe,
                    "Home Z by tap? The nozzle touches the bed several times: both must be clean.",
                ),
                "home",
                Call::GcodeRun(GcodeRunParams {
                    line: TAP_HOME_LINE.into(),
                }),
                HOME_TAP,
                Target::Machine,
            ),
            ('m', _) => (
                z_text(
                    cx,
                    PanelId::Probe,
                    "Measure the tap's sensitivity? The nozzle touches the bed again and again for about two minutes: both must be clean. Nothing is saved.",
                ),
                "measure",
                Call::EddySensitivity,
                "measure the tap's sensitivity",
                Target::Machine,
            ),
            ('a', Some(f)) => (
                format!(
                    "Use a sensitivity of {} Hz from the next tap on (now {} Hz)? It is saved.",
                    num(Some(f.recommended_hz), 0),
                    num(Some(t.sensitivity_hz), 0)
                ),
                "use it",
                Call::EddySensitivityApply,
                "save the tap's sensitivity",
                Target::Sensitivity(f.recommended_hz.to_bits()),
            ),
            ('o', _) => (
                format!(
                    "Add the live Z offset, {} mm, to the tap's adjust and set it to 0? It is saved. Nothing moves.",
                    num(live, 3)
                ),
                "save",
                Call::EddyOffsetApply,
                "save the Z offset",
                live.map_or(Target::Machine, |z| Target::ZOffset(z.to_bits())),
            ),
            _ => return Effect::None,
        };
        Effect::Ask(Question {
            panel: PanelId::Probe,
            key,
            text,
            yes: yes.into(),
            no: "keep".into(),
            call: Req::Call(call),
            what: what.into(),
            target,
            opened: cx.now,
        })
    }

    fn mm(&self) -> f64 {
        NUDGES.get(self.nudge).copied().unwrap_or(NUDGES[0])
    }
}

impl Panel for ProbePanel {
    fn id(&self) -> PanelId {
        PanelId::Probe
    }
    fn title(&self) -> &'static str {
        "Eddy probe"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[
            "calibration.eddy",
            "gcode_offset",
            "probes.",
            "toolhead",
            "daemon",
            "capabilities",
        ]
    }
    fn rows(&self, cx: &Cx) -> u16 {
        if Self::tap(cx).is_some() { 17 } else { 12 }
    }
    fn shown(&self, cx: &Cx) -> bool {
        cx.m.is_none() || cx.eddy().is_some() || op_of(cx, PanelId::Probe).is_some_and(Op::running)
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let area = draw_op(buf, area, cx, PanelId::Probe, view);
        let w = area.width as usize;
        let at = Self::at(cx);
        let mut v = steps(
            th,
            w,
            &[
                "Home X and Y",
                "Start",
                "Lower the nozzle",
                "Calibration moves",
                "Home Z",
            ],
            at,
            &[],
        );
        v.extend(press_lines(cx, w));
        v.push(Line::raw(""));
        let Some(e) = cx.eddy() else {
            v.extend(words(
                "No eddy probe in this config.",
                w,
                th.fg(theme::TEXT_2),
            ));
            return put(buf, area, v);
        };
        let hint = match at {
            0 => "Heat the bed to the temperature you print at, then h homes X and Y.",
            1 => {
                "Heat the bed to the temperature you print at. e starts: the toolhead moves so that the probe's coil is over the bed."
            }
            2 => {
                "Put a sheet of paper under the nozzle. ↓ lowers the nozzle one step per press, ←→ picks the step; take small steps near the bed. When the paper just drags, s takes this height as Z = 0."
            }
            3 => "The nozzle moves up from the bed while the probe is read. Nothing to do.",
            _ if Self::homes(cx).is_some() => "The calibration is saved. h homes with it.",
            _ => "Done. e starts another calibration.",
        };
        v.extend(words(hint, w, th.fg(theme::TEXT)));
        v.push(Line::raw(""));
        if at == 2 {
            let mut l = vec![Span::styled(
                format!("{:<12}", "step, mm"),
                th.fg(theme::TEXT_3),
            )];
            for (i, n) in NUDGES.iter().enumerate() {
                l.push(if i == self.nudge {
                    Span::styled(format!("[{n:.2}]"), strong(th))
                } else {
                    Span::styled(format!(" {n:.2} "), th.fg(theme::TEXT_2))
                });
            }
            v.push(Line::from(l));
        }
        if let (Some(_), Some(sw)) = (&e.session, &e.sweep) {
            v.push(row(
                cx,
                w,
                "point",
                &format!(
                    "{} of {} at Z {} mm",
                    sw.index,
                    sw.total,
                    num(Some(sw.z), 3)
                ),
                th.fg(theme::ACCENT),
            ));
        }
        if let Some(r) = e.last_reading.as_ref().filter(|_| at == 2) {
            v.push(row(cx, w, "reading", &clean(&r.text), th.fg(theme::TEXT_2)));
        }
        if let Some(p) = &e.problem {
            v.push(row(cx, w, "problem", &clean(p), th.fg(theme::FAULT)));
        }
        v.push(match (&e.calibrated, &e.uncalibrated) {
            (Some(c), _) => row(
                cx,
                w,
                "calibration",
                &format!(
                    "{} points, {}–{} mm, RMS {} mm",
                    c.points,
                    num(Some(c.range_mm[0]), 1),
                    num(Some(c.range_mm[1]), 1),
                    num(Some(c.rms_mm), 4)
                ),
                th.fg(theme::OK),
            ),
            (None, Some(u)) => row(
                cx,
                w,
                "calibration",
                &format!("none: {}", clean(u)),
                th.fg(theme::WARN),
            ),
            (None, None) => row(cx, w, "calibration", "—", th.dim()),
        });
        v.extend(Self::tap_rows(cx, w));
        // A failure is said once: by the operation's rows while they show it.
        let said = op_of(cx, PanelId::Probe).is_some_and(|o| !o.running());
        let failed = e.last_result.as_ref().is_some_and(|r| !r.ok);
        if let Some(r) = e.last_result.as_ref().filter(|r| r.ok || !said) {
            let st = th.fg(if r.ok { theme::OK } else { theme::WARN });
            v.extend(words(&format!("last result: {}", clean(&r.message)), w, st));
        }
        if let Some(c) = e.closed.as_ref().filter(|_| !failed) {
            v.extend(words(
                &format!("the last session closed: {}", clean(c)),
                w,
                th.fg(theme::TEXT_3),
            ));
        }
        put(buf, area, v);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let base = Self::base_why(cx);
        let session = cx.eddy().and_then(|e| e.session.as_ref());
        let mut v: Vec<KeyHint> = lift_hint(cx).into_iter().collect();
        if let Some(s) = session {
            if s.step == "open" {
                let w = base.clone().or_else(|| start_why(cx));
                v.push(KeyHint::many(
                    &[KeyId::Down],
                    "↓",
                    format!("down {:.2}", self.mm()),
                    w.clone(),
                ));
                v.push(KeyHint::many(
                    &[KeyId::Up],
                    "↑",
                    format!("up {:.2}", self.mm()),
                    w.clone(),
                ));
                v.push(KeyHint::many(
                    &[KeyId::Left, KeyId::Right],
                    "←→",
                    "step",
                    None,
                ));
                v.push(KeyHint::one('s', "set Z = 0 here…", w));
            }
        } else {
            if let Some((_, l)) = Self::homes(cx) {
                v.push(home_hint(cx, l));
            }
            v.push(KeyHint::one(
                'e',
                "start…",
                cx.cap_why("eddy_calibration")
                    .or(base)
                    .or_else(|| start_why(cx))
                    .or_else(|| homed_why(cx, 2, "the calibration")),
            ));
            v.extend(Self::tap_keys(cx));
        }
        match (abort_hint(cx, PanelId::Probe), session) {
            (Some(h), _) => v.push(h),
            (None, Some(s)) => v.push(KeyHint::one(
                'd',
                "end the session",
                (s.step != "open")
                    .then(|| "The calibration moves run: machine abort stops them".to_string()),
            )),
            (None, None) => {}
        }
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Up | KeyId::Down | KeyId::Char('x' | 'd' | 'h'))
    }

    fn held_alt(&self, _key: KeyId) -> &'static str {
        // A larger step is the wrong advice near the bed.
        ""
    }

    fn held_mm(&self, key: KeyId) -> Option<f64> {
        matches!(key, KeyId::Up | KeyId::Down).then(|| self.mm())
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        let now = cx.eddy().and_then(|e| e.session.as_ref()).map(|s| s.id);
        if now.is_some() && now != self.session {
            self.nudge = NUDGE_FIRST;
            self.session = now;
        }
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Up | KeyId::Down => {
                let d = if key == KeyId::Up { 1.0 } else { -1.0 };
                Effect::Send {
                    call: Call::MachineForceMove(ForceMoveParams {
                        z: Some(d * self.mm()),
                        ..Default::default()
                    }),
                    what: format!("move Z {:+.2} mm", d * self.mm()),
                }
            }
            KeyId::Left => {
                self.nudge = self.nudge.saturating_sub(1);
                Effect::None
            }
            KeyId::Right => {
                self.nudge = (self.nudge + 1).min(NUDGES.len() - 1);
                Effect::None
            }
            KeyId::Char('h') => {
                Self::homes(cx).map_or(Effect::None, |(a, _)| home(cx, PanelId::Probe, a))
            }
            KeyId::Char('u') => lift(cx, PanelId::Probe),
            KeyId::Char('e') => Effect::Ask(Question {
                panel: PanelId::Probe,
                key: 'e',
                text: "Start the eddy probe calibration? The toolhead moves to the calibration X/Y; Z counts as not homed until it is homed again after the calibration.".into(),
                yes: "start".into(),
                no: "keep".into(),
                call: Req::Call(Call::EddyStart),
                what: "start the eddy calibration".into(),
                target: Target::Machine,
                opened: cx.now,
            }),
            KeyId::Char('s') => {
                let Some(s) = cx.eddy().and_then(|e| e.session.as_ref()) else {
                    return Effect::None;
                };
                Effect::Ask(Question {
                    panel: PanelId::Probe,
                    key: 's',
                    text: "Does the paper just drag under the nozzle (this height is Z = 0)? The nozzle then moves up in steps while the probe is read, and the calibration is saved.".into(),
                    yes: "accept".into(),
                    no: "not yet".into(),
                    call: Req::Call(Call::EddyAccept(EddyAcceptParams { session: s.id })),
                    what: "eddy calibration sweep".into(),
                    target: Target::Eddy(s.id),
                    opened: cx.now,
                })
            }
            KeyId::Char('x') => abort_effect(cx),
            KeyId::Char('d') => Effect::Send {
                call: Call::EddyAbort,
                what: "abort the eddy session".into(),
            },
            KeyId::Char(c @ ('t' | 'm' | 'a' | 'o')) => Self::tap_ask(cx, c),
            _ => Effect::None,
        }
    }
}

// ------------------------------------------------------------ Load cell

/// Load cell: read it, measure its delay.
#[derive(Debug, Default)]
pub struct LoadCellPanel {
    /// The last two readings, the newest last: their lines.
    reads: Vec<Vec<String>>,
    /// The last delay measured here: its lines.
    delay: Option<(Vec<String>, After)>,
    /// The last reading is newer than the delay.
    read_after: bool,
    /// The operation taken last (its result is taken once).
    taken: u64,
    /// The daemon's instance of all this (`Extra::instance`).
    instance: u64,
}

/// What became of Z since the delay was measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The state has not yet shown it not homed.
    Measured,
    /// Not homed: the measurement ended so.
    Lost,
    /// Homed with the new delay.
    Homed,
}

impl LoadCellPanel {
    /// The last reading had no good sample.
    fn bad(&self) -> bool {
        self.reads
            .last()
            .is_some_and(|l| !l.iter().any(|l| l.starts_with("raw: mean")))
    }

    fn at(&self, cx: &Cx) -> usize {
        let op = op_of(cx, PanelId::LoadCell).filter(|o| o.running());
        let is = |n: &str| op.is_some_and(|o| o.name.as_deref() == Some(n));
        let u = unhomed(cx, 3);
        if is(CELL_READ) {
            0
        } else if is(CELL_DELAY) {
            2
        } else if self.delay.is_some() {
            3
        } else if self.bad() {
            0
        } else if u.as_ref().is_some_and(Vec::is_empty) {
            2
        } else {
            usize::from(!self.reads.is_empty())
        }
    }
}

impl Panel for LoadCellPanel {
    fn id(&self) -> PanelId {
        PanelId::LoadCell
    }
    fn title(&self) -> &'static str {
        "Load cell"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["probes.", "toolhead", "daemon"]
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        14
    }
    fn shown(&self, cx: &Cx) -> bool {
        cx.probe_kinds().is_some_and(|k| k.contains(&"load_cell"))
            || op_of(cx, PanelId::LoadCell).is_some_and(Op::running)
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        // A result is shown as the tool's own rows; what runs, or how it
        // failed, as the operation's.
        let done = op_of(cx, PanelId::LoadCell)
            .is_some_and(|o| matches!(o.end, Some((_, OpEnd::Done(_)))));
        let area = if done {
            area
        } else {
            draw_op(buf, area, cx, PanelId::LoadCell, view)
        };
        let w = area.width as usize;
        let at = self.at(cx);
        let homed = self.delay.as_ref().is_some_and(|d| d.1 == After::Homed);
        let mut v = steps(
            th,
            w,
            &[
                "Check the reading",
                "Home all axes",
                "Measure the delay",
                "Home Z again",
            ],
            at,
            if self.reads.is_empty() {
                &["Check the reading"]
            } else {
                &[]
            },
        );
        let hint = match at {
            0 => {
                "v reads the load cell for 10 s; nothing moves. No reading should fail, and the spread should stay below tare-spread."
            }
            1 => "Clean the nozzle and the bed, let the nozzle cool, then h homes all axes.",
            2 => {
                "Nozzle cold and clean, bed clean: m measures. The nozzle touches the bed several times."
            }
            _ if homed => "Done: the delay is saved and in force, and Z is homed with it.",
            _ => "The delay is saved and in force. Z was homed with the old one: h homes it again.",
        };
        let press = press_lines(cx, w);
        if self.bad() && !matches!(at, 2 | 3) {
            v.extend(words(
                "No reading was good. Check the load cell's wiring and its config, then read again (v): do not home with it.",
                w,
                th.fg(theme::FAULT),
            ));
        } else if press.is_empty() {
            v.extend(words(hint, w, th.fg(theme::TEXT)));
        }
        v.extend(press);
        if !self.bad() && at < 2 && !self.reads.is_empty() {
            v.extend(words(
                "To see the direction, press the nozzle up gently with a finger and read again: a higher mean is \"positive\", a lower one \"negative\".",
                w,
                th.fg(theme::TEXT_2),
            ));
        }
        let mut show = |head: &str, l: &[String]| {
            v.push(Line::raw(""));
            v.push(Line::styled(head.to_string(), strong(th)));
            for l in l {
                v.extend(words(&clean(l), w, th.fg(theme::TEXT_2)));
            }
        };
        if let Some((l, _)) = self.delay.as_ref().filter(|_| at == 3) {
            show("The delay", l);
        }
        if at != 3 || self.read_after {
            if let Some(l) = self.reads.last() {
                show("The last reading", l);
            }
            // Of the one before, the row to compare.
            if let [old, _] = self.reads.as_slice() {
                let raw: Vec<String> = old
                    .iter()
                    .filter(|l| l.starts_with("raw:"))
                    .cloned()
                    .collect();
                if !raw.is_empty() {
                    show("The one before", &raw);
                }
            }
        }
        put(buf, area, v);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let mut v: Vec<KeyHint> = lift_hint(cx).into_iter().collect();
        v.push(KeyHint::one(
            'v',
            "read (nothing moves)",
            why(cx).moves.or_else(|| busy_why(cx)),
        ));
        match unhomed(cx, 3).as_deref() {
            Some(["Z"]) => v.push(home_hint(cx, "home Z")),
            Some([_, ..]) => v.push(home_hint(cx, "home all")),
            _ => {}
        }
        v.push(KeyHint::one(
            'm',
            "measure the delay…",
            start_why(cx).or_else(|| homed_why(cx, 3, "measuring")),
        ));
        v.extend(abort_hint(cx, PanelId::LoadCell));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('v' | 'h' | 'x'))
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        if self.instance != cx.extra.instance {
            // A new daemon: these are the old one's.
            *self = LoadCellPanel {
                taken: self.taken,
                instance: cx.extra.instance,
                ..Default::default()
            };
        }
        // Z homed with the new delay and lost again: over.
        if let (Some((_, z)), Some(u), None) = (&mut self.delay, unhomed(cx, 3), &cx.blocked) {
            match (*z, u.contains(&"Z")) {
                (After::Measured, true) => *z = After::Lost,
                (After::Lost, false) => *z = After::Homed,
                (After::Homed, true) => self.delay = None,
                _ => {}
            }
        }
        let Some(o) = op_of(cx, PanelId::LoadCell) else {
            return;
        };
        let Some((_, OpEnd::Done(l))) = &o.end else {
            // A new measurement: the old delay is no result any more.
            if o.running() && o.name.as_deref() == Some(CELL_DELAY) {
                self.delay = None;
            }
            return;
        };
        if self.taken == o.id {
            return;
        }
        self.taken = o.id;
        if o.name.as_deref() == Some(CELL_DELAY) {
            self.delay = Some((l.clone(), After::Measured));
            self.read_after = false;
        } else {
            self.reads.push(l.clone());
            self.read_after = true;
            // The cell fails now, whatever was measured before.
            if self.bad() {
                self.delay = None;
            }
            if self.reads.len() > 2 {
                self.reads.remove(0);
            }
        }
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Char('v') => Effect::Send {
                call: Call::GcodeRun(GcodeRunParams {
                    line: CELL_READ_LINE.into(),
                }),
                what: "read the load cell".into(),
            },
            KeyId::Char('h') => match unhomed(cx, 3).as_deref() {
                Some(["Z"]) => home(cx, PanelId::LoadCell, &["z"]),
                _ => home(cx, PanelId::LoadCell, &[]),
            },
            KeyId::Char('u') => lift(cx, PanelId::LoadCell),
            KeyId::Char('m') => Effect::Ask(Question {
                panel: PanelId::LoadCell,
                key: 'm',
                text: z_text(
                    cx,
                    PanelId::LoadCell,
                    "Measure the load cell's delay? The nozzle touches the bed several times: it must be cold and clean, and the bed clean. x or Ctrl-C stops it and halts the machine (recover and home after).",
                ),
                yes: "measure".into(),
                no: "keep".into(),
                call: Req::Call(Call::GcodeRun(GcodeRunParams {
                    line: CELL_DELAY_LINE.into(),
                })),
                what: "measure the load cell's delay".into(),
                target: Target::Machine,
                opened: cx.now,
            }),
            KeyId::Char('x') => abort_effect(cx),
            _ => Effect::None,
        }
    }
}

// -------------------------------------------------------------- Heaters

/// Heaters: each heater's control; calibrate one by a method.
#[derive(Debug, Default)]
pub struct ModelsPanel {
    /// The heater picked, by name.
    pub sel: Pick,
    /// The method: the model, or PID.
    pub pid: bool,
    /// The fan that blows on the heater (the model only), by name.
    pub fan: Option<String>,
}

/// The calibration target field of `heater`.
pub fn calibrate_spec(heater: &str, max: Option<f64>) -> NumSpec {
    NumSpec {
        label: format!("{heater} calibration target"),
        unit: "°C",
        min: 0.0,
        max: max.filter(|m| m.is_finite()).unwrap_or(TARGET_MAX_UNKNOWN),
        min_exclusive: true,
        signed: false,
        empty: Empty::Required,
    }
}

/// The daemon's last calibration of `heater` (`heater.last`).
pub fn last_heat<'a>(cx: &'a Cx, heater: &str) -> Option<&'a HeaterLast> {
    cx.extra
        .heat_last
        .as_ref()?
        .as_ref()
        .ok()?
        .heaters
        .iter()
        .find(|h| h.heater == heater)
}

fn gains(g: &HeaterPidGains) -> String {
    format!(
        "kp {}  ki {}  kd {}",
        num(Some(g.kp), 4),
        num(Some(g.ki), 6),
        num(Some(g.kd), 3)
    )
}

impl ModelsPanel {
    fn names<'a>(cx: &'a Cx) -> Vec<&'a str> {
        cx.heaters().iter().map(|(n, _)| *n).collect()
    }

    fn picked<'a>(&self, cx: &'a Cx) -> Option<(&'a str, &'a kiseki_api::objects::HeaterObj)> {
        cx.heaters().get(self.sel.idx(&Self::names(cx))?).copied()
    }

    /// The picked heater's result: the daemon's, else (an older daemon
    /// keeps none) the answer to this TUI's own request.
    fn result<'a>(&self, cx: &'a Cx) -> Option<&'a HeaterCalibrateResult> {
        let name = self.picked(cx)?.0;
        match last_heat(cx, name) {
            Some(l) => l.result.as_ref(),
            None => cx
                .extra
                .heat_asked
                .as_ref()
                .and_then(|a| a.1.as_ref())
                .filter(|r| r.heater == name),
        }
    }

    fn at(&self, cx: &Cx) -> usize {
        let name = self.picked(cx).map(|p| p.0);
        if cx.tool_running() == Some(PanelId::Models) {
            2
        } else if cx.asking == Some((PanelId::Models, 't')) {
            1
        } else if self.result(cx).is_some()
            && name
                .and_then(|n| last_heat(cx, n))
                .is_none_or(|l| l.error.is_none())
        {
            3
        } else {
            0
        }
    }

    fn method_name(&self) -> &'static str {
        if self.pid { "PID" } else { "model" }
    }

    /// The result's rows, whole sentences.
    fn result_lines(&self, cx: &Cx, w: usize) -> Vec<Line<'static>> {
        let th = cx.th;
        let Some((name, _)) = self.picked(cx) else {
            return Vec::new();
        };
        let last = last_heat(cx, name);
        let mut v = Vec::new();
        // The operation's rows say it while they are shown.
        let said = op_of(cx, PanelId::Models)
            .is_some_and(|o| matches!(o.end, Some((_, OpEnd::Failed { .. }))));
        let error = last.and_then(|l| l.error.as_ref());
        if let Some(e) = error.filter(|_| !said) {
            v.extend(words(
                &format!("The last run gave no result: {}", clean(e)),
                w,
                th.fg(theme::WARN),
            ));
        }
        let Some(r) = self.result(cx) else {
            return v;
        };
        v.push(Line::styled(
            if error.is_none() {
                format!("Result for {}", clean(name))
            } else {
                "The result before it".into()
            },
            strong(th),
        ));
        if let Some(m) = &r.model {
            v.push(row(
                cx,
                w,
                "model",
                &format!(
                    "gain {} °C at full power, fan loss {} %, fit within {} °C rms",
                    num(Some(m.gain), 0),
                    num(Some(m.fan_loss * 100.0), 0),
                    num(r.rms, 2)
                ),
                th.fg(theme::TEXT),
            ));
            v.push(row(
                cx,
                w,
                "",
                &format!(
                    "time constant {} s, dead time {} s{}",
                    num(Some(m.time_constant), 0),
                    num(Some(m.dead_time), 1),
                    if m.power_fall > 0.0 {
                        format!(", power fall {} per 100 °C", num(Some(m.power_fall), 2))
                    } else {
                        String::new()
                    }
                ),
                th.fg(theme::TEXT),
            ));
        }
        if let Some(p) = &r.pid {
            let set = last.and_then(|l| l.gains);
            for (l, g, this) in [
                ("standard", &p.gains, HeaterGains::Standard),
                ("aggressive", &p.ziegler_nichols, HeaterGains::Aggressive),
            ] {
                let on = set == Some(this);
                let note = match this {
                    HeaterGains::Aggressive => "  recovers sooner, overshoots more",
                    HeaterGains::Standard => "",
                };
                v.push(row(
                    cx,
                    w,
                    l,
                    &format!("{}{note}{}", gains(g), if on { "  ● saved" } else { "" }),
                    if on { strong(th) } else { th.fg(theme::TEXT_2) },
                ));
            }
            v.push(row(
                cx,
                w,
                "swing",
                &format!(
                    "{} °C, a period of {} s",
                    num(Some(p.swing), 1),
                    num(Some(p.period), 1)
                ),
                th.fg(theme::TEXT_2),
            ));
        }
        let asked_pid = cx.extra.heat_asked.as_ref().is_some_and(|(p, got)| {
            p.method == HeaterCalibrateMethod::Pid
                && got.as_ref().is_some_and(|g| g.pid.is_none() && g == r)
        });
        if asked_pid {
            v.extend(words(
                "The daemon is older than ks-tui: it measured the model, not PID.",
                w,
                th.fg(theme::WARN),
            ));
        }
        match (&r.saved, &r.not_saved) {
            (Some(f), _) => {
                let force = if last.is_some_and(|l| l.cleared) {
                    ""
                } else {
                    ", in force"
                };
                v.extend(words(
                    &format!("Saved to {}{force}", clean(f)),
                    w,
                    th.fg(theme::OK),
                ));
            }
            (None, why) => {
                let t = match why {
                    Some(y) => format!("Not saved and not in force: {}", clean(y)),
                    None => "Not saved and not in force: this daemon does not save it".into(),
                };
                v.extend(words(&t, w, th.fg(theme::WARN)));
                v.extend(words(
                    &format!("The result, for the config: {}", clean(&r.config_text)),
                    w,
                    th.fg(theme::TEXT_2),
                ));
            }
        }
        v
    }
}

impl Panel for ModelsPanel {
    fn id(&self) -> PanelId {
        PanelId::Models
    }
    fn title(&self) -> &'static str {
        "Heaters"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["heaters.", "fans.", "daemon"]
    }
    fn rows(&self, cx: &Cx) -> u16 {
        cx.heaters().len() as u16 + 12
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let at = self.at(cx);
        // The daemon's result has its own rows below; the operation's are
        // for a run, and for one that gave none.
        let done =
            op_of(cx, PanelId::Models).is_some_and(|o| matches!(o.end, Some((_, OpEnd::Done(_)))));
        let area = if done && at != 2 && self.result(cx).is_some() {
            area
        } else {
            draw_op(buf, area, cx, PanelId::Models, view)
        };
        let w = area.width as usize;
        let hs = cx.heaters();
        let hot = cx.tool_heaters();
        let nw = hs
            .iter()
            .map(|(n, _)| crate::panel::width(&clean(n)))
            .max()
            .unwrap_or(0)
            .clamp(6, 16);
        let sel = self.sel.idx(&Self::names(cx));
        let mut v = steps(
            th,
            w,
            &[
                "Choose the heater and the method",
                "Target",
                "Run",
                "Result",
            ],
            at,
            &[],
        );
        if hs.is_empty() {
            v.push(Line::styled("no heaters", th.dim()));
        }
        if self.sel.gone(&Self::names(cx)) {
            v.push(Line::styled(
                fit(
                    &format!(
                        "{} is not listed any more: ↑↓ picks",
                        clean(self.sel.name().unwrap_or(""))
                    ),
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        for (i, (name, h)) in hs.iter().enumerate() {
            let on = Some(i) == sel;
            let (kind, tok) = match h.control.as_deref() {
                Some("model") => ("model", theme::OK),
                Some("calibration") => ("calibrating", theme::WARN),
                Some("pid") => ("PID", theme::OK),
                Some("bang-bang") => ("bang-bang", theme::TEXT_2),
                Some(k) => (k, theme::TEXT_2),
                None => ("—", theme::TEXT_3),
            };
            let tokh = theme::heater_token(name, i, &hot);
            // While it calibrates the daemon drives the duty and its target
            // stays 0: the calibration's target is shown (ours; another
            // client's is not known here).
            let target = if h.control.as_deref() == Some("calibration") {
                cx.extra
                    .op
                    .as_ref()
                    .filter(|o| o.running())
                    .and_then(|o| o.heater.as_ref())
                    .filter(|(n, _)| n == name)
                    .map(|(_, t)| *t)
            } else {
                h.target
            };
            v.push(Line::from(vec![
                Span::styled(if on { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                Span::styled("■ ", th.fg(tokh)),
                Span::styled(
                    pad(&clean(name), nw + 1),
                    if on { strong(th) } else { th.fg(theme::TEXT) },
                ),
                Span::styled(format!("{:<12}", fit(&clean(kind), 11)), th.fg(tok)),
                Span::styled(
                    format!(
                        "{} / {} °C  max {}",
                        num(h.temp, 1),
                        num(target, 0),
                        num(h.max_target, 0)
                    ),
                    th.fg(theme::TEXT_3),
                ),
            ]));
        }
        v.push(Line::raw(""));
        if at != 2 {
            let name = |on: bool, t: &str| {
                if on {
                    Span::styled(format!("[{t}]"), strong(th))
                } else {
                    Span::styled(format!(" {t} "), th.fg(theme::TEXT_2))
                }
            };
            v.push(Line::from(vec![
                Span::styled(format!("{:<12}", "method"), th.fg(theme::TEXT_3)),
                name(!self.pid, "Model"),
                name(self.pid, "PID"),
            ]));
            let (what, target) = if self.pid {
                (
                    "PID: the control most firmware uses; may start warm.",
                    "Take the temperature you print at. The first swing goes a few degrees past it: leave that much room below max.",
                )
            } else {
                (
                    "Model: holds more closely, knows the fan, notices a sensor that reads wrong; best for a hotend.",
                    "The heater must be cold and steady. Take the temperature you print at.",
                )
            };
            v.extend(words(what, w, th.fg(theme::TEXT_2)));
            v.extend(words(target, w, th.fg(theme::TEXT_2)));
            if !self.pid && !cx.fans().is_empty() {
                v.push(row(
                    cx,
                    w,
                    "fan",
                    &self.fan.as_deref().map_or_else(
                        || "none (f picks one that blows on the heater)".into(),
                        clean,
                    ),
                    th.fg(theme::TEXT),
                ));
            }
            let r = self.result_lines(cx, w);
            if !r.is_empty() {
                v.push(Line::raw(""));
                v.extend(r);
            }
        }
        put(buf, area, v);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let mut v = Vec::new();
        if cx.heaters().len() > 1 {
            v.push(KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                "heater",
                None,
            ));
        }
        let w = match self.picked(cx) {
            None if self.sel.gone(&Self::names(cx)) => {
                Some("The picked heater is not listed any more: pick one (↑↓)".to_string())
            }
            None => Some("No heater".to_string()),
            Some(_) => start_why(cx),
        };
        if cx.tool_running() != Some(PanelId::Models) {
            v.push(KeyHint::one('p', "method", None));
            if !self.pid && !cx.fans().is_empty() {
                v.push(KeyHint::one('f', "fan", None));
            }
        }
        v.push(KeyHint::one('t', "calibrate…", w.clone()));
        if let Some((name, h)) = self.picked(cx)
            && let Some(l) = last_heat(cx, name)
            && l.result.as_ref().is_some_and(|r| r.pid.is_some())
            && !l.cleared
            && l.error.is_none()
        {
            let on = h.target.is_some_and(|t| t > 0.0);
            let w = w.or_else(|| on.then(|| "The heater is on: turn it off first".to_string()));
            // `g` changes to the other set; with none saved (the file could
            // not be written) the standard one is offered too.
            if l.gains.is_none() {
                v.push(KeyHint::one('s', "save the standard gains…", w.clone()));
            }
            v.push(KeyHint::one(
                'g',
                if l.gains == Some(HeaterGains::Aggressive) {
                    "use the standard gains…"
                } else {
                    "use the more aggressive gains…"
                },
                w,
            ));
        }
        v.extend(abort_hint(cx, PanelId::Models));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('x'))
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        self.sel.pin(&Self::names(cx));
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let names = Self::names(cx);
        match key {
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Char('p') => self.pid = !self.pid,
            KeyId::Char('f') => {
                // None, then each fan in turn.
                let fans: Vec<&str> = cx.fans().iter().map(|f| f.0).collect();
                let next = match &self.fan {
                    None => 0,
                    Some(f) => fans.iter().position(|n| n == f).map_or(0, |i| i + 1),
                };
                self.fan = fans.get(next).map(|f| f.to_string());
            }
            KeyId::Char('t') => {
                if let Some((name, h)) = self.picked(cx) {
                    return Effect::Field(Field::new(
                        PanelId::Models,
                        calibrate_spec(&clean(name), h.max_target),
                        FieldUse::Calibrate(name.to_string()),
                        "",
                    ));
                }
            }
            KeyId::Char(k @ ('g' | 's')) => {
                let Some((name, l)) = self
                    .picked(cx)
                    .and_then(|(n, _)| Some((n, last_heat(cx, n)?)))
                else {
                    return Effect::None;
                };
                let n = clean(name);
                let (to, word, text) = if k == 's' || l.gains == Some(HeaterGains::Aggressive) {
                    (
                        HeaterGains::Standard,
                        "standard",
                        "It overshoots less and recovers more slowly.",
                    )
                } else {
                    (
                        HeaterGains::Aggressive,
                        "more aggressive",
                        "It recovers sooner and overshoots more.",
                    )
                };
                return Effect::Ask(Question {
                    panel: PanelId::Models,
                    key: k,
                    text: format!(
                        "Use the {word} PID gains for {n}? {text} They are saved in place of the others and in force at once."
                    ),
                    yes: format!("use the {word} gains"),
                    no: "keep".into(),
                    call: Req::Call(Call::HeaterApply(HeaterApplyParams {
                        heater: name.to_string(),
                        gains: to,
                    })),
                    what: format!("use the {word} gains for {n}"),
                    target: Target::Heater(name.to_string()),
                    opened: cx.now,
                });
            }
            KeyId::Char('x') => return abort_effect(cx),
            _ => {}
        }
        Effect::None
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, cx: &Cx) -> Effect {
        let (FieldUse::Calibrate(h), Some(t)) = (what, v) else {
            return Effect::None;
        };
        let n = clean(h);
        let at = numbers::show(t);
        let fan = self.fan.clone().filter(|_| !self.pid);
        if let Some(f) = &fan
            && !cx.fans().iter().any(|(n, _)| n == f)
        {
            return Effect::Refuse(format!("the fan {} is not listed any more", clean(f)));
        }
        let (method, run) = if self.pid {
            (
                HeaterCalibrateMethod::Pid,
                format!(
                    "It heats to {at} °C and swings around it for several minutes, going a few degrees past it"
                ),
            )
        } else {
            let blow = fan.as_ref().map_or(String::new(), |f| {
                format!(", with the fan {} blowing for a part of it", clean(f))
            });
            (
                HeaterCalibrateMethod::Model,
                format!("It heats to {at} °C and holds there for several minutes{blow}"),
            )
        };
        let m = self.method_name();
        let pid = if self.pid { " (PID)" } else { "" };
        Effect::Ask(Question {
            panel: PanelId::Models,
            key: 't',
            text: format!(
                "Calibrate {n} at {at} °C, method {m}? {run} (watched by its runaway check); x or Ctrl-C ends it with the heater off."
            ),
            yes: "calibrate".into(),
            no: "keep".into(),
            call: Req::Call(Call::HeaterCalibrate(HeaterCalibrateParams {
                heater: h.clone(),
                target: t,
                fan,
                method,
            })),
            what: format!("calibrate {n} at {at} °C{pid}"),
            target: Target::Heater(h.clone()),
            opened: cx.now,
        })
    }
}
