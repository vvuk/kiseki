// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a session set on the heaters and fans, so that its end leaves none
//! of them higher than it asked for.
//!
//! `M104`, `M140`, `M106` and their named forms are queued with the motion,
//! and a planned stop ([`Machine::stop_motion`]) drops what has not run
//! yet: an accepted `M104 S0` would be lost and the heater stay on. So
//! every target queued is followed by a marker of its own; one whose marker
//! never ran was dropped, and is applied at the end if it is lower than
//! what is set by then (never a raise).
//!
//! When whoever drove the session is gone, the heaters it raised are turned
//! off as well, unless somebody else has set them since.

use crate::Command;
use kiseki_machine::{Machine, MachineError, State};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The outputs a session has set ([`crate::Interpreter::outputs`]).
#[derive(Debug, Clone, Default)]
pub struct Outputs {
    heaters: BTreeMap<String, Output>,
    fans: BTreeMap<String, Output>,
}

/// A heater target the session's driver set beside its operations.
#[derive(Debug, Clone, Copy)]
pub struct Beside {
    /// The last one, °C.
    pub target: f64,
    /// It or one before it was a raise.
    pub raised: bool,
    /// When it was set.
    pub at: Instant,
}

/// One output: a heater's target, °C, or a fan's duty.
#[derive(Debug, Clone, Default)]
struct Output {
    /// The session's last value that took effect, and when.
    set: Option<(f64, Instant)>,
    /// One that took effect was a raise.
    raised: bool,
    /// Queued values: the value, whether it raises, and its marker:
    /// when it took effect.
    queued: VecDeque<(f64, bool, Arc<OnceLock<Instant>>)>,
}

impl Output {
    /// Take in what has run. One before it that has not was dropped (the
    /// queue keeps the order), and the later value replaced it.
    fn settle(&mut self) {
        let ran = self
            .queued
            .iter()
            .rposition(|q| q.2.get().is_some())
            .map_or(0, |i| i + 1);
        for (v, raise, marker) in self.queued.drain(..ran).collect::<Vec<_>>() {
            if let Some(at) = marker.get() {
                self.applied(v, raise, *at);
            }
        }
    }

    fn applied(&mut self, v: f64, raise: bool, at: Instant) {
        self.set = Some((v, at));
        self.raised |= raise;
    }

    /// The last value that was dropped with the motion, if it is below
    /// `present`.
    fn lost(&self, present: f64) -> Option<f64> {
        self.queued.back().map(|q| q.0).filter(|v| *v < present)
    }
}

/// A command that sets an output, seen before it runs.
pub(crate) struct Setting {
    fan: bool,
    name: String,
    value: f64,
    /// Above what is set or queued before it.
    raise: bool,
    /// Set at once, not at its print time.
    now: bool,
    /// When the command began.
    at: Instant,
}

fn target(m: &Machine, heater: &str) -> Option<f64> {
    let t = m.temperatures();
    t.iter().find(|h| h.name == heater).map(|h| h.target)
}

fn duty(m: &Machine, fan: &str) -> Option<f64> {
    m.fans().iter().find(|f| f.name == fan).map(|f| f.duty)
}

impl Outputs {
    /// What `c` is about to set (`None`: nothing, or it will be refused).
    pub(crate) fn before(&self, m: &Machine, c: &Command) -> Option<Setting> {
        let (fan, name, value, now) = match c {
            Command::SetTemp {
                bed,
                target,
                wait,
                tool,
            } => {
                let name = crate::temp_heater(m, *bed, *tool).ok()?;
                (false, name, *target, wait.is_some())
            }
            Command::NamedHeater { name, target } => (false, name.clone(), *target, false),
            Command::Fan { index, duty } => (true, crate::fan_name(m, *index).ok()?, *duty, false),
            Command::NamedFan { name, duty } => (true, name.clone(), *duty, false),
            _ => return None,
        };
        let present = if fan {
            duty(m, &name)?
        } else {
            target(m, &name)?
        };
        let map = if fan { &self.fans } else { &self.heaters };
        let from = map
            .get(&name)
            .and_then(|o| o.queued.back())
            .map_or(present, |q| q.0);
        Some(Setting {
            fan,
            name,
            value,
            raise: value > from,
            now,
            at: m.clock().now(),
        })
    }

    /// `s` was accepted by the machine.
    pub(crate) fn accepted(&mut self, m: &Machine, s: Setting) -> Result<(), MachineError> {
        let map = if s.fan {
            &mut self.fans
        } else {
            &mut self.heaters
        };
        let o = map.entry(s.name).or_default();
        o.settle();
        // Not Ready: nothing is queued, it was set at once.
        if s.now || m.state() != State::Ready {
            o.applied(s.value, s.raise, s.at);
            return Ok(());
        }
        let ran = Arc::new(OnceLock::new());
        o.queued.push_back((s.value, s.raise, ran.clone()));
        let clock = m.clock().clone();
        m.queue_action(
            Duration::ZERO,
            Box::new(move |_| {
                let _ = ran.set(clock.now());
                Ok(())
            }),
        )
    }

    /// `s` failed. A wait (`M109`) may have set its target all the same.
    pub(crate) fn failed(&mut self, m: &Machine, s: Setting) {
        if s.now && target(m, &s.name) == Some(s.value) {
            let o = self.heaters.entry(s.name).or_default();
            o.settle();
            o.applied(s.value, s.raise, s.at);
        }
    }

    /// `TURN_OFF_HEATERS` ran: it also dropped every target queued before.
    pub(crate) fn heaters_off(&mut self) {
        for o in self.heaters.values_mut() {
            *o = Output::default();
        }
    }

    /// The session is over and nothing of it is queued any more. `gone`:
    /// nobody drives it any more; `beside` and `others`:
    /// [`PluginSession::beside`], [`PluginSession::others`]. Returns what
    /// was changed, in words.
    ///
    /// [`PluginSession::beside`]: crate::plugin::PluginSession::beside
    /// [`PluginSession::others`]: crate::plugin::PluginSession::others
    pub(crate) fn finish(
        mut self,
        m: &Machine,
        gone: bool,
        beside: &BTreeMap<String, Beside>,
        others: &BTreeMap<String, Instant>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for name in beside.keys() {
            self.heaters.entry(name.clone()).or_default();
        }
        for (name, mut o) in self.heaters {
            o.settle();
            let Some(present) = target(m, &name) else {
                continue;
            };
            let b = beside.get(&name);
            // The session's own last, unless somebody has set it since, be
            // it to the same target.
            let last = o.set.map(|s| s.1).max(b.map(|b| b.at));
            let theirs = others.get(&name).is_some_and(|t| Some(*t) > last);
            let raised = (o.raised || b.is_some_and(|b| b.raised))
                && !theirs
                && (o.set.is_some_and(|s| s.0 == present)
                    || b.is_some_and(|b| b.target == present));
            let want = match o.lost(present) {
                _ if gone && raised => 0.0,
                Some(v) => v,
                None => continue,
            };
            if want < present {
                out.push(match m.set_temperature(&name, want) {
                    Ok(()) if want == 0.0 => format!("heater {name} turned off"),
                    Ok(()) => format!("heater {name} set to {want} °C"),
                    Err(e) => format!("heater {name} NOT set to {want} °C: {e}"),
                });
            }
        }
        for (name, mut o) in self.fans {
            o.settle();
            if let Some(present) = duty(m, &name)
                && let Some(want) = o.lost(present)
            {
                out.push(match m.set_fan(&name, want) {
                    Ok(()) => format!("fan {name} set to {:.0} %", want * 100.0),
                    Err(e) => format!("fan {name} NOT set to {:.0} %: {e}", want * 100.0),
                });
            }
        }
        out
    }
}
