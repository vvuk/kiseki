// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups from the kinematics roles
//! (`docs/proposals/motor-groups-proposal.md` section 3, `docs/config.md`
//! "Motor groups"): every role of two or more steppers is a group unless it
//! carries `group=#false`. A group's members must sit on one device, step
//! exactly alike (equal microsteps per mm) and be motors 0 to 7 of it.
//! These checks hold whatever the device's step output: the output only
//! decides whether the group is used (the device reports it, the host reads
//! it at bring-up). Two members on one DIR pin cannot occur: the pin check
//! refuses any MCU pin used by two steppers.

use crate::{Drives, Errs, Origin, RawRole, StepperConfig};

/// Highest motor index a group member may have: the wire's motor masks
/// are `u8` (`kiseki_proto::MotorGroupState`).
pub const MAX_MEMBER_INDEX: u8 = 7;

/// A motor group of the config: the steppers of one kinematics role.
#[derive(Clone, Debug, PartialEq)]
pub struct MotorGroupConfig {
    /// What its steppers drive: a kinematics role, or a toolhead's
    /// extruder.
    pub drives: Drives,
    /// What it is in messages: ``kinematics role `z` `` or
    /// ``toolhead "t0" extruder`` (in backticks).
    pub label: String,
    /// The device every member is on.
    pub device: usize,
    /// Member indices into [`crate::PrinterConfig::steppers`], ascending by
    /// motor index: the first is the leader (the device's rule, lowest
    /// motor index). Two or more, each a motor 0 to
    /// [`MAX_MEMBER_INDEX`] (only [`resolve`] builds a group).
    members: Vec<usize>,
    /// The role's line.
    pub origin: Origin,
}

impl MotorGroupConfig {
    /// The members: indices into [`crate::PrinterConfig::steppers`], leader
    /// first, ascending by motor index.
    pub fn members(&self) -> &[usize] {
        &self.members
    }

    /// The leader's index into the steppers (the lowest motor index).
    pub fn leader(&self) -> usize {
        // Never empty (built by `resolve` only).
        self.members.first().copied().unwrap_or_default()
    }

    /// The members' motor mask on their device (`steppers`: the config's).
    pub fn mask(&self, steppers: &[StepperConfig]) -> u8 {
        self.bits(steppers, |_| true)
    }

    /// The inversion mask a join sends (`kiseki/motor-group/set`): bit i
    /// for a member whose `invert-direction` differs from the leader's
    /// (the group's stream is in the leader's frame).
    pub fn invert_mask(&self, steppers: &[StepperConfig]) -> u8 {
        let lead = steppers.get(self.leader()).is_some_and(|s| s.invert);
        self.bits(steppers, |s| s.invert != lead)
    }

    /// The motor bits of the members `pick` selects.
    fn bits(&self, steppers: &[StepperConfig], pick: impl Fn(&StepperConfig) -> bool) -> u8 {
        self.members
            .iter()
            .filter_map(|&i| steppers.get(i))
            .filter(|s| pick(s))
            .fold(0, |m, s| {
                m | 1u8.checked_shl(u32::from(s.motor.index)).unwrap_or(0)
            })
    }
}

/// `n` steps per `r` mm, as an exact rational's canonical form (odd
/// integer, power of two): `n * r` with `r` a finite positive f64.
/// Two steppers step alike when `n1 / r1 == n2 / r2`, i.e. `n1 * r2 ==
/// n2 * r1`, compared exactly here.
fn cross(n: u64, r: f64) -> (u128, i32) {
    // r = mant * 2^exp exactly (r is positive and finite: validated).
    let bits = r.to_bits();
    let e = ((bits >> 52) & 0x7ff) as i32;
    let f = bits & ((1 << 52) - 1);
    let (mant, exp) = if e == 0 {
        (f, -1074)
    } else {
        (f | 1 << 52, e - 1075)
    };
    let mut v = u128::from(n) * u128::from(mant);
    let mut x = exp;
    if v == 0 {
        return (0, 0);
    }
    while v & 1 == 0 {
        v >>= 1;
        x += 1;
    }
    (v, x)
}

/// Whether two steppers have exactly equal microsteps per mm.
fn same_rate(a: &StepperConfig, b: &StepperConfig) -> bool {
    let na = u64::from(a.full_steps) * u64::from(a.microsteps);
    let nb = u64::from(b.full_steps) * u64::from(b.microsteps);
    cross(na, b.rotation_distance) == cross(nb, a.rotation_distance)
}

/// The groups of the config, with an error for every grouped role that
/// breaks a rule, and the roles with `group=#false` that would form a
/// valid group (no error for them: [`crate::PrinterConfig::opted_out_groups`]).
/// A role whose steppers did not all resolve (unknown, named twice, or
/// mapped to another role too: errors already reported) is skipped.
pub(crate) fn resolve(
    e: &mut Errs,
    roles: &[RawRole],
    steppers: &[StepperConfig],
    dev_names: &[String],
) -> (Vec<MotorGroupConfig>, Vec<MotorGroupConfig>) {
    let mut out = Vec::new();
    let mut opted_out = Vec::new();
    for r in roles {
        if r.steppers.len() < 2 {
            continue;
        }
        if r.group {
            out.extend(check(Some(&mut *e), r, roles, steppers, dev_names));
        } else {
            opted_out.extend(check(None, r, roles, steppers, dev_names));
        }
    }
    (out, opted_out)
}

/// Role `r` as a motor group, if its steppers form a valid one; each
/// broken rule reported to `e` when given.
fn check(
    mut e: Option<&mut Errs>,
    r: &RawRole,
    roles: &[RawRole],
    steppers: &[StepperConfig],
    dev_names: &[String],
) -> Option<MotorGroupConfig> {
    let mut members: Vec<usize> = Vec::new();
    for (n, _) in &r.steppers {
        // A stepper mapped to two roles is that error only.
        let roles_of = roles
            .iter()
            .filter(|q| q.steppers.iter().any(|(m, _)| m == n))
            .count();
        match steppers.iter().position(|s| &s.name == n) {
            Some(i) if roles_of == 1 && !members.contains(&i) => members.push(i),
            _ => {}
        }
    }
    if members.len() != r.steppers.len() {
        return None;
    }
    let optout = if r.toolhead.is_some() {
        "or add `group=#false` to the `stepper` line to run them as independent motors"
    } else {
        "or add `group=#false` to the role to run them as independent motors"
    };
    let mut ok = true;
    // One device.
    let mut devs: Vec<usize> = members.iter().map(|&i| steppers[i].motor.device).collect();
    devs.sort_unstable();
    devs.dedup();
    if devs.len() > 1 {
        ok = false;
        if let Some(e) = e.as_deref_mut() {
            let on: Vec<String> = devs
                .iter()
                .map(|&d| {
                    let names: Vec<&str> = members
                        .iter()
                        .filter(|&&i| steppers[i].motor.device == d)
                        .map(|&i| steppers[i].name.as_str())
                        .collect();
                    format!("`{}` ({})", dev_names[d], names.join(", "))
                })
                .collect();
            e.at(
                &r.origin,
                format!(
                    "{}: its steppers form a motor group but are on devices {}",
                    r.label,
                    join_and(&on)
                ),
                Some(format!(
                    "a motor group must be on one device: put them on one device, {optout}"
                )),
            );
        }
    }
    // Equal microsteps per mm.
    let first = &steppers[members[0]];
    if members.iter().any(|&i| !same_rate(first, &steppers[i])) {
        ok = false;
        if let Some(e) = e.as_deref_mut() {
            // Rates that print alike but differ (the f64 values of their
            // rotation distances are not exact ratios) say so.
            let short = |s: &StepperConfig| crate::parse::show(s.steps_per_mm());
            let alike = members.iter().any(|&i| {
                members.iter().any(|&j| {
                    short(&steppers[i]) == short(&steppers[j])
                        && !same_rate(&steppers[i], &steppers[j])
                })
            });
            let each: Vec<String> = members
                .iter()
                .map(|&i| {
                    let s = &steppers[i];
                    format!(
                        "{} {} x {} / {} mm = {} per mm",
                        s.name,
                        s.full_steps,
                        s.microsteps,
                        crate::parse::show(s.rotation_distance),
                        short(s)
                    )
                })
                .collect();
            let note = if alike {
                " (rates that print alike are not exactly equal: a decimal rotation-distance such as 0.1 is not exact in binary, so only members whose full-steps x microsteps / rotation-distance are exactly equal share a stream)"
            } else {
                ""
            };
            e.at(
                &r.origin,
                format!(
                    "{}: its steppers form a motor group but step differently: {}{note}",
                    r.label,
                    each.join("; ")
                ),
                Some(format!(
                    "the members of a motor group share one step stream: make their microsteps per mm (full-steps-per-rotation x microsteps / rotation-distance) equal, {optout}"
                )),
            );
        }
    }
    // Motors 0 to 7.
    for &i in &members {
        let s = &steppers[i];
        if s.motor.index > MAX_MEMBER_INDEX {
            ok = false;
            if let Some(e) = e.as_deref_mut() {
                e.at(
                    &r.origin,
                    format!(
                        "{}: motor group member `{}` is motor {} of device `{}`; motor groups hold motors 0 to {MAX_MEMBER_INDEX}",
                        r.label, s.name, s.motor.index, dev_names[s.motor.device]
                    ),
                    Some(format!("put it on another motor, {optout}")),
                );
            }
        }
    }
    if !ok {
        return None;
    }
    members.sort_by_key(|&i| steppers[i].motor.index);
    Some(MotorGroupConfig {
        drives: first.drives,
        label: r.label.clone(),
        device: devs[0],
        members,
        origin: r.origin.clone(),
    })
}

/// `a`, `a and b`, `a, b and c`.
fn join_and(v: &[String]) -> String {
    match v {
        [] => String::new(),
        [a] => a.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::{cross, resolve};
    use crate::{
        Drives, Errs, MotorRef, Origin, RawRole, Role, StepperConfig, ToolheadConfig,
        sort_toolheads,
    };

    fn origin() -> Origin {
        Origin {
            file: "p.kdl".into(),
            line: 1,
            column: 1,
        }
    }

    fn stepper(name: &str, index: u8, invert: bool) -> StepperConfig {
        StepperConfig {
            name: name.into(),
            drives: Drives::Axis(Role::Z),
            motor: MotorRef {
                device: 0,
                name: format!("M{index}"),
                index,
            },
            rotation_distance: 8.0,
            full_steps: 200,
            microsteps: 16,
            invert,
            max_accel: None,
            driver: None,
            module: None,
            origin: origin(),
        }
    }

    fn role(names: &[&str]) -> RawRole {
        RawRole {
            role: "z".into(),
            toolhead: None,
            label: "kinematics role `z`".into(),
            steppers: names.iter().map(|n| (n.to_string(), origin())).collect(),
            group: true,
            origin: origin(),
        }
    }

    fn run(steppers: &[StepperConfig]) -> (usize, Vec<String>) {
        let mut e = Errs(Vec::new(), Vec::new());
        let names: Vec<&str> = steppers.iter().map(|s| s.name.as_str()).collect();
        let (g, _) = resolve(&mut e, &[role(&names)], steppers, &["main".into()]);
        (
            g.len(),
            e.0.iter()
                .map(|d| format!("{} | {}", d.message, d.help.clone().unwrap_or_default()))
                .collect(),
        )
    }

    #[test]
    fn member_above_motor_7_is_refused() {
        let s = [stepper("z1", 2, false), stepper("z2", 9, false)];
        let (n, e) = run(&s);
        assert_eq!(n, 0);
        assert_eq!(
            e,
            [
                "kinematics role `z`: motor group member `z2` is motor 9 of device `main`; motor groups hold motors 0 to 7 | put it on another motor, or add `group=#false` to the role to run them as independent motors"
            ]
        );
        let s = [stepper("z1", 2, false), stepper("z2", 7, false)];
        assert_eq!(run(&s), (1, vec![]));
    }

    /// Two toolheads declared out of tool order: the steppers, the group
    /// and the opted-out group all name the toolhead by its index in the
    /// list sorted by tool number. (The loader refuses a second toolhead
    /// for now, so this is below it.)
    #[test]
    fn toolhead_indices_follow_the_tool_order() {
        let extruder = |name: &str, motor: u8, toolhead: usize| StepperConfig {
            drives: Drives::Extruder { toolhead },
            ..stepper(name, motor, false)
        };
        // Declared first: "left" tool=1 (grouped); then "right" tool=0
        // (`group=#false`).
        let mut steppers = vec![
            extruder("l1", 0, 0),
            extruder("l2", 1, 0),
            extruder("r1", 2, 1),
            extruder("r2", 3, 1),
            stepper("z", 4, false),
        ];
        let raw = |toolhead: usize, names: &[&str], group: bool| RawRole {
            role: "e".into(),
            toolhead: Some(toolhead),
            label: format!("toolhead {toolhead} extruder"),
            group,
            ..role(names)
        };
        let mut e = Errs(Vec::new(), Vec::new());
        let (mut groups, mut opted) = resolve(
            &mut e,
            &[raw(0, &["l1", "l2"], true), raw(1, &["r1", "r2"], false)],
            &steppers,
            &["main".into()],
        );
        assert!(e.0.is_empty());
        assert_eq!((groups.len(), opted.len()), (1, 1));
        let head = |name: &str, tool: u8| ToolheadConfig {
            name: name.into(),
            tool,
            heater: None,
            part_fan: None,
            extruder: None,
            origin: origin(),
        };
        let mut toolheads = vec![head("left", 1), head("right", 0)];
        sort_toolheads(&mut toolheads, &mut steppers, &mut groups, &mut opted);
        let names: Vec<&str> = toolheads.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["right", "left"]);
        let left = Drives::Extruder { toolhead: 1 };
        let right = Drives::Extruder { toolhead: 0 };
        let drives: Vec<Drives> = steppers.iter().map(|s| s.drives).collect();
        assert_eq!(drives, [left, left, right, right, Drives::Axis(Role::Z)]);
        assert_eq!(groups[0].drives, left);
        assert_eq!(groups[0].label, "toolhead 0 extruder");
        assert_eq!(opted[0].drives, right);
        // The leader's stepper and its group agree.
        for g in groups.iter().chain(&opted) {
            assert_eq!(steppers[g.members()[0]].drives, g.drives);
        }
    }

    #[test]
    fn rates_compare_exactly() {
        // 200 x 16 / 8 == 200 x 32 / 16; 200 x 16 / 0.1 vs 200 x 160 / 1.
        assert_eq!(cross(3200, 16.0), cross(6400, 8.0));
        assert_eq!(cross(3200 * 3, 1.0), cross(3200, 3.0));
        // 0.1 is not 1/10 in binary: 3200 / 0.1 is not exactly 32000 / 1.
        assert_ne!(cross(3200, 1.0), cross(32000, 0.1));
        assert_ne!(cross(3200, 4.0), cross(3200, 4.000_000_000_000_001));
    }
}
