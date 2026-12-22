// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The plugin's program: it puts the motion stage of `lib.rs` on the motors
//! that the printer config names, keeps it there, and serves the commands.
//! Kiseki starts it and ends it.
//!
//! [`Plugin`] holds what should be, `Printer::stages` says what is, and
//! [`Plugin::look_after`] makes the second like the first. A command changes
//! what should be and then has `look_after` do the rest, or sets the controls
//! itself when it runs during a print.

use kiseki_ext::kiseki_api::objects::{ObjectsGetParams, ObjectsGetResult, ObjectsListResult};
use kiseki_ext::{
    Call, Command, Error, ErrorCode, Level, Next, Printer, StageGone, StageGoneBy, StageMotorState,
    StageState,
};
use lag_compensation::Lead;
use std::collections::BTreeMap;

/// The package has the plugin's name.
const PLUGIN: &str = env!("CARGO_PKG_NAME");
/// As in `plugin.kdl`.
const STAGE: &str = "lag";
const GAIN_MAX: f64 = 1.5;
/// Seconds.
const LAG_MAX: f64 = 0.01;

fn main() -> Result<(), Error> {
    let mut p = Printer::connect(PLUGIN, env!("CARGO_PKG_VERSION"))?;
    let motors = match motors(&p.option::<String>("lag")?) {
        Ok(m) => m,
        // Ending here would only make Kiseki start the program again. The
        // commands say what is wrong instead.
        Err(e) => {
            p.log(Level::Error, &e)?;
            return p.serve(move |_, _| Err(e.clone().into()));
        }
    };
    let mut plugin = Plugin {
        motors,
        gain: 1.0,
        enabled: true,
        stopped: None,
    };
    // A stage outlives the program: go on with what was set before.
    let on = on_motors(&mut p)?;
    if let Some(s) = on.first() {
        plugin.gain = control(s, "gain");
        // Off because a motor was missing: nobody had asked for that.
        plugin.enabled = control(s, "enabled") > 0.0 || !plugin.is_complete(&on);
    }
    // Wakes the loop below when one of these changes.
    let state = Some(vec!["state".to_string()]);
    p.subscribe([("machine".into(), state), (format!("ext.{PLUGIN}"), None)].into())?;
    loop {
        // No field says that nothing moves any more, so ask again.
        let waits = plugin.look_after(&mut p)?;
        let until = waits.then(|| p.last_now() + 1.0);
        match p.next_command_until(until) {
            Next::Command(c) => {
                let r = plugin.run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

/// What should be.
struct Plugin {
    /// Every motor that is to lead, by its `stepper` node's name.
    motors: BTreeMap<String, Motor>,
    gain: f64,
    enabled: bool,
    /// Why no motor leads until `LAG_ENABLE`: a stage broke its limits or was
    /// taken off by hand, or a motor cannot have one.
    stopped: Option<String>,
}

struct Motor {
    /// Seconds, more than 0.
    lag: f64,
    /// The stage on the motor is this program's. One that was there before
    /// may have another lag, or be of an older build.
    placed: bool,
}

/// The lag of a motor, if it is a possible one.
fn checked(lag: f64) -> Result<f64, String> {
    match (0.0..=LAG_MAX).contains(&lag) {
        true => Ok(lag),
        false => Err(format!(
            "the lag {lag} is outside 0 to {LAG_MAX}. It is in seconds: 2 ms is 0.002"
        )),
    }
}

/// The option `lag`: `stepper-x=0.0008 stepper-y=0.001`.
fn motors(option: &str) -> Result<BTreeMap<String, Motor>, String> {
    let mut motors = BTreeMap::new();
    for word in option.split_whitespace() {
        let bad = |why: &str| format!("option `lag`: `{word}`: {why}");
        let (name, lag) = word
            .split_once('=')
            .ok_or_else(|| bad("write <stepper>=<seconds>"))?;
        let lag = lag.parse().map_err(|_| bad("the lag is not a number"))?;
        let lag = checked(lag).map_err(|e| bad(&e))?;
        let motor = Motor { lag, placed: false };
        if motors.insert(name.to_string(), motor).is_some() {
            return Err(bad("this stepper is named twice"));
        }
    }
    motors.retain(|_, m| m.lag > 0.0);
    Ok(motors)
}

/// The stage as Kiseki knows it: what is.
fn stage_now(p: &mut Printer) -> Result<StageState, Error> {
    let stage = p.stages()?.into_iter().find(|s| s.name == STAGE);
    stage.ok_or_else(|| format!("the manifest has no stage {STAGE}").into())
}

/// The motors that have it.
fn on_motors(p: &mut Printer) -> Result<Vec<StageMotorState>, Error> {
    stage_now(p).map(|s| s.motors)
}

fn has(on: &[StageMotorState], motor: &str) -> bool {
    on.iter().any(|s| s.motor == motor)
}

fn control(s: &StageMotorState, name: &str) -> f64 {
    s.controls.get(name).copied().unwrap_or(1.0)
}

/// Put the stage on a motor, or take it off when the lag is 0. Kiseki does
/// either only while nothing moves. The stage begins switched off:
/// [`Plugin::set_controls`] switches all of them on together.
fn place(p: &mut Printer, motor: &str, lag: f64) -> Result<(), Error> {
    if lag == 0.0 {
        return p.clear_stage(STAGE, motor);
    }
    let params = stage(p, motor, lag)?.to_params();
    // No `reference_epoch`: the stage does not use the position. The lag as
    // its tag, for the status after a new start of this program.
    let controls = [("enabled", 0.0)];
    p.configure_stage(STAGE, motor, &params, &controls, None, &lag.to_string())
}

impl Plugin {
    /// Compare what is with what should be, and put right what differs. The
    /// stage is gone after a new start of the machine, and off after it broke
    /// its limits. Returns whether to look again soon.
    fn look_after(&mut self, p: &mut Printer) -> Result<bool, Error> {
        let StageState {
            motors: on, gone, ..
        } = stage_now(p)?;
        let is_broken =
            |s: &&StageMotorState| s.muted.is_some() && self.motors.contains_key(&s.motor);
        let broken = on.iter().find(is_broken);
        if let (Some(s), None) = (broken, &self.stopped) {
            let why = s.last_violation.as_deref().unwrap_or("no reason given");
            self.stop(p, format!("{}: it broke its limits: {why}", s.motor))?;
        }
        // The owner of the printer has the last word.
        let by_hand =
            |g: &&StageGone| g.by == StageGoneBy::Client && self.motors.contains_key(&g.motor);
        if let (Some(g), None) = (gone.iter().find(by_hand), &self.stopped) {
            self.stop(p, format!("{}: its stage was taken off by hand", g.motor))?;
        }
        let state = p.objects().get("machine").map(|m| &m["state"]);
        let is_up = state.is_some_and(|s| s == "configured" || s == "ready");
        let waits = is_up && self.stopped.is_none() && self.place_all(p, &on)?;
        match self.set_controls(p) {
            // The machine went away meanwhile.
            Err(Error::Api(_)) => Ok(true),
            r => r.map(|()| waits),
        }
    }

    /// Put the stage on every motor that has none of this program's, and
    /// take it off those that should have none. Returns whether something is
    /// left to do later.
    fn place_all(&mut self, p: &mut Printer, on: &[StageMotorState]) -> Result<bool, Error> {
        for (name, m) in &mut self.motors {
            m.placed &= has(on, name);
        }
        let extra = on.iter().map(|s| s.motor.clone());
        let extra = extra.filter(|name| !self.motors.contains_key(name));
        let missing = self.motors.iter().filter(|(_, m)| !m.placed);
        let missing = missing.map(|(name, m)| (name.clone(), m.lag));
        let todo: Vec<_> = extra.map(|name| (name, 0.0)).chain(missing).collect();
        let mut refused = Vec::new();
        for (name, lag) in todo {
            match place(p, &name, lag) {
                Ok(()) => {
                    if let Some(m) = self.motors.get_mut(&name) {
                        m.placed = true;
                    }
                }
                Err(Error::Closed) => return Err(Error::Closed),
                // Something moves, or the machine is not up any more: this
                // passes, and it is the same for every motor.
                Err(Error::Api(e))
                    if matches!(
                        e.code,
                        ErrorCode::Busy | ErrorCode::State | ErrorCode::Fault
                    ) =>
                {
                    return Ok(true);
                }
                // This does not.
                Err(e) => refused.push(format!("{name}: {e}")),
            }
        }
        if !refused.is_empty() {
            self.stop(p, refused.join("; "))?;
        }
        Ok(false)
    }

    /// No motor leads any more until somebody asks for it.
    fn stop(&mut self, p: &mut Printer, why: String) -> Result<(), Error> {
        let text = format!("the lead is off on every motor: {why}. LAG_ENABLE tries again");
        self.stopped = Some(why);
        p.log(Level::Error, &text)
    }

    /// Every motor that should lead has the stage.
    fn is_complete(&self, on: &[StageMotorState]) -> bool {
        self.motors.keys().all(|name| has(on, name))
    }

    /// All motors lead or none does: one belt of a CoreXY alone would bend
    /// every corner.
    fn leads(&self, on: &[StageMotorState]) -> bool {
        self.enabled && self.stopped.is_none() && self.is_complete(on)
    }

    /// The gain and the switch, at any time: they hold from the next move
    /// that Kiseki hands to the motors. Should `on` be a little old, the loop
    /// in `main` comes here again once it has changed.
    fn set_controls(&self, p: &mut Printer) -> Result<(), Error> {
        let on = on_motors(p)?;
        let enabled = if self.leads(&on) { 1.0 } else { 0.0 };
        // Only what differs: a change of the other that a print has queued
        // keeps its place.
        let mut controls = vec![("gain", self.gain), ("enabled", enabled)];
        controls.retain(|(name, value)| on.iter().any(|s| control(s, name) != *value));
        if controls.is_empty() {
            return Ok(());
        }
        p.set_stage(STAGE, None, &controls)
    }

    /// `LAG_SET` and `LAG_ENABLE` have the printer to themselves, at rest.
    /// The others have `during-job` in the manifest: they run while the
    /// printer prints, so they set controls and nothing else.
    fn run(&mut self, p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
        match c.name.as_str() {
            "LAG_SET" => {
                let name: String = c.param("MOTOR")?;
                let lag = checked(c.param("LAG")?)?;
                p.idle()?;
                // Refused, it leaves everything as it was.
                if lag > 0.0 || has(&on_motors(p)?, &name) {
                    place(p, &name, lag)?;
                }
                self.motors.remove(&name);
                if lag > 0.0 {
                    self.motors.insert(name, Motor { lag, placed: true });
                }
            }
            "LAG_GAIN" => {
                let before = std::mem::replace(&mut self.gain, c.param("GAIN")?);
                // Refused, or too late for the print: the loop in `main` is
                // not to set it a moment later.
                self.set_controls(p).inspect_err(|_| self.gain = before)?;
                return self.status_now(p);
            }
            "LAG_ENABLE" => {
                // One that broke its limits is off until it is placed again.
                let on = on_motors(p)?;
                let broken = on.iter().filter(|s| s.muted.is_some());
                let broken: Vec<_> = broken.map(|s| s.motor.clone()).collect();
                if !broken.is_empty() || !self.is_complete(&on) {
                    p.idle()?;
                }
                for motor in broken {
                    p.clear_stage(STAGE, &motor)?;
                }
                self.enabled = true;
                self.stopped = None;
                // Before `look_after`, for which one that was taken off by
                // hand stays off.
                let on = on_motors(p)?;
                self.place_all(p, &on)?;
            }
            "LAG_DISABLE" => {
                let before = std::mem::replace(&mut self.enabled, false);
                self.set_controls(p)
                    .inspect_err(|_| self.enabled = before)?;
                return self.status_now(p);
            }
            "LAG_STATUS" => return self.status_now(p),
            other => return Err(format!("no command {other}").into()),
        }
        self.look_after(p)?;
        match &self.stopped {
            Some(why) if c.name == "LAG_ENABLE" => Err(why.clone().into()),
            _ => self.status_now(p),
        }
    }

    fn status_now(&self, p: &mut Printer) -> Result<Vec<String>, Error> {
        Ok(self.status(&on_motors(p)?))
    }

    /// The answer to `LAG_STATUS`, from what is on the motors.
    fn status(&self, on: &[StageMotorState]) -> Vec<String> {
        let earlier =
            |s: &StageMotorState| format!("on, with a lag of {} s until nothing moves", s.tag);
        let waits = "waits until the machine is up and at rest";
        let mut lines = Vec::new();
        if let Some(why) = &self.stopped {
            lines.push(format!("stopped: {why}. LAG_ENABLE tries again"));
        }
        for (name, m) in &self.motors {
            let state = match on.iter().find(|s| s.motor == *name) {
                _ if self.stopped.is_some() => "off".into(),
                _ if !self.enabled => "disabled".into(),
                _ if !self.is_complete(on) => waits.into(),
                None => waits.into(),
                Some(s) if s.tag == m.lag.to_string() => {
                    let held = s.held_back.unwrap_or_default() * 100.0;
                    format!("on, held back in {held:.1} % of the motion")
                }
                Some(s) => earlier(s),
            };
            lines.push(format!(
                "{name}: lag {} s, gain {}: {state}",
                m.lag, self.gain
            ));
        }
        for s in on.iter().filter(|s| !self.motors.contains_key(&s.motor)) {
            let state = match self.leads(on) {
                true => earlier(s),
                false => "off".into(),
            };
            lines.push(format!("{}: {state}", s.motor));
        }
        if lines.is_empty() {
            lines.push("no motor has a lag".into());
        }
        lines
    }
}

/// The stage of a motor, with limits from the motor's own.
fn stage(p: &mut Printer, motor: &str, lag: f64) -> Result<Lead, Error> {
    let id = format!("steppers.{motor}");
    let get = ObjectsGetParams {
        select: [(id.clone(), None)].into(),
    };
    let r: ObjectsGetResult = match p.call(&Call::ObjectsGet(get)) {
        Err(Error::Api(e)) if e.code == ErrorCode::BadRequest => {
            let names = stepper_names(p)?.join(", ");
            return Err(format!("the printer has no stepper `{motor}`; it has {names}").into());
        }
        r => r?,
    };
    let stepper = r.objects.get(&id).cloned().unwrap_or_default();
    // A motor of an extruder has none, and takes no stage: Kiseki says so.
    let speed = stepper["max_velocity"].as_f64().unwrap_or_default();
    let accel = stepper["max_accel"].as_f64().unwrap_or(1.0);
    let most = lag * GAIN_MAX;
    let max_offset = most * speed;
    // Twice what the acceleration asks for, to catch up after a corner,
    // where the speed jumps. Kiseki also wants the whole offset gone within
    // 0.1 s; half of that is allowed here.
    let max_rate = (2.0 * most * accel).max(max_offset / 0.05);
    // `null` for a motor that takes no stage: Kiseki says why.
    if let Some(possible) = stepper["stage_max_rate"].as_f64()
        && max_rate > possible
    {
        // In whole hundredths of a millisecond, down.
        let fits = (lag * possible / max_rate * 1e5).floor() / 1e5;
        return Err(format!(
            "a lag of {lag} s is too long for {motor}: at its highest acceleration its \
             lead would change faster than the motor can follow; at most {fits} s fits"
        )
        .into());
    }
    Ok(Lead {
        lag,
        max_offset,
        max_rate,
    })
}

fn stepper_names(p: &mut Printer) -> Result<Vec<String>, Error> {
    let r: ObjectsListResult = p.call(&Call::ObjectsList)?;
    let ids = r.objects.iter();
    let names = ids.filter_map(|o| o.id.strip_prefix("steppers."));
    Ok(names.map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_option_names_motors() {
        let m = motors(" stepper-x=0.0008  stepper-y=0 ").unwrap();
        let m: Vec<_> = m.iter().map(|(name, m)| (name.as_str(), m.lag)).collect();
        // 0: none.
        assert_eq!(m, [("stepper-x", 0.0008)]);
        for (text, why) in [
            ("stepper-x", "write <stepper>=<seconds>"),
            ("stepper-x=fast", "not a number"),
            ("stepper-x=2", "outside 0 to 0.01. It is in seconds"),
            ("stepper-x=nan", "outside 0 to 0.01. It is in seconds"),
            ("a=0 a=0", "named twice"),
        ] {
            let e = motors(text).err().unwrap();
            assert!(e.contains(why), "{text}: {e}");
        }
    }

    /// A stage of an earlier start may have another lag than the option's.
    #[test]
    fn the_status_says_what_is_on_the_motors() {
        let on = |motor: &str| StageMotorState {
            motor: motor.into(),
            tag: "0.002".into(),
            uses_position: false,
            muted: None,
            controls: BTreeMap::new(),
            held_back: Some(0.25),
            violations: 0,
            last_violation: None,
        };
        let mut plugin = Plugin {
            motors: motors("x=0.001").unwrap(),
            gain: 1.0,
            enabled: true,
            stopped: None,
        };
        let is = |plugin: &Plugin, on: &[StageMotorState], lines: &[&str]| {
            assert_eq!(plugin.status(on), lines);
        };
        let waits = "x: lag 0.001 s, gain 1: waits until the machine is up and at rest";
        is(&plugin, &[], &[waits]);
        let earlier = "on, with a lag of 0.002 s until nothing moves";
        let x = format!("x: lag 0.001 s, gain 1: {earlier}");
        let y = format!("y: {earlier}");
        is(&plugin, &[on("x"), on("y")], &[&x, &y]);
        plugin.motors.get_mut("x").unwrap().lag = 0.002;
        let x = "x: lag 0.002 s, gain 1: on, held back in 25.0 % of the motion";
        is(&plugin, &[on("x")], &[x]);
        plugin.enabled = false;
        is(&plugin, &[on("x")], &["x: lag 0.002 s, gain 1: disabled"]);
        plugin.stopped = Some("why".into());
        let x = "x: lag 0.002 s, gain 1: off";
        is(
            &plugin,
            &[on("x")],
            &["stopped: why. LAG_ENABLE tries again", x],
        );
        plugin.motors.clear();
        plugin.stopped = None;
        is(&plugin, &[], &["no motor has a lag"]);
    }
}
