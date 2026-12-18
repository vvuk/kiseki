// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Touch input from a Linux input event device (`/dev/input/eventN`),
//! through the `evdev` crate. Single touch: the device's pointer axes
//! (`ABS_X`, `ABS_Y`, which multi-touch drivers also report for the
//! first finger) and `BTN_TOUCH`; a device without them is read from
//! the multi-touch slots, following the first finger's slot until it
//! lifts. A second finger down before the first lifts ends the gesture
//! without a tap (a lift outside the display), and nothing counts until
//! every finger is up. The axis ranges come from the device and map onto
//! the display's pixels, swapped and mirrored as the command line says
//! ([`Orientation`]).
//!
//! `--touch auto` takes a device that says it is a direct touch screen
//! (`INPUT_PROP_DIRECT`), else one with nothing of a touchpad or a pen
//! tablet about it; a touchpad is never taken ([`classify`]). The chosen
//! device is named on stderr.
//!
//! The reader thread blocks in the device read and hands every finished
//! touch ([`Decoder`], at each `SYN_REPORT`) to the touch thread's queue.
//! It does nothing else, so a read never delays the stop's logic, which
//! runs on the touch thread. When the device fails (unplugged) a finger
//! down lifts outside the display, the touch thread hears that there is
//! no touch input (it disarms the stop, the screens say so), and the
//! device is looked for again every second; with `auto` that is a new
//! search, so a device that comes back under another name is found.
//! Events the kernel dropped (`SYN_DROPPED`) never reach the decoder:
//! the `evdev` crate resynchronises and hands on the events that make up
//! the difference of the keys and of each axis's current value. With
//! pointer axes a lift lost in the drop comes as `BTN_TOUCH 0`. With
//! slots only the crate restores the current slot alone: a lift lost in
//! another slot leaves that slot taken as down until the next
//! `BTN_TOUCH 0` (no finger on the panel), which clears every slot.
//! Meanwhile a new finger is a second one and is not counted, so a tap
//! or two may be lost; a stale gesture fires the stop only by a lift on
//! it inside the 3 s window, as any other.
#![forbid(unsafe_code)]

use crate::rotate::Rotation;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use evdev::{AbsoluteAxisCode, Device, KeyCode, PropType};
use kiseki_time::Clock;

use crate::platform::Input;
use crate::touch::Touches;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

/// Where a lift that belongs to no control goes: outside the display.
pub const OUTSIDE: f32 = -1.0;

/// How the touch panel sits on the display (`--touch-swap-xy`,
/// `--touch-invert-x`, `--touch-invert-y`), and how the picture is turned
/// on the display (`--rotate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Orientation {
    /// The device's X is the display's Y (and the other way).
    pub swap_xy: bool,
    /// Mirror the display's X (after the swap).
    pub invert_x: bool,
    /// Mirror the display's Y (after the swap).
    pub invert_y: bool,
    /// The picture's rotation on the display (applied last).
    pub rotate: Rotation,
}

/// How the device's axes map onto the display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mapping {
    /// The device's X range, inclusive.
    pub x: (i32, i32),
    /// The device's Y range, inclusive.
    pub y: (i32, i32),
    /// The display's size in pixels.
    pub size: (u32, u32),
    /// The device's X is the display's Y (and the other way).
    pub swap_xy: bool,
    /// Mirror the display's X.
    pub invert_x: bool,
    /// Mirror the display's Y.
    pub invert_y: bool,
    /// The picture's rotation on the display.
    pub rotate: Rotation,
    /// The device reports multi-touch slots only (no pointer axes).
    pub mt_only: bool,
}

impl Mapping {
    /// A raw position in the picture's pixels, inside the display, in
    /// this order: each raw value is clamped to its range and scaled to
    /// 0..1; the two are swapped if asked (`swap-xy`); each display axis
    /// is mirrored if asked (`invert-x`, `invert-y`); the result is scaled
    /// to the display's pixels (0..size-1); and last the display's point
    /// is turned into the point of the picture drawn there (`rotate`).
    /// So the three touch flags describe the panel against the display,
    /// whatever the rotation, and the rotation needs no change of them.
    pub fn map(&self, rx: i32, ry: i32) -> (f32, f32) {
        let unit = |v: i32, (lo, hi): (i32, i32)| {
            let span = (i64::from(hi) - i64::from(lo)).max(1) as f64;
            ((i64::from(v) - i64::from(lo)) as f64 / span).clamp(0.0, 1.0)
        };
        let (mut u, mut v) = (unit(rx, self.x), unit(ry, self.y));
        if self.swap_xy {
            std::mem::swap(&mut u, &mut v);
        }
        if self.invert_x {
            u = 1.0 - u;
        }
        if self.invert_y {
            v = 1.0 - v;
        }
        let px = |f: f64, n: u32| (f * f64::from(n.saturating_sub(1))) as f32;
        self.rotate
            .to_picture(self.size, (px(u, self.size.0), px(v, self.size.1)))
    }
}

/// A raw position, each axis known or not.
type Known = (Option<i32>, Option<i32>);

/// Turns the device's events into touches: one per `SYN_REPORT` at most.
///
/// The kernel sends an axis only when its value changes (per slot, for
/// the multi-touch positions), so the decoder keeps the last value of
/// each axis it has seen, the pointer's and each slot's. A finger whose
/// position is not known on both axes (nothing seen since the device was
/// opened, and the value not read at the open) is not reported at all:
/// that gesture is dropped, never placed at a guess.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoder {
    map: Mapping,
    /// The pointer axes (`ABS_X`, `ABS_Y`).
    pointer: Known,
    /// Each multi-touch slot's position (`mt_only`).
    slots: BTreeMap<i32, Known>,
    /// `BTN_TOUCH` (pointer axes only).
    btn: bool,
    /// The current multi-touch slot.
    slot: i32,
    /// The slots with a finger in them.
    active: BTreeSet<i32>,
    /// The slot followed (`mt_only`).
    follow: Option<i32>,
    /// A second finger came: nothing counts until every finger is up.
    cancelled: bool,
    /// The finger down went down where it was not known: nothing until
    /// it lifts.
    dropped: bool,
    /// A finger was down at the last report.
    was_down: bool,
    /// The position at the last report.
    was_at: (i32, i32),
}

impl Decoder {
    /// A decoder for `map`, the device's current slot 0, no position
    /// known.
    pub fn new(map: Mapping) -> Decoder {
        Decoder::at_slot(map, 0)
    }

    /// A decoder for `map` whose device is at slot `slot` now (a reader
    /// that opens the device hears no `ABS_MT_SLOT` until it changes).
    pub fn at_slot(map: Mapping, slot: i32) -> Decoder {
        Decoder {
            map,
            pointer: (None, None),
            slots: BTreeMap::new(),
            btn: false,
            slot,
            active: BTreeSet::new(),
            follow: None,
            cancelled: false,
            dropped: false,
            was_down: false,
            was_at: (0, 0),
        }
    }

    /// The pointer axes' values as read at the open (the kernel sends no
    /// event for a value that does not change).
    pub fn with_pointer(mut self, at: Known) -> Decoder {
        self.pointer = at;
        self
    }

    /// A finger was down at the last report (it gets a lift if the
    /// device goes away).
    pub fn down(&self) -> bool {
        self.was_down
    }

    fn finger(&self) -> bool {
        if self.map.mt_only {
            self.follow.is_some()
        } else {
            self.btn
        }
    }

    /// The followed finger's position, if known on both axes.
    fn at(&self) -> Option<(i32, i32)> {
        let k = if self.map.mt_only {
            self.slots.get(&self.follow?).copied()?
        } else {
            self.pointer
        };
        Some((k.0?, k.1?))
    }

    /// One event: `Some` touch when a report finishes one.
    pub fn event(&mut self, kind: u16, code: u16, value: i32) -> Option<Input> {
        let mt = self.map.mt_only;
        match (kind, code) {
            (EV_SYN, SYN_REPORT) => return self.report(),
            (EV_KEY, BTN_TOUCH) if !mt => self.btn = value != 0,
            (EV_KEY, BTN_TOUCH) if value == 0 => {
                // Slots only: no finger is on the panel. A slot whose
                // lift was lost (dropped events) is not left active.
                self.active.clear();
                self.follow = None;
            }
            (EV_ABS, ABS_X) if !mt => self.pointer.0 = Some(value),
            (EV_ABS, ABS_Y) if !mt => self.pointer.1 = Some(value),
            (EV_ABS, ABS_MT_SLOT) => self.slot = value,
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                if value >= 0 {
                    let down = self.finger() || self.was_down;
                    self.active.insert(self.slot);
                    if self.active.len() > 1 && (down || self.follow.is_some()) {
                        // A second finger: the gesture ends, no tap.
                        self.cancelled = true;
                    } else if mt && self.follow.is_none() && !self.cancelled {
                        self.follow = Some(self.slot);
                    }
                } else {
                    self.active.remove(&self.slot);
                    if self.follow == Some(self.slot) {
                        self.follow = None;
                    }
                }
            }
            (EV_ABS, ABS_MT_POSITION_X) if mt => {
                self.slots.entry(self.slot).or_default().0 = Some(value);
            }
            (EV_ABS, ABS_MT_POSITION_Y) if mt => {
                self.slots.entry(self.slot).or_default().1 = Some(value);
            }
            _ => {}
        }
        None
    }

    fn report(&mut self) -> Option<Input> {
        let finger = self.finger();
        if self.cancelled {
            // The gesture ends with a lift outside every control; then
            // nothing until every finger is up.
            let r = self.was_down.then_some(Input::Release {
                x: OUTSIDE,
                y: OUTSIDE,
            });
            self.was_down = false;
            self.dropped = false;
            if !finger && self.active.is_empty() {
                self.cancelled = false;
                self.follow = None;
            }
            return r;
        }
        if self.dropped || (finger && !self.was_down && self.at().is_none()) {
            // Down where it is not known: dropped until it lifts.
            self.dropped = finger;
            return None;
        }
        // Known here (checked at the press; a value once seen stays);
        // a lift in slots-only mode keeps the last position.
        let raw = self.at().unwrap_or(self.was_at);
        let (x, y) = self.map.map(raw.0, raw.1);
        let r = match (self.was_down, finger) {
            (false, true) => Some(Input::Press { x, y }),
            (true, true) if raw != self.was_at => Some(Input::Move { x, y }),
            (true, false) => Some(Input::Release { x, y }),
            _ => None,
        };
        self.was_down = finger;
        self.was_at = raw;
        r
    }
}

/// What a device says it is, as far as choosing a touch screen goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    /// `INPUT_PROP_DIRECT`: a touch screen (touches land where they are).
    pub direct: bool,
    /// `INPUT_PROP_POINTER`: a touchpad (moves a pointer).
    pub pointer: bool,
    /// `BTN_TOUCH`.
    pub btn_touch: bool,
    /// `ABS_X` and `ABS_Y`.
    pub xy: bool,
    /// `ABS_MT_POSITION_X` and `ABS_MT_POSITION_Y`.
    pub mt_xy: bool,
    /// `BTN_TOOL_FINGER` (touchpads report it).
    pub tool_finger: bool,
    /// `BTN_LEFT` (a touchpad's or a mouse's button).
    pub btn_left: bool,
    /// `BTN_TOOL_PEN` (a pen tablet).
    pub pen: bool,
}

impl Caps {
    /// The capabilities of `d`.
    pub fn of(d: &Device) -> Caps {
        let key = |k| d.supported_keys().is_some_and(|s| s.contains(k));
        let abs = |a| d.supported_absolute_axes().is_some_and(|s| s.contains(a));
        Caps {
            direct: d.properties().contains(PropType::DIRECT),
            pointer: d.properties().contains(PropType::POINTER),
            btn_touch: key(KeyCode::BTN_TOUCH),
            xy: abs(AbsoluteAxisCode::ABS_X) && abs(AbsoluteAxisCode::ABS_Y),
            mt_xy: abs(AbsoluteAxisCode::ABS_MT_POSITION_X)
                && abs(AbsoluteAxisCode::ABS_MT_POSITION_Y),
            tool_finger: key(KeyCode::BTN_TOOL_FINGER),
            btn_left: key(KeyCode::BTN_LEFT),
            pen: key(KeyCode::BTN_TOOL_PEN),
        }
    }

    /// It reports touches with positions at all.
    pub fn touches(&self) -> bool {
        self.btn_touch && (self.xy || self.mt_xy)
    }
}

/// Whether `--touch auto` takes a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// It says it is a direct touch screen: taken first.
    Screen,
    /// It does not say so, but has nothing of a touchpad or a pen
    /// tablet (resistive panels often say nothing): taken when there is
    /// no [`Class::Screen`], with a warning.
    Maybe,
    /// Never taken by `auto`; why.
    Not(&'static str),
}

/// What `--touch auto` makes of a device.
pub fn classify(c: &Caps) -> Class {
    if !c.touches() {
        Class::Not("no BTN_TOUCH with X and Y axes")
    } else if c.direct {
        Class::Screen
    } else if c.pointer || c.tool_finger || c.btn_left {
        Class::Not("a touchpad")
    } else if c.pen {
        Class::Not("a pen tablet")
    } else {
        Class::Maybe
    }
}

/// A device found by `auto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its path.
    pub path: PathBuf,
    /// Its name.
    pub name: String,
    /// It says it is a direct touch screen.
    pub direct: bool,
}

/// The device `auto` takes among `all` (path, name, capabilities): the
/// first direct touch screen by path, else the first [`Class::Maybe`].
pub fn pick(all: &[(PathBuf, String, Caps)]) -> Option<Found> {
    let mut v: Vec<&(PathBuf, String, Caps)> = all.iter().collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    let take = |want: Class| {
        v.iter()
            .find(|(_, _, c)| classify(c) == want)
            .map(|(p, n, c)| Found {
                path: p.clone(),
                name: n.clone(),
                direct: c.direct,
            })
    };
    take(Class::Screen).or_else(|| take(Class::Maybe))
}

/// The touch screen among the input devices, if any ([`pick`]).
pub fn find() -> Option<Found> {
    let all: Vec<(PathBuf, String, Caps)> = evdev::enumerate()
        .map(|(p, d)| {
            let c = Caps::of(&d);
            (p, d.name().unwrap_or("").to_string(), c)
        })
        .collect();
    pick(&all)
}

/// A source of raw events (the device, or a test's script).
pub trait Events: Send {
    /// Block until events come, and append them as (type, code, value);
    /// an error when the device failed.
    fn fetch(&mut self, out: &mut Vec<(u16, u16, i32)>) -> std::io::Result<()>;
}

struct Evdev(Device);

impl Events for Evdev {
    fn fetch(&mut self, out: &mut Vec<(u16, u16, i32)>) -> std::io::Result<()> {
        out.extend(
            self.0
                .fetch_events()?
                .map(|e| (e.event_type().0, e.code(), e.value())),
        );
        Ok(())
    }
}

/// A device opened for reading.
pub struct Opened {
    /// Its events.
    pub events: Box<dyn Events>,
    /// Its axes on the display.
    pub map: Mapping,
    /// Its multi-touch slot now.
    pub slot: i32,
    /// Its pointer axes' values now (`None` with slots only: the
    /// multi-touch positions are learnt from the events).
    pub pointer: (Option<i32>, Option<i32>),
    /// What it is, for the log (path, name, ranges).
    pub what: String,
}

/// Open `path` and read its axis ranges, for a display of `size`, the
/// panel sitting as `o` says.
pub fn open(path: &Path, size: (u32, u32), o: Orientation) -> Result<Opened, String> {
    let d = Device::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let caps = Caps::of(&d);
    if !caps.touches() {
        return Err(format!(
            "{}: not a touch screen (no BTN_TOUCH with X and Y axes)",
            path.display()
        ));
    }
    let mt_only = !caps.xy;
    let (cx, cy) = if mt_only {
        (
            AbsoluteAxisCode::ABS_MT_POSITION_X,
            AbsoluteAxisCode::ABS_MT_POSITION_Y,
        )
    } else {
        (AbsoluteAxisCode::ABS_X, AbsoluteAxisCode::ABS_Y)
    };
    let mut x = None;
    let mut y = None;
    let mut slot = 0;
    let mut pointer = (None, None);
    for (c, info) in d
        .get_absinfo()
        .map_err(|e| format!("{}: axis ranges: {e}", path.display()))?
    {
        if c == cx {
            x = Some((info.minimum(), info.maximum()));
            if !mt_only {
                pointer.0 = Some(info.value());
            }
        } else if c == cy {
            y = Some((info.minimum(), info.maximum()));
            if !mt_only {
                pointer.1 = Some(info.value());
            }
        } else if c == AbsoluteAxisCode::ABS_MT_SLOT {
            slot = info.value();
        }
    }
    let (Some(x), Some(y)) = (x, y) else {
        return Err(format!("{}: no axis ranges", path.display()));
    };
    let note = match classify(&caps) {
        Class::Screen => String::new(),
        Class::Maybe => "; it does not say it is a touch screen".to_string(),
        Class::Not(why) => format!("; it looks like {why}"),
    };
    let what = format!(
        "{} ({}): x {}..{}, y {}..{}{}{note}",
        path.display(),
        d.name().unwrap_or("no name"),
        x.0,
        x.1,
        y.0,
        y.1,
        if mt_only { ", multi-touch slots" } else { "" },
    );
    Ok(Opened {
        events: Box::new(Evdev(d)),
        map: Mapping {
            x,
            y,
            size,
            swap_xy: o.swap_xy,
            invert_x: o.invert_x,
            invert_y: o.invert_y,
            rotate: o.rotate,
            mt_only,
        },
        slot,
        pointer,
        what,
    })
}

/// Which device to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// This one (opened again by the same path after a failure).
    Path(PathBuf),
    /// The one [`find`] gives, searched again after a failure.
    Auto,
}

/// What the reader says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// A device was opened: what it is.
    Reading(String),
    /// It failed, or none could be opened: why (each new reason once).
    Failed(String),
}

/// Read the device on a thread of its own and hand its touches, and
/// whether there is one, to `touches`. When the device fails it is
/// looked for again every second; `report` hears what was opened, and
/// each new error once.
pub fn start(
    clock: &Clock,
    source: Source,
    size: (u32, u32),
    o: Orientation,
    touches: std::sync::Arc<Touches>,
    report: impl FnMut(Note) + Send + 'static,
) -> std::io::Result<()> {
    let c = clock.clone();
    clock.spawn_daemon("ks-gui-touch-read", move || {
        let opener = || {
            Some(match &source {
                Source::Path(p) => open(p, size, o),
                Source::Auto => match find() {
                    Some(f) => open(&f.path, size, o),
                    None => Err("no touch screen found (looking every second)".to_string()),
                },
            })
        };
        read_loop(&c, opener, &touches, report);
    })?;
    Ok(())
}

/// Tells the touch thread there is no touch input when the reader
/// panics (the stop is then disarmed and the screens say so).
struct Gone<'a>(&'a Touches);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.device(false);
        }
    }
}

/// The reader's loop: open (`open`; `None` ends the loop), read until the
/// device fails, say so, wait a second, open again. If it panics, the
/// touch thread hears that there is no touch input.
pub fn read_loop(
    clock: &Clock,
    mut open: impl FnMut() -> Option<Result<Opened, String>>,
    touches: &Touches,
    mut report: impl FnMut(Note),
) {
    let _gone = Gone(touches);
    let mut said: Option<Note> = None;
    let mut say = |m: Note| {
        if said.as_ref() != Some(&m) {
            report(m.clone());
            said = Some(m);
        }
    };
    let mut up: Option<bool> = None;
    let mut device = |u: bool| {
        if up != Some(u) {
            up = Some(u);
            touches.device(u);
        }
    };
    let mut evs = Vec::new();
    while let Some(r) = open() {
        match r {
            Ok(mut o) => {
                say(Note::Reading(o.what.clone()));
                device(true);
                let mut dec = Decoder::at_slot(o.map, o.slot).with_pointer(o.pointer);
                loop {
                    evs.clear();
                    if let Err(e) = o.events.fetch(&mut evs) {
                        say(Note::Failed(format!("{}: {e}", o.what)));
                        break;
                    }
                    for &(t, c, v) in &evs {
                        if let Some(i) = dec.event(t, c, v) {
                            touches.input(i);
                        }
                    }
                }
                // A finger that was down when the device went away
                // lifts outside every control (a lift never acts where
                // it did not press); then there is no touch input.
                if dec.down() {
                    touches.input(Input::Release {
                        x: OUTSIDE,
                        y: OUTSIDE,
                    });
                }
                device(false);
            }
            Err(e) => {
                say(Note::Failed(e));
                device(false);
            }
        }
        clock.sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn map() -> Mapping {
        Mapping {
            x: (0, 4095),
            y: (0, 4095),
            size: (800, 480),
            swap_xy: false,
            invert_x: false,
            invert_y: false,
            rotate: Rotation::R0,
            mt_only: false,
        }
    }

    #[test]
    fn mapping() {
        let m = map();
        assert_eq!(m.map(0, 0), (0.0, 0.0));
        assert_eq!(m.map(4095, 4095), (799.0, 479.0));
        assert_eq!(m.map(-50, 9000), (0.0, 479.0), "clamped");
        let m = Mapping {
            swap_xy: true,
            invert_x: true,
            ..map()
        };
        // Raw y 0 becomes display x, mirrored.
        assert_eq!(m.map(4095, 0), (799.0, 479.0));
        // A zero range does not divide by zero.
        let m = Mapping { x: (5, 5), ..map() };
        assert_eq!(m.map(5, 0).0, 0.0);
    }

    /// Rotation composes after the touch flags, for all 32 combinations:
    /// the raw point is first placed on the display by the flags (as
    /// without rotation), then turned into the picture's point; and a
    /// few cases by hand (an 800 x 480 display showing a 480 x 800
    /// picture).
    #[test]
    fn rotation_comes_after_the_flags() {
        let raws = [(0, 0), (4095, 0), (0, 4095), (4095, 4095), (1000, 3000)];
        for bits in 0..8u8 {
            for (_, rot) in Rotation::ALL {
                let flat = Mapping {
                    swap_xy: bits & 1 != 0,
                    invert_x: bits & 2 != 0,
                    invert_y: bits & 4 != 0,
                    ..map()
                };
                let m = Mapping {
                    rotate: rot,
                    ..flat
                };
                for (rx, ry) in raws {
                    let d = flat.map(rx, ry);
                    let want = rot.to_picture((800, 480), d);
                    assert_eq!(m.map(rx, ry), want, "{bits} {rot:?} ({rx}, {ry})");
                    let (px, py) = m.map(rx, ry);
                    let (pw, ph) = rot.turn_size((800, 480));
                    assert!(
                        px >= 0.0 && py >= 0.0 && px <= (pw - 1) as f32 && py <= (ph - 1) as f32
                    );
                }
            }
        }
        let r90 = Mapping {
            rotate: Rotation::R90,
            ..map()
        };
        // The display's top-left is the picture's bottom-left.
        assert_eq!(r90.map(0, 0), (0.0, 799.0));
        // The display's top-right is the picture's top-left.
        assert_eq!(r90.map(4095, 0), (0.0, 0.0));
        let r270 = Mapping {
            rotate: Rotation::R270,
            ..map()
        };
        // The display's top-left is the picture's top-right.
        assert_eq!(r270.map(0, 0), (479.0, 0.0));
        let r180 = Mapping {
            rotate: Rotation::R180,
            swap_xy: true,
            ..map()
        };
        // Swapped: raw x 4095 is the display's bottom; turned: the top.
        assert_eq!(r180.map(4095, 0), (799.0, 0.0));
    }

    /// Every swap and mirror, on a panel whose ranges do not start at 0
    /// (a calibrated resistive panel): the raw corners land on the
    /// display's corners as the flags say, the middle stays the middle,
    /// and a raw value outside the range is clamped to the edge.
    #[test]
    fn every_orientation_maps_the_corners_and_clamps() {
        let base = Mapping {
            x: (200, 3900),
            y: (300, 3800),
            ..map()
        };
        // Raw corner -> display corner with no flag: (lo,lo) top left.
        let (x0, x1, y0, y1) = (200, 3900, 300, 3800);
        for bits in 0..8u8 {
            let m = Mapping {
                swap_xy: bits & 1 != 0,
                invert_x: bits & 2 != 0,
                invert_y: bits & 4 != 0,
                ..base
            };
            for (rx, ry) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                // The raw point as fractions, swapped, then mirrored.
                let (mut u, mut v) = (
                    if rx == x0 { 0.0 } else { 1.0 },
                    if ry == y0 { 0.0 } else { 1.0 },
                );
                if m.swap_xy {
                    std::mem::swap(&mut u, &mut v);
                }
                if m.invert_x {
                    u = 1.0 - u;
                }
                if m.invert_y {
                    v = 1.0 - v;
                }
                assert_eq!(
                    m.map(rx, ry),
                    (u * 799.0, v * 479.0),
                    "{bits}: ({rx}, {ry})"
                );
                // Far outside the range: clamped to the same corner.
                let out = (
                    if rx == x0 { -10_000 } else { 10_000 },
                    if ry == y0 { i32::MIN } else { i32::MAX },
                );
                assert_eq!(m.map(out.0, out.1), m.map(rx, ry), "{bits}: clamped");
            }
            let (cx, cy) = m.map(2050, 2050);
            assert!(
                (cx - 399.5).abs() < 0.01 && (cy - 239.5).abs() < 0.01,
                "{bits}"
            );
            // Every position lands on the display.
            for rx in [i32::MIN, -1, 0, 200, 2000, 3900, 5000, i32::MAX] {
                for ry in [i32::MIN, 0, 300, 3800, i32::MAX] {
                    let (x, y) = m.map(rx, ry);
                    assert!((0.0..=799.0).contains(&x) && (0.0..=479.0).contains(&y));
                }
            }
        }
        // swap alone: raw x across the panel moves display y.
        let m = Mapping {
            swap_xy: true,
            ..base
        };
        assert_eq!(m.map(x1, y0), (0.0, 479.0));
        // An inverted range (max below min) is taken as empty: no
        // division by zero, still on the display.
        let m = Mapping {
            y: (10, 5),
            ..map()
        };
        let (_, y) = m.map(0, 7);
        assert!((0.0..=479.0).contains(&y));
        // A display of one pixel.
        let m = Mapping {
            size: (1, 1),
            ..map()
        };
        assert_eq!(m.map(4095, 4095), (0.0, 0.0));
    }

    fn feed(d: &mut Decoder, evs: &[(u16, u16, i32)]) -> Vec<Input> {
        evs.iter()
            .filter_map(|&(t, c, v)| d.event(t, c, v))
            .collect()
    }

    const SYN: (u16, u16, i32) = (EV_SYN, SYN_REPORT, 0);

    #[test]
    fn a_tap_from_pointer_axes() {
        let mut d = Decoder::new(map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_X, 4095),
                (EV_ABS, ABS_Y, 0),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_ABS, ABS_X, 4000),
                SYN,
                SYN, // no change: nothing
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
            ],
        );
        let x2 = map().map(4000, 0).0;
        assert_eq!(
            got,
            vec![
                Input::Press { x: 799.0, y: 0.0 },
                Input::Move { x: x2, y: 0.0 },
                Input::Release { x: x2, y: 0.0 },
            ]
        );
    }

    /// Multi-touch positions beside the pointer axes are ignored; a
    /// device with slots only is read from the first finger's slot, and a
    /// second finger ends the gesture with a lift outside the display.
    #[test]
    fn multi_touch() {
        let mut d = Decoder::new(map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 1),
                (EV_ABS, ABS_MT_POSITION_X, 100),
                (EV_ABS, ABS_X, 0),
                (EV_ABS, ABS_Y, 0),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
            ],
        );
        assert_eq!(got, vec![Input::Press { x: 0.0, y: 0.0 }]);

        let mut d = Decoder::new(Mapping {
            mt_only: true,
            ..map()
        });
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, 7),
                (EV_ABS, ABS_MT_POSITION_X, 4095),
                (EV_ABS, ABS_MT_POSITION_Y, 4095),
                SYN,
                // A second finger in slot 1: the gesture ends, no tap.
                (EV_ABS, ABS_MT_SLOT, 1),
                (EV_ABS, ABS_MT_TRACKING_ID, 8),
                (EV_ABS, ABS_MT_POSITION_X, 0),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
                // The second finger moves and lifts: nothing.
                (EV_ABS, ABS_MT_SLOT, 1),
                (EV_ABS, ABS_MT_POSITION_X, 10),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
                // Every finger up: the next one counts again.
                (EV_ABS, ABS_MT_TRACKING_ID, 9),
                (EV_ABS, ABS_MT_POSITION_X, 0),
                (EV_ABS, ABS_MT_POSITION_Y, 0),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 799.0, y: 479.0 },
                Input::Release {
                    x: OUTSIDE,
                    y: OUTSIDE
                },
                Input::Press { x: 0.0, y: 0.0 },
                Input::Release { x: 0.0, y: 0.0 },
            ]
        );
    }

    /// A slots-only device that also sends `BTN_TOUCH` (the review's X6):
    /// a tap on the stop in slot 0, then a tap far from it in slot 2. The
    /// second is reported where it is, not at slot 0's old position.
    #[test]
    fn a_touch_in_another_slot_is_reported_where_it_is() {
        let m = Mapping {
            x: (0, 799),
            y: (0, 479),
            size: (800, 480),
            swap_xy: false,
            invert_x: false,
            invert_y: false,
            rotate: Rotation::R0,
            mt_only: true,
        };
        let mut d = Decoder::new(m);
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, 5),
                (EV_ABS, ABS_MT_POSITION_X, 700),
                (EV_ABS, ABS_MT_POSITION_Y, 30),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 2),
                (EV_ABS, ABS_MT_TRACKING_ID, 6),
                (EV_ABS, ABS_MT_POSITION_X, 100),
                (EV_ABS, ABS_MT_POSITION_Y, 400),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 700.0, y: 30.0 },
                Input::Release { x: 700.0, y: 30.0 },
                Input::Press { x: 100.0, y: 400.0 },
                Input::Release { x: 100.0, y: 400.0 },
            ]
        );
        // Opened while the device sits at slot 3: positions in slot 3
        // count before any ABS_MT_SLOT is heard.
        let mut d = Decoder::at_slot(m, 3);
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_TRACKING_ID, 1),
                (EV_ABS, ABS_MT_POSITION_X, 10),
                (EV_ABS, ABS_MT_POSITION_Y, 20),
                SYN,
            ],
        );
        assert_eq!(got, vec![Input::Press { x: 10.0, y: 20.0 }]);
    }

    fn mt_map() -> Mapping {
        Mapping {
            x: (0, 799),
            y: (0, 479),
            size: (800, 480),
            swap_xy: false,
            invert_x: false,
            invert_y: false,
            rotate: Rotation::R0,
            mt_only: true,
        }
    }

    /// Slots only (the review's E2): the kernel sends a slot's position
    /// only when it changes, so a new contact in a slot at that slot's
    /// last place comes as a tracking id alone. It is reported at its own
    /// slot's position, never at the position of the slot followed
    /// before (here the stop's).
    #[test]
    fn a_new_contact_keeps_its_own_slots_position() {
        let mut d = Decoder::new(mt_map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 2),
                (EV_ABS, ABS_MT_TRACKING_ID, 10),
                (EV_ABS, ABS_MT_POSITION_X, 100),
                (EV_ABS, ABS_MT_POSITION_Y, 400),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, 11),
                (EV_ABS, ABS_MT_POSITION_X, 700),
                (EV_ABS, ABS_MT_POSITION_Y, 30),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
                // Slot 2 again, at its last place: no position events.
                (EV_ABS, ABS_MT_SLOT, 2),
                (EV_ABS, ABS_MT_TRACKING_ID, 12),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 100.0, y: 400.0 },
                Input::Release { x: 100.0, y: 400.0 },
                Input::Press { x: 700.0, y: 30.0 },
                Input::Release { x: 700.0, y: 30.0 },
                Input::Press { x: 100.0, y: 400.0 },
                Input::Release { x: 100.0, y: 400.0 },
            ]
        );
    }

    /// Slots only: a contact in a slot whose position (on either axis)
    /// was never seen since the open is dropped, press, moves and lift;
    /// the next one, with its position, counts.
    #[test]
    fn a_contact_at_an_unknown_position_is_dropped() {
        let mut d = Decoder::new(mt_map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_TRACKING_ID, 1),
                (EV_ABS, ABS_MT_POSITION_Y, 30),
                SYN,
                // Its X comes later: still dropped until it lifts.
                (EV_ABS, ABS_MT_POSITION_X, 700),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, 2),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 700.0, y: 30.0 },
                Input::Release { x: 700.0, y: 30.0 },
            ],
            "only the second contact (its position known by then)"
        );
    }

    /// Pointer axes (the review's E3): a press whose X has not been seen
    /// since the open (the kernel sends no event for an unchanged value)
    /// is not reported at 0: the gesture is dropped. With the axes' values
    /// read at the open it lands where it is.
    #[test]
    fn a_press_at_an_unknown_pointer_position_is_dropped() {
        let tap = [
            (EV_KEY, BTN_TOUCH, 1),
            (EV_ABS, ABS_Y, 31),
            SYN,
            (EV_ABS, ABS_Y, 40),
            SYN,
            (EV_KEY, BTN_TOUCH, 0),
            SYN,
        ];
        let mut d = Decoder::new(mt_map().clone_with(false));
        assert_eq!(feed(&mut d, &tap), vec![]);
        // The next tap, its X seen, counts.
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_X, 700),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 700.0, y: 40.0 },
                Input::Release { x: 700.0, y: 40.0 },
            ]
        );
        let mut d = Decoder::new(mt_map().clone_with(false)).with_pointer((Some(700), Some(5)));
        assert_eq!(
            feed(&mut d, &tap),
            vec![
                Input::Press { x: 700.0, y: 31.0 },
                Input::Move { x: 700.0, y: 40.0 },
                Input::Release { x: 700.0, y: 40.0 },
            ]
        );
    }

    /// Slots only: a lift lost to dropped events leaves its slot taken
    /// as down. The next `BTN_TOUCH 0` (no finger on the panel) clears it,
    /// so touches count again after one more tap at most.
    #[test]
    fn a_lost_lift_ends_at_the_next_all_fingers_up() {
        let mut d = Decoder::new(mt_map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 3),
                (EV_ABS, ABS_MT_TRACKING_ID, 1),
                (EV_ABS, ABS_MT_POSITION_X, 700),
                (EV_ABS, ABS_MT_POSITION_Y, 30),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                // Its lift lost; a new finger in slot 0: a second
                // finger, the gesture ends.
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, 2),
                (EV_ABS, ABS_MT_POSITION_X, 100),
                (EV_ABS, ABS_MT_POSITION_Y, 400),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
                // Counts again.
                (EV_ABS, ABS_MT_TRACKING_ID, 3),
                (EV_ABS, ABS_MT_POSITION_X, 200),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 700.0, y: 30.0 },
                Input::Release {
                    x: OUTSIDE,
                    y: OUTSIDE
                },
                Input::Press { x: 200.0, y: 400.0 },
                Input::Release { x: 200.0, y: 400.0 },
            ]
        );
    }

    impl Mapping {
        fn clone_with(self, mt_only: bool) -> Mapping {
            Mapping { mt_only, ..self }
        }
    }

    /// With pointer axes and slots beside them: a second finger ends the
    /// gesture without a tap, and nothing counts until every finger is up.
    #[test]
    fn pointer_axes_a_second_finger_ends_the_gesture() {
        let mut d = Decoder::new(map());
        let got = feed(
            &mut d,
            &[
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, 1),
                (EV_ABS, ABS_X, 4095),
                (EV_ABS, ABS_Y, 0),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 1),
                (EV_ABS, ABS_MT_TRACKING_ID, 2),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 0),
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_ABS, ABS_X, 100),
                SYN,
                (EV_ABS, ABS_MT_SLOT, 1),
                (EV_ABS, ABS_MT_TRACKING_ID, -1),
                (EV_KEY, BTN_TOUCH, 0),
                SYN,
                (EV_ABS, ABS_MT_TRACKING_ID, 3),
                (EV_ABS, ABS_X, 0),
                (EV_KEY, BTN_TOUCH, 1),
                SYN,
            ],
        );
        assert_eq!(
            got,
            vec![
                Input::Press { x: 799.0, y: 0.0 },
                Input::Release {
                    x: OUTSIDE,
                    y: OUTSIDE
                },
                Input::Press { x: 0.0, y: 0.0 },
            ]
        );
    }

    fn caps(f: impl FnOnce(&mut Caps)) -> Caps {
        let mut c = Caps {
            btn_touch: true,
            xy: true,
            ..Caps::default()
        };
        f(&mut c);
        c
    }

    /// `auto`: a direct touch screen first, else one with nothing of a
    /// touchpad or a tablet; never a touchpad, whatever its path.
    #[test]
    fn auto_prefers_direct_screens_and_never_takes_a_touchpad() {
        let pad = caps(|c| {
            c.pointer = true;
            c.tool_finger = true;
            c.btn_left = true;
        });
        let old_pad = caps(|c| c.tool_finger = true);
        let pen = caps(|c| c.pen = true);
        let resistive = caps(|_| {});
        let direct = caps(|c| c.direct = true);
        let mt_direct = caps(|c| {
            c.direct = true;
            c.xy = false;
            c.mt_xy = true;
        });
        assert_eq!(classify(&pad), Class::Not("a touchpad"));
        assert_eq!(classify(&old_pad), Class::Not("a touchpad"));
        assert_eq!(classify(&pen), Class::Not("a pen tablet"));
        assert_eq!(classify(&resistive), Class::Maybe);
        assert_eq!(classify(&direct), Class::Screen);
        assert_eq!(classify(&mt_direct), Class::Screen);
        assert!(matches!(classify(&Caps::default()), Class::Not(_)));
        let d = |n: u32, c: Caps| {
            (
                PathBuf::from(format!("/dev/input/event{n}")),
                format!("dev{n}"),
                c,
            )
        };
        // A touchpad first by path, a direct screen later: the screen.
        let f = pick(&[d(0, pad), d(1, resistive), d(5, direct)]).unwrap();
        assert_eq!(f.path, PathBuf::from("/dev/input/event5"));
        assert!(f.direct);
        // No direct screen: the resistive panel, not the touchpad.
        let f = pick(&[d(3, resistive), d(0, pad), d(1, pen)]).unwrap();
        assert_eq!(f.name, "dev3");
        assert!(!f.direct);
        // Only a touchpad and a tablet: nothing.
        assert_eq!(pick(&[d(0, pad), d(1, old_pad), d(2, pen)]), None);
        assert_eq!(pick(&[]), None);
    }

    /// A scripted device: each fetch hands one batch; then it fails.
    struct Script(VecDeque<Vec<(u16, u16, i32)>>);

    impl Events for Script {
        fn fetch(&mut self, out: &mut Vec<(u16, u16, i32)>) -> std::io::Result<()> {
            match self.0.pop_front() {
                Some(b) => {
                    out.extend(b);
                    Ok(())
                }
                None => Err(std::io::Error::other("No such device")),
            }
        }
    }

    fn opened(what: &str, batches: Vec<Vec<(u16, u16, i32)>>) -> Opened {
        Opened {
            events: Box::new(Script(batches.into())),
            map: map(),
            slot: 0,
            pointer: (None, None),
            what: what.into(),
        }
    }

    /// The reader in virtual time: a device that fails while a finger is
    /// down (the finger lifts outside the display, then there is no touch
    /// input), nothing found for a while (said once), then the device
    /// back under another path (touch input again, its touches read).
    #[test]
    fn the_reader_follows_a_device_that_goes_and_comes_back() {
        use crate::touch::ToTouch;
        let clock = kiseki_time::World::new(1);
        let touches = Touches::new(&clock);
        let press = vec![
            (EV_ABS, ABS_X, 0),
            (EV_ABS, ABS_Y, 0),
            (EV_KEY, BTN_TOUCH, 1),
            SYN,
        ];
        let lift = vec![(EV_KEY, BTN_TOUCH, 0), SYN];
        let mut script: VecDeque<Option<Result<Opened, String>>> = VecDeque::new();
        script.push_back(Some(Ok(opened(
            "/dev/input/event1 (panel)",
            vec![press.clone()],
        ))));
        for _ in 0..3 {
            script.push_back(Some(Err("no touch screen found".into())));
        }
        script.push_back(Some(Ok(opened(
            "/dev/input/event7 (panel)",
            vec![press, lift],
        ))));
        script.push_back(None);
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = said.clone();
        let t2 = touches.clone();
        let c2 = clock.clone();
        let started = clock.now();
        clock
            .spawn("reader", move || {
                read_loop(
                    &c2,
                    || script.pop_front().flatten(),
                    &t2,
                    |m| s2.lock().unwrap().push(m),
                )
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(
            clock.elapsed(started) >= Duration::from_secs(5),
            "a second between tries"
        );
        let p = Input::Press { x: 0.0, y: 0.0 };
        let out = Input::Release {
            x: OUTSIDE,
            y: OUTSIDE,
        };
        assert_eq!(
            touches.drain(),
            vec![
                ToTouch::Device(true),
                ToTouch::Input(p),
                ToTouch::Input(out),
                ToTouch::Device(false),
                ToTouch::Device(true),
                ToTouch::Input(p),
                ToTouch::Input(Input::Release { x: 0.0, y: 0.0 }),
                ToTouch::Device(false),
            ]
        );
        let said = said.lock().unwrap().clone();
        assert_eq!(
            said,
            vec![
                Note::Reading("/dev/input/event1 (panel)".into()),
                Note::Failed("/dev/input/event1 (panel): No such device".into()),
                Note::Failed("no touch screen found".into()),
                Note::Reading("/dev/input/event7 (panel)".into()),
                Note::Failed("/dev/input/event7 (panel): No such device".into()),
            ]
        );
    }

    /// The reader panics (a fault in it, or in the device's crate): the
    /// touch thread hears that there is no touch input.
    #[test]
    fn a_panic_on_the_reader_says_there_is_no_touch_input() {
        use crate::touch::ToTouch;
        let clock = kiseki_time::World::new(1);
        let touches = Touches::new(&clock);
        let t2 = touches.clone();
        let c2 = clock.clone();
        struct Faulty;
        impl Events for Faulty {
            fn fetch(&mut self, _out: &mut Vec<(u16, u16, i32)>) -> std::io::Result<()> {
                panic!("a fault in the reader")
            }
        }
        let mut dev = Some(Opened {
            events: Box::new(Faulty),
            ..opened("/dev/input/event1 (panel)", vec![])
        });
        let r = clock
            .spawn("reader", move || {
                read_loop(&c2, || dev.take().map(Ok), &t2, |_| {})
            })
            .unwrap()
            .join();
        assert!(r.is_err(), "it panicked");
        assert_eq!(
            touches.drain(),
            vec![ToTouch::Device(true), ToTouch::Device(false)]
        );
    }
}
