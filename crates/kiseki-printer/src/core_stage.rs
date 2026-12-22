// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! Motion stages of plugins: their libraries, the `stage.*` calls of the
//! plugin that owns them (and `stage.clear` of the printer's owner), and what
//! the state says of them
//! (`docs/proposals/plugin-interface-proposal.md` section 5). The machine
//! has the stage itself (`kiseki_machine::offset`), `kiseki_stage` the
//! library's side.
//!
//! The libraries of a plugin are loaded each time its extension is started
//! ([`load`]), so a new build of both takes effect together. An instance
//! that is installed keeps the code it was made with, and it outlives the
//! extension: it is the machine's, until it is replaced or cleared or the
//! machine goes.
//!
//! The calls run on the thread that reads the extension ([`run`]), not on
//! the command thread: during a job that thread waits for the very command
//! that configures a stage. They wait for the machine lock, which the
//! intake must not.

use super::*;
use kiseki_api::ext::{
    MAX_TAG, StageClearParams, StageGone, StageGoneBy, StageMotorState, StageState,
};
use kiseki_config::plugin::{Control, PluginConfig, Stage};
use kiseki_machine::{
    OffsetCaller, OffsetChange, OffsetControl, OffsetEvent, OffsetGone, OffsetStatus,
};
use kiseki_stage::StageLibrary;

/// The libraries by plugin and stage, or why one is not loaded.
pub(in crate::core) type Libraries = BTreeMap<(String, String), Result<StageLibrary, String>>;

/// Load the libraries of `p`. This runs the plugin's code (constructors).
pub(super) fn load(s: &Shared, p: &PluginConfig) {
    for st in &p.manifest.stages {
        let path = p.stage_path(st);
        let r = StageLibrary::load(&path).map_err(|e| format!("{}: {e}", path.display()));
        if let Err(e) = &r {
            let text = format!("plugin {}: stage {} is not loaded: {e}", p.name, st.name);
            s.event(Level::Error, text);
        }
        lock(&s.stages).insert((p.name.clone(), st.name.clone()), r);
    }
}

/// `plugin` runs no more.
pub(super) fn forget(s: &Shared, plugin: &str) {
    lock(&s.stages).retain(|(p, _), _| p != plugin);
}

/// Log what happened to the stages of `m`, in the machine's order. Never
/// waits: what is not taken now is taken at the publisher's next pass.
pub(in crate::core) fn publish_events(s: &Shared, m: &Machine) {
    // One thread at a time, or the later events could be logged first.
    let Ok(_one) = s.stage_events.try_lock() else {
        return;
    };
    for e in m.try_take_offset_events().unwrap_or_default() {
        let (level, text) = event_text(&e);
        s.event(level, text);
    }
}

fn event_text(e: &OffsetEvent) -> (Level, String) {
    let at = e.steppers.join(", ");
    let who = match e.owner.split_once('/') {
        Some((plugin, stage)) => format!("plugin {plugin}: stage {stage}"),
        None => format!("motion stage {}", e.owner),
    };
    let until = "it is not applied until it is configured again";
    match &e.change {
        OffsetChange::On => (Level::Info, format!("{who} is on {at}")),
        OffsetChange::Off(None) => (Level::Info, format!("{who} is taken off {at}")),
        OffsetChange::Off(Some(why)) => (Level::Info, format!("{who} is taken off {at} ({why})")),
        OffsetChange::Muted(why) => (
            Level::Info,
            format!("{who} is off on {at} ({why}): {until}"),
        ),
        OffsetChange::Violation(why) => (
            Level::Warn,
            format!("{who} is off on {at} (violation: {why}): {until}"),
        ),
    }
}

/// Whose a stage is, as the machine names it.
fn owner(plugin: &str, stage: &str) -> String {
    format!("{plugin}/{stage}")
}

/// The objects `ext.<plugin>`, `motors` as the machine last reported them.
pub(in crate::core) fn objects(
    s: &Shared,
    motors: &[(String, OffsetStatus)],
) -> Vec<(String, objects::PluginObj)> {
    let plugins = lock(&s.plugins);
    let libs = lock(&s.stages);
    // With no machine, what the last one left.
    let left = lock(&s.stages_gone);
    let gone = left.iter().filter(|_| motors.is_empty());
    let gone = gone.map(|(motor, g)| (motor, g));
    let gone = gone.chain(motors.iter().map(|(motor, o)| (motor, &o.gone)));
    let gone: Vec<(&String, &String, OffsetGone)> = gone
        .flat_map(|(motor, g)| g.iter().map(move |(o, by)| (motor, o, *by)))
        .collect();
    let state = |p: &PluginConfig, st: &Stage| StageState {
        name: st.name.clone(),
        kind: st.kind.clone(),
        error: match libs.get(&(p.name.clone(), st.name.clone())) {
            Some(Ok(_)) => None,
            Some(Err(e)) => Some(e.clone()),
            None => Some(NOT_LOADED.into()),
        },
        motors: motors
            .iter()
            .filter(|(_, o)| o.installed && o.owner == owner(&p.name, &st.name))
            .map(|(motor, o)| StageMotorState {
                motor: motor.clone(),
                tag: o.tag.clone(),
                uses_position: o.uses_position,
                muted: o.muted.clone(),
                controls: names(st).zip(o.controls.iter().copied()).collect(),
                // Rounded: a print that changes it all the time does not
                // send it all the time.
                held_back: (o.evaluations > 0)
                    .then(|| (o.held_back as f64 / o.evaluations as f64 * 1e3).round() / 1e3),
                violations: o.violations,
                last_violation: o.last_violation.clone(),
            })
            .collect(),
        gone: gone
            .iter()
            .filter(|(_, o, _)| **o == owner(&p.name, &st.name))
            .map(|(motor, _, by)| StageGone {
                motor: (*motor).clone(),
                by: match by {
                    OffsetGone::Owner => StageGoneBy::Plugin,
                    OffsetGone::OnBehalf => StageGoneBy::Client,
                    OffsetGone::Machine => StageGoneBy::Machine,
                },
            })
            .collect(),
    };
    plugins
        .iter()
        .filter(|p| !p.manifest.stages.is_empty() || p.manifest.object.is_some())
        .map(|p| {
            let stages = p.manifest.stages.iter().map(|st| state(p, st)).collect();
            let values = super::state::values(s, p);
            (p.name.clone(), objects::PluginObj { stages, values })
        })
        .collect()
}

const NOT_LOADED: &str = "it is loaded when the plugin's extension starts";

fn names(st: &Stage) -> impl Iterator<Item = String> {
    st.controls.iter().map(|c| c.name.clone())
}

/// The controls of `st` with their values: those of `given`, for the others
/// what `or` says. An error: a name or a value that the manifest does not
/// allow.
fn values(
    st: &Stage,
    given: &BTreeMap<String, f64>,
    or: impl Fn(usize, &Control) -> f64,
) -> Result<Vec<OffsetControl>, String> {
    if let Some(n) = given
        .keys()
        .find(|n| !st.controls.iter().any(|c| c.name == **n))
    {
        let all: Vec<_> = names(st).collect();
        let all = match all.is_empty() {
            true => "it has none".into(),
            false => format!("its controls are: {}", all.join(", ")),
        };
        return Err(format!("stage {} has no control `{n}` ({all})", st.name));
    }
    let one = |(i, c): (usize, &Control)| {
        let value = given.get(&c.name).copied().unwrap_or_else(|| or(i, c));
        if !(value >= c.min && value <= c.max) {
            let e = format!(
                "control `{}`: {value} is outside {} to {}",
                c.name, c.min, c.max
            );
            return Err(e);
        }
        Ok(OffsetControl {
            min: c.min,
            max: c.max,
            value,
        })
    };
    st.controls.iter().enumerate().map(one).collect()
}

/// `stage.clear` of a client that is no plugin: the printer's owner takes off
/// a stage of any plugin, also of one that does not run any more. Waits for
/// the machine lock; not for the intake thread.
pub(in crate::core) fn clear_for_client(
    s: &Shared,
    c: ClientId,
    call: &Call,
) -> Result<Value, ApiError> {
    let method = call.method();
    let Call::StageClear(StageClearParams {
        plugin: Some(plugin),
        ..
    }) = call
    else {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("{method}: `plugin` is missing: whose stage it is"),
        ));
    };
    let p = lock(&s.plugins).iter().find(|p| p.name == *plugin).cloned();
    let p = p.ok_or_else(|| {
        let e = format!("{method}: the config has no plugin `{plugin}`");
        ApiError::new(ErrorCode::Refused, e)
    })?;
    let who = format!("by client {}", c.0);
    run(s, &p, c, call, &[], Some(&who), &|| Ok(()))
}

/// A `stage.*` call of the plugin `p`, whose client is `c`; `params`: the
/// bytes that came with a `stage.configure`; `on_behalf`: `c` is not the
/// plugin but this; `allowed`: whether `c` may still ask. Waits for the
/// machine lock; not for the intake thread.
pub(super) fn run(
    s: &Shared,
    p: &PluginConfig,
    c: ClientId,
    call: &Call,
    params: &[u8],
    on_behalf: Option<&str>,
    allowed: &dyn Fn() -> Result<(), String>,
) -> Result<Value, ApiError> {
    let method = call.method();
    let refused = |why: String| ApiError::new(ErrorCode::Refused, format!("{method}: {why}"));
    if let Call::StageClear(q) = call
        && q.plugin.as_ref().is_some_and(|n| *n != p.name)
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            format!("{method}: plugin {}: only its own stages", p.name),
        ));
    }
    let (stage, motor) = match call {
        Call::StageConfigure(q) => (&q.stage, Some(&q.motor)),
        Call::StageClear(q) => (&q.stage, Some(&q.motor)),
        Call::StageSet(q) => (&q.stage, q.motor.as_ref()),
        _ => return Err(refused("no such call".into())),
    };
    let st = (p.manifest.stages.iter().find(|x| x.name == *stage))
        .ok_or_else(|| refused(format!("plugin {} declares no stage `{stage}`", p.name)))?;
    let m = s
        .machine()
        .ok_or_else(|| ApiError::state(s.quick_summary(), format!("{method}: no machine")))?;
    let failed = |e: kiseki_machine::MachineError| {
        // Another state may take the stage: not the code of a refusal that
        // comes again.
        let state = matches!(e, kiseki_machine::MachineError::State { .. });
        let mut e = machine_error(&m, &e);
        if state && e.code == ErrorCode::Refused {
            e.code = ErrorCode::State;
        }
        e.message = format!("{method}: {}", e.message);
        e
    };
    let owner = owner(&p.name, &st.name);
    let by = OffsetCaller {
        owner: &owner,
        on_behalf,
        tag: match call {
            Call::StageConfigure(q) => &q.tag,
            _ => "",
        },
        in_order: matches!(call, Call::StageSet(_)) && super::in_order(s, c),
        allowed,
    };
    if by.tag.len() > MAX_TAG {
        return Err(refused(format!(
            "a tag of {} bytes, at most {MAX_TAG}",
            by.tag.len()
        )));
    }
    let motors = m.motor_offsets();
    let mine = |o: &OffsetStatus| o.installed && o.owner == owner;
    let at = match motor {
        None => None,
        Some(n) => {
            let i = motors.iter().position(|(x, _)| x == n);
            Some(i.ok_or_else(|| refused(format!("the machine has no stepper `{n}`")))?)
        }
    };
    match (call, at) {
        (Call::StageConfigure(q), Some(i)) => {
            // From before the stage is made, which may take long. Whether
            // the stage uses the position is not known yet: a number that
            // the plugin gave is compared for any stage.
            let epoch = m.motor_reference_epoch(i).map_err(failed)?;
            if let Some(e) = q.reference_epoch.filter(|e| *e != epoch) {
                return Err(refused(format!(
                    "the position reference of {} is not the one the parameters were made for \
                     (reference_epoch {epoch}, not {e}): it was enabled, released or homed \
                     since; measure again",
                    q.motor
                )));
            }
            let lib = lock(&s.stages)
                .get(&(p.name.clone(), st.name.clone()))
                .cloned();
            let lib = lib
                .unwrap_or_else(|| Err(NOT_LOADED.into()))
                .map_err(|e| refused(format!("stage {stage} is not loaded: {e}")))?;
            let old = Some(&motors[i].1).filter(|o| mine(o));
            let keep = |j: usize, c: &Control| {
                let v = old.and_then(|o| o.controls.get(j).copied());
                v.unwrap_or(c.default)
            };
            let controls = values(st, &q.controls, keep).map_err(refused)?;
            // A plugin may ask again and again during a print, and the
            // instance can be large.
            m.motor_offset_may_install().map_err(failed)?;
            let instance = lib
                .create(params)
                .map_err(|e| refused(format!("stage {stage} does not take its parameters: {e}")))?;
            m.motor_offset_install_for(by, i, Some(epoch), instance, &controls)
                .map_err(failed)?;
        }
        (Call::StageClear(q), Some(i)) => {
            let o = &motors[i].1;
            if o.installed && !mine(o) {
                return Err(refused(format!("{} has the stage {}", q.motor, o.owner)));
            }
            // A client's word counts also when the stage is not there now: the
            // plugin would put it back.
            if o.installed || on_behalf.is_some() {
                m.motor_offset_clear_for(by, i).map_err(failed)?;
            }
        }
        (Call::StageSet(q), at) => {
            let on: Vec<usize> = (0..motors.len())
                .filter(|i| at.is_none_or(|a| a == *i) && mine(&motors[*i].1))
                .collect();
            if on.is_empty() {
                let place = q.motor.as_deref().unwrap_or("any motor");
                return Err(refused(format!("stage {stage} is not on {place}")));
            }
            // The names and the ranges.
            values(st, &q.controls, |_, c| c.default).map_err(refused)?;
            for i in on {
                // The others keep what they have or are about to get.
                let given = |c: &Control| q.controls.get(&c.name).copied();
                let v: Vec<_> = st.controls.iter().map(given).collect();
                m.motor_offset_set_controls_for(by, i, &v).map_err(failed)?;
            }
            // During a print: without a wait for the look.
            s.refresh(false, Some(c));
            return to_value(&Ack {});
        }
        _ => return Err(refused("no motor".into())),
    }
    publish_events(s, &m);
    s.refresh(true, Some(c));
    to_value(&Ack {})
}
