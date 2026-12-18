// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The two taps of the emergency stop (proposal section 8): which touch
//! arms the stop, which one fires it, and when it disarms. Pure: the
//! caller gives every touch and the instant, and acts on what comes
//! back (the touch thread, [`crate::touch`]).
//!
//! The rules, each with its tests below:
//! - a *tap* is a finger that goes down inside the stop and lifts inside
//!   it without having left it; a finger that slides onto the stop, or
//!   off it, is no tap;
//! - a tap while disarmed arms the stop for [`ARMED_FOR`] from its lift
//!   and sends nothing;
//! - a stop is sent only by a tap whose finger went down while armed and
//!   lifted while still armed, within the same window: one `estop`, at
//!   the lift. The window then starts again from that tap, so each
//!   further tap within it fires once more; one tap never fires twice;
//! - the window is [`ARMED_FOR`] from the tap that armed (or fired),
//!   whatever a finger does: a finger held on the stop does not keep it
//!   armed. At exactly 3 s it is disarmed, and the finger still down
//!   then does nothing at its lift (neither fires nor arms);
//! - the stop disarms at once when a finger goes down anywhere else, and
//!   when the touch thread disarms it ([`StopTaps::disarm`]: the screen
//!   turned off, the touch device was lost). Every disarm also voids the
//!   finger then down on the stop: its lift does nothing;
//! - a finger that went down on the stop and then slid off neither fires
//!   nor disarms: the window keeps running;
//! - touches outside the stop are handed on to the screens; touches on
//!   the stop never are;
//! - a second finger going down before the first lifted (single touch
//!   only) ends the first finger's gesture without a tap.
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use crate::platform::Input;

/// How long the stop stays armed after a tap (decided by the user, U10).
pub const ARMED_FOR: Duration = Duration::from_secs(3);

/// A rectangle in display pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Area {
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Area {
    /// `(x, y)` lies inside (the left and top edges included, the right
    /// and bottom ones not). An empty or non-finite area holds nothing.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && x >= self.x
            && y >= self.y
            && x < self.x + self.w
            && y < self.y + self.h
    }
}

/// What one touch, or the time passing, did to the stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tap {
    /// The touch is not the stop's: hand it to the screens.
    Forward(Input),
    /// A first tap: armed until the instant given. Nothing is sent.
    Armed {
        /// The end of the window.
        until: Instant,
    },
    /// A tap while armed: send one `estop` now. Armed again until the
    /// instant given.
    Fire {
        /// The end of the new window.
        until: Instant,
    },
    /// No longer armed (a touch elsewhere, or the window passed).
    Disarmed,
}

/// The finger now down, if any.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Gesture {
    /// No finger down.
    None,
    /// Went down inside the stop.
    OnStop {
        /// The stop was armed when it went down, and has not been
        /// disarmed since.
        armed_at_press: bool,
        /// No tap, whatever happens next: it left the stop, or the
        /// arming it went down under ended.
        void: bool,
    },
    /// Went down elsewhere: it belongs to the screens.
    Elsewhere,
}

/// The stop's two taps.
#[derive(Debug, Clone, PartialEq)]
pub struct StopTaps {
    area: Area,
    gesture: Gesture,
    /// The instant of the last tap that armed or fired, while armed.
    last: Option<Instant>,
}

impl Default for StopTaps {
    fn default() -> Self {
        StopTaps::new()
    }
}

impl StopTaps {
    /// Disarmed, with no stop on the display yet (every touch is
    /// forwarded until [`StopTaps::set_area`]).
    pub fn new() -> StopTaps {
        StopTaps {
            area: Area::default(),
            gesture: Gesture::None,
            last: None,
        }
    }

    /// Where the stop is drawn (the screens say it after each layout).
    pub fn set_area(&mut self, a: Area) {
        self.area = a;
    }

    /// Where the stop is taken to be.
    pub fn area(&self) -> Area {
        self.area
    }

    /// Armed now: a tap that starts now fires.
    pub fn armed(&self) -> bool {
        self.last.is_some()
    }

    /// The end of the window, while armed: the instant
    /// [`StopTaps::tick`] must be called at. A finger held down never
    /// moves it.
    pub fn deadline(&self) -> Option<Instant> {
        self.last.map(|l| l + ARMED_FOR)
    }

    /// End the arming: a finger now down on the stop that went down
    /// armed can no longer fire, nor arm (its tap is void).
    fn end_arming(&mut self) -> Option<Tap> {
        self.last.take()?;
        if let Gesture::OnStop {
            armed_at_press,
            void,
        } = &mut self.gesture
            && *armed_at_press
        {
            *armed_at_press = false;
            *void = true;
        }
        Some(Tap::Disarmed)
    }

    /// The time passing: [`Tap::Disarmed`] when the window has ended.
    pub fn tick(&mut self, now: Instant) -> Option<Tap> {
        match self.deadline() {
            Some(end) if now >= end => self.end_arming(),
            _ => None,
        }
    }

    /// Disarm from outside (the screen turned off, the touch device was
    /// lost). A finger now down on the stop that went down armed does
    /// nothing at its lift.
    pub fn disarm(&mut self) -> Option<Tap> {
        self.end_arming()
    }

    /// One touch at `now`: what it does, in order (a passed window is
    /// said first).
    pub fn touch(&mut self, i: Input, now: Instant) -> Vec<Tap> {
        let mut out: Vec<Tap> = self.tick(now).into_iter().collect();
        match i {
            Input::Press { x, y } => {
                // A second finger: the first one's gesture ends, no tap.
                // A finger the screens had gets its lift first.
                if self.gesture == Gesture::Elsewhere {
                    out.push(Tap::Forward(Input::Release { x, y }));
                }
                if self.area.contains(x, y) {
                    self.gesture = Gesture::OnStop {
                        armed_at_press: self.last.is_some(),
                        void: false,
                    };
                } else {
                    self.gesture = Gesture::Elsewhere;
                    if self.last.take().is_some() {
                        out.push(Tap::Disarmed);
                    }
                    out.push(Tap::Forward(i));
                }
            }
            Input::Move { x, y } => match &mut self.gesture {
                Gesture::OnStop { void, .. } => {
                    if !self.area.contains(x, y) {
                        *void = true;
                    }
                }
                Gesture::Elsewhere => out.push(Tap::Forward(i)),
                // A move with no finger down (a preview's mouse): the
                // screens' hover, never the stop's.
                Gesture::None => {
                    if !self.area.contains(x, y) {
                        out.push(Tap::Forward(i));
                    }
                }
            },
            Input::Release { x, y } => {
                let g = std::mem::replace(&mut self.gesture, Gesture::None);
                match g {
                    Gesture::OnStop {
                        armed_at_press,
                        void,
                    } => {
                        // The window has been looked at above (`tick`): a
                        // finger that went down armed is void by now if
                        // the window ended while it was down.
                        if !void && self.area.contains(x, y) {
                            let until = now + ARMED_FOR;
                            self.last = Some(now);
                            if armed_at_press {
                                out.push(Tap::Fire { until });
                            } else {
                                out.push(Tap::Armed { until });
                            }
                        }
                    }
                    Gesture::Elsewhere => out.push(Tap::Forward(i)),
                    // A lift with no finger down: the screens' if it is
                    // theirs, else nothing.
                    Gesture::None => {
                        if !self.area.contains(x, y) {
                            out.push(Tap::Forward(i));
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const STOP: Area = Area {
        x: 660.0,
        y: 6.0,
        w: 132.0,
        h: 52.0,
    };

    fn t0() -> Instant {
        kiseki_time::World::new(1).now()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn taps() -> StopTaps {
        let mut s = StopTaps::new();
        s.set_area(STOP);
        s
    }

    const ON: (f32, f32) = (700.0, 30.0);
    const OFF: (f32, f32) = (200.0, 200.0);

    fn down(p: (f32, f32)) -> Input {
        Input::Press { x: p.0, y: p.1 }
    }
    fn mv(p: (f32, f32)) -> Input {
        Input::Move { x: p.0, y: p.1 }
    }
    fn up(p: (f32, f32)) -> Input {
        Input::Release { x: p.0, y: p.1 }
    }

    /// A whole tap on the stop: press and lift at `at`.
    fn tap(s: &mut StopTaps, at: Instant) -> Vec<Tap> {
        let mut v = s.touch(down(ON), at);
        v.extend(s.touch(up(ON), at));
        v
    }

    fn fires(v: &[Tap]) -> usize {
        v.iter().filter(|t| matches!(t, Tap::Fire { .. })).count()
    }

    #[test]
    fn areas() {
        assert!(STOP.contains(660.0, 6.0));
        assert!(!STOP.contains(792.0, 30.0), "right edge is outside");
        assert!(!STOP.contains(700.0, 58.0), "bottom edge is outside");
        assert!(!STOP.contains(659.9, 30.0));
        assert!(!Area::default().contains(0.0, 0.0));
        assert!(!STOP.contains(f32::NAN, 30.0));
    }

    #[test]
    fn the_first_tap_arms_and_sends_nothing() {
        let t = t0();
        let mut s = taps();
        assert_eq!(s.touch(down(ON), t), vec![], "the press does nothing");
        assert!(!s.armed());
        assert_eq!(
            s.touch(up(ON), t + ms(80)),
            vec![Tap::Armed {
                until: t + ms(80) + ARMED_FOR
            }]
        );
        assert!(s.armed());
        assert_eq!(s.deadline(), Some(t + ms(80) + ARMED_FOR));
    }

    #[test]
    fn the_second_tap_fires_at_its_lift() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        assert_eq!(s.touch(down(ON), t + ms(500)), vec![]);
        assert_eq!(
            s.touch(up(ON), t + ms(600)),
            vec![Tap::Fire {
                until: t + ms(600) + ARMED_FOR
            }]
        );
    }

    /// The window's edge: a press 1 ms before 3 s fires; a press at 3 s
    /// arms again.
    #[test]
    fn the_window_edge_at_three_seconds() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        assert_eq!(s.tick(t + ms(2999)), None);
        assert!(s.armed());
        assert_eq!(fires(&tap(&mut s, t + ms(2999))), 1);

        let mut s = taps();
        tap(&mut s, t);
        assert_eq!(s.tick(t + ARMED_FOR), Some(Tap::Disarmed));
        assert!(!s.armed());
        assert_eq!(s.tick(t + ARMED_FOR + ms(1)), None, "said once");

        // Without a tick in between, the touch itself says it first.
        let mut s = taps();
        tap(&mut s, t);
        let v = tap(&mut s, t + ARMED_FOR);
        assert_eq!(
            v,
            vec![
                Tap::Disarmed,
                Tap::Armed {
                    until: t + ARMED_FOR + ARMED_FOR
                }
            ]
        );
    }

    #[test]
    fn a_touch_elsewhere_disarms_at_once_and_is_forwarded() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        assert_eq!(
            s.touch(down(OFF), t + ms(100)),
            vec![Tap::Disarmed, Tap::Forward(down(OFF))]
        );
        assert!(!s.armed());
        assert_eq!(s.touch(up(OFF), t + ms(150)), vec![Tap::Forward(up(OFF))]);
        // The next tap arms again, it does not fire.
        let v = tap(&mut s, t + ms(300));
        assert!(matches!(v[..], [Tap::Armed { .. }]), "{v:?}");
    }

    #[test]
    fn touches_elsewhere_are_forwarded_and_the_stops_are_not() {
        let t = t0();
        let mut s = taps();
        assert_eq!(s.touch(down(OFF), t), vec![Tap::Forward(down(OFF))]);
        assert_eq!(
            s.touch(mv((210.0, 200.0)), t),
            vec![Tap::Forward(mv((210.0, 200.0)))]
        );
        assert_eq!(s.touch(up(OFF), t), vec![Tap::Forward(up(OFF))]);
        let v = tap(&mut s, t + ms(10));
        assert!(v.iter().all(|x| !matches!(x, Tap::Forward(_))), "{v:?}");
    }

    /// Down on the stop, slid off, lifted outside: no tap. It does not
    /// fire, and it neither arms nor disarms.
    #[test]
    fn sliding_off_the_stop_is_no_tap() {
        let t = t0();
        let mut s = taps();
        s.touch(down(ON), t);
        s.touch(mv(OFF), t + ms(50));
        assert_eq!(s.touch(up(OFF), t + ms(100)), vec![]);
        assert!(!s.armed());
        // While armed: no fire, still armed.
        tap(&mut s, t + ms(200));
        s.touch(down(ON), t + ms(300));
        s.touch(mv(OFF), t + ms(350));
        assert_eq!(s.touch(up(OFF), t + ms(400)), vec![]);
        assert!(s.armed());
        // Off and back on before the lift: still no tap.
        s.touch(down(ON), t + ms(500));
        s.touch(mv(OFF), t + ms(520));
        s.touch(mv(ON), t + ms(540));
        assert_eq!(s.touch(up(ON), t + ms(560)), vec![]);
        assert!(s.armed(), "the window keeps running");
        assert_eq!(s.deadline(), Some(t + ms(200) + ARMED_FOR));
    }

    /// Down elsewhere, slid onto the stop, lifted there: no tap; the
    /// screens get the whole gesture.
    #[test]
    fn sliding_onto_the_stop_is_no_tap() {
        let t = t0();
        let mut s = taps();
        s.touch(down(OFF), t);
        assert_eq!(s.touch(mv(ON), t), vec![Tap::Forward(mv(ON))]);
        assert_eq!(s.touch(up(ON), t), vec![Tap::Forward(up(ON))]);
        assert!(!s.armed());
        // Armed first: the press elsewhere disarms; the lift on the stop
        // does not fire.
        tap(&mut s, t + ms(100));
        s.touch(down(OFF), t + ms(200));
        s.touch(mv(ON), t + ms(220));
        let v = s.touch(up(ON), t + ms(240));
        assert_eq!(fires(&v), 0);
        assert!(!s.armed());
    }

    /// A finger that went down while armed fires only if it lifts within
    /// the window: held past it, the arming ends (the stop says so at
    /// once) and the lift does nothing, neither fires nor arms.
    #[test]
    fn a_held_press_expires_with_the_arming() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        s.touch(down(ON), t + ms(2900));
        assert_eq!(
            s.deadline(),
            Some(t + ARMED_FOR),
            "a held finger never extends it"
        );
        assert_eq!(s.tick(t + ms(2999)), None);
        assert_eq!(s.tick(t + ARMED_FOR), Some(Tap::Disarmed));
        assert!(!s.armed());
        assert_eq!(
            s.touch(up(ON), t + ms(3400)),
            vec![],
            "neither fires nor arms"
        );
        assert!(!s.armed());
        assert_eq!(s.deadline(), None);
        // The same without a tick between: the lift says the window ended
        // first, and does nothing else.
        let mut s = taps();
        tap(&mut s, t);
        s.touch(down(ON), t + ms(2900));
        assert_eq!(s.touch(up(ON), t + ms(3_600_000)), vec![Tap::Disarmed]);
        assert!(!s.armed());
        // Lifted within the window: fires.
        let mut s = taps();
        tap(&mut s, t);
        s.touch(down(ON), t + ms(2900));
        assert_eq!(
            s.touch(up(ON), t + ms(2999)),
            vec![Tap::Fire {
                until: t + ms(2999) + ARMED_FOR
            }]
        );
        // Held and slid off past the window: disarmed, no tap.
        let mut s = taps();
        tap(&mut s, t);
        s.touch(down(ON), t + ms(2900));
        assert_eq!(s.touch(mv(OFF), t + ms(3500)), vec![Tap::Disarmed]);
        assert_eq!(s.touch(up(OFF), t + ms(4000)), vec![]);
        assert!(!s.armed());
    }

    /// A disarm from outside (the screen off, the touch device lost) while
    /// a finger that went down armed is held: its lift does nothing.
    #[test]
    fn a_disarm_voids_the_finger_down() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        s.touch(down(ON), t + ms(500));
        assert_eq!(s.disarm(), Some(Tap::Disarmed));
        assert_eq!(s.touch(up(ON), t + ms(600)), vec![], "no fire, no arming");
        assert!(!s.armed());
        // The next tap arms again.
        let v = tap(&mut s, t + ms(700));
        assert!(matches!(v[..], [Tap::Armed { .. }]), "{v:?}");
        // A finger that went down disarmed is not touched by a disarm:
        // its lift arms.
        let mut s = taps();
        s.touch(down(ON), t);
        assert_eq!(s.disarm(), None);
        let v = s.touch(up(ON), t + ms(50));
        assert!(matches!(v[..], [Tap::Armed { .. }]), "{v:?}");
    }

    /// A press that comes at or after the window's end is a first tap,
    /// even if the stop was armed when the previous one ended.
    #[test]
    fn a_press_after_the_window_arms_again() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        let mut v = s.touch(down(ON), t + ms(3000));
        v.extend(s.touch(up(ON), t + ms(3100)));
        assert_eq!(
            v,
            vec![
                Tap::Disarmed,
                Tap::Armed {
                    until: t + ms(3100) + ARMED_FOR
                }
            ]
        );
    }

    /// Each further tap within the window of the one before fires once:
    /// one tap, one fire, never two.
    #[test]
    fn every_further_tap_fires_once() {
        let t = t0();
        let mut s = taps();
        let mut n = 0;
        let mut at = t;
        let first = tap(&mut s, at);
        assert_eq!(fires(&first), 0);
        for _ in 0..10 {
            at += ms(2500);
            let v = tap(&mut s, at);
            assert_eq!(fires(&v), 1, "{v:?}");
            n += 1;
        }
        assert_eq!(n, 10);
        // Fast taps too.
        for i in 1..20 {
            assert_eq!(fires(&tap(&mut s, at + ms(40 * i))), 1);
        }
    }

    /// A lift without its press (lost, or a press that went to another
    /// gesture) never fires; a press alone never fires.
    #[test]
    fn a_lift_or_a_press_alone_never_fires() {
        let t = t0();
        let mut s = taps();
        tap(&mut s, t);
        assert_eq!(s.touch(up(ON), t + ms(100)), vec![]);
        for i in 0..5 {
            let v = s.touch(down(ON), t + ms(200 + i));
            assert_eq!(fires(&v), 0);
        }
        assert!(s.armed());
    }

    /// A second finger going down before the first lifted: the first
    /// gesture ends without a tap; the second one counts on its own.
    #[test]
    fn multi_touch_a_second_press_ends_the_first_gesture() {
        let t = t0();
        let mut s = taps();
        // Down on the stop, then a second finger down on the stop: the
        // first press is dropped; the lift of the second is the tap.
        s.touch(down(ON), t);
        s.touch(down((710.0, 20.0)), t + ms(10));
        let v = s.touch(up((710.0, 20.0)), t + ms(20));
        assert!(matches!(v[..], [Tap::Armed { .. }]), "{v:?}");
        // Armed; a finger down on the stop, then a second elsewhere:
        // disarms, no fire at any lift.
        s.touch(down(ON), t + ms(100));
        let v = s.touch(down(OFF), t + ms(110));
        assert_eq!(v, vec![Tap::Disarmed, Tap::Forward(down(OFF))]);
        let v = s.touch(up(ON), t + ms(120));
        assert_eq!(fires(&v), 0);
        // A finger elsewhere, then one on the stop: the screens get a lift
        // for their finger; the stop's finger counts.
        let mut s = taps();
        s.touch(down(OFF), t);
        let v = s.touch(down(ON), t + ms(10));
        assert_eq!(v, vec![Tap::Forward(up(ON))]);
        let v = s.touch(up(ON), t + ms(20));
        assert!(matches!(v[..], [Tap::Armed { .. }]), "{v:?}");
    }

    /// Before the screens say where the stop is, nothing is the stop's.
    #[test]
    fn with_no_stop_known_everything_is_forwarded() {
        let t = t0();
        let mut s = StopTaps::new();
        assert_eq!(s.touch(down(ON), t), vec![Tap::Forward(down(ON))]);
        assert_eq!(s.touch(up(ON), t), vec![Tap::Forward(up(ON))]);
        assert!(!s.armed());
    }

    /// The stop moved (a new layout) between the press and the lift: the
    /// lift is judged against where the stop is now.
    #[test]
    fn a_new_area_applies_at_once() {
        let t = t0();
        let mut s = taps();
        s.touch(down(ON), t);
        s.set_area(Area {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        });
        assert_eq!(s.touch(up(ON), t), vec![]);
        assert!(!s.armed());
    }

    #[test]
    fn disarm_from_outside() {
        let t = t0();
        let mut s = taps();
        assert_eq!(s.disarm(), None);
        tap(&mut s, t);
        assert_eq!(s.disarm(), Some(Tap::Disarmed));
        assert!(!s.armed());
    }

    /// Exhaustive over short sequences of presses, moves and lifts on
    /// and off the stop, held fingers (steps of 0 and 1.6 s, so a finger
    /// can be held past the window), the window passing and disarms from
    /// outside. Each lift on the stop is checked against the rule, both
    /// ways: it fires if and only if its finger went down on the stop
    /// while armed, never left it, saw no disarm since, and lifts while
    /// still armed; it arms if and only if its finger went down disarmed
    /// and never left. The stop is armed exactly while within
    /// [`ARMED_FOR`] of the last tap that armed or fired.
    #[test]
    fn exhaustive_a_stop_needs_a_press_and_a_lift_both_armed() {
        #[derive(Clone, Copy)]
        enum Ev {
            In(Input),
            Tick,
            Disarm,
        }
        let t = t0();
        let alphabet: [Ev; 8] = [
            Ev::In(down(ON)),
            Ev::In(mv(ON)),
            Ev::In(up(ON)),
            Ev::In(down(OFF)),
            Ev::In(mv(OFF)),
            Ev::In(up(OFF)),
            Ev::Tick,
            Ev::Disarm,
        ];
        let steps = [0u64, 1600];
        let n = alphabet.len() * steps.len();
        let len = 5;
        let mut checked_lifts = 0usize;
        for mut code in 0..n.pow(len as u32) {
            let mut s = taps();
            let mut now = t;
            // What the test knows: the end of the window, and the finger
            // down on the stop (armed when it went down, still clean).
            let mut until: Option<Instant> = None;
            let mut finger: Option<(bool, bool)> = None;
            for _ in 0..len {
                let c = code % n;
                code /= n;
                let ev = alphabet[c % alphabet.len()];
                now += ms(steps[c / alphabet.len()]);
                let armed_now = until.is_some_and(|u| now < u);
                let v = match ev {
                    Ev::In(i) => s.touch(i, now),
                    Ev::Tick => s.tick(now).into_iter().collect(),
                    Ev::Disarm => s.disarm().into_iter().collect(),
                };
                assert!(fires(&v) <= 1, "{v:?}");
                let armed_out = v.iter().filter(|x| matches!(x, Tap::Armed { .. })).count();
                let disarmed = v.contains(&Tap::Disarmed);
                // A disarm says so once, and only when it was armed.
                if disarmed {
                    assert!(until.is_some(), "{v:?}");
                    if let Some((true, clean)) = &mut finger {
                        *clean = false;
                    }
                }
                match ev {
                    Ev::In(Input::Release { x, y }) if (x, y) == ON => {
                        checked_lifts += 1;
                        let want_fire = matches!(finger, Some((true, true))) && armed_now;
                        let want_arm = matches!(finger, Some((false, true)));
                        assert_eq!(fires(&v) == 1, want_fire, "lift: {v:?}");
                        assert_eq!(armed_out == 1, want_arm, "lift: {v:?}");
                        finger = None;
                    }
                    Ev::In(Input::Release { .. }) => {
                        assert_eq!(fires(&v) + armed_out, 0, "{v:?}");
                        finger = None;
                    }
                    Ev::In(Input::Press { x, y }) => {
                        assert_eq!(fires(&v) + armed_out, 0, "{v:?}");
                        finger = ((x, y) == ON).then_some((armed_now, true));
                    }
                    Ev::In(Input::Move { x, y }) => {
                        assert_eq!(fires(&v) + armed_out, 0, "{v:?}");
                        if (x, y) != ON
                            && let Some((_, clean)) = &mut finger
                        {
                            *clean = false;
                        }
                    }
                    Ev::Tick | Ev::Disarm => {
                        assert_eq!(fires(&v) + armed_out, 0, "{v:?}");
                    }
                }
                // The window as the outputs say it.
                if disarmed {
                    until = None;
                }
                for x in &v {
                    if let Tap::Armed { until: u } | Tap::Fire { until: u } = x {
                        assert_eq!(*u, now + ARMED_FOR);
                        until = Some(*u);
                    }
                }
                // Armed exactly while within the window (a window that
                // ended without a touch or tick is said at the next one).
                if !matches!(ev, Ev::Disarm) {
                    assert_eq!(s.armed(), until.is_some_and(|u| now < u), "{v:?}");
                }
                if matches!(ev, Ev::Disarm) {
                    assert!(!s.armed());
                    until = None;
                }
            }
        }
        assert!(checked_lifts > 100_000, "{checked_lifts}");
    }
}
