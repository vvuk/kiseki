// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `eddy-probe { tap { ... } }`: the settings of a tap, a touch of the bed
//! with the nozzle that the eddy probe sees (`docs/eddy-probe.md` "Tap").

use crate::eddy_probe::int_child;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

/// The largest `max-press`, mm.
pub const MAX_PRESS_LIMIT: f64 = 0.5;

const TAP_CHILDREN: &str = "speed, lift-speed, start-height, arm-height, max-press, sensitivity, \
     samples, max-samples, tolerance, adjust, max-nozzle-temperature";

/// The contact trigger's filter needs this long after the descent starts, s
/// (0.3), with a margin for the speed's rise and the readings' lag.
pub const FILTER_SETTLE_S: f64 = 0.35;
/// The trigger must look from at least this far above the expected contact,
/// mm: the first tap expects it where the drifting coil says.
pub const LEAST_ARM: f64 = 0.3;

/// The largest `adjust` either way, mm.
pub const ADJUST_MAX: f64 = 0.5;

/// The settings of a tap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapConfig {
    /// Descent, mm/s.
    pub speed: f64,
    /// First millimetre of the lift, mm/s.
    pub lift_speed: f64,
    /// Start and end of a tap, mm above the expected contact.
    pub start_height: f64,
    /// The contact trigger looks no higher than this above the expected
    /// contact, mm. `None`: from where its filter has settled.
    pub arm_height: Option<f64>,
    /// Lowest end of the descent, mm below the expected contact.
    pub max_press: f64,
    /// Fall of the filtered signal that counts as the contact, Hz.
    pub sensitivity: f64,
    /// Taps that must agree.
    pub samples: usize,
    /// Most taps of a run.
    pub max_samples: usize,
    /// How far apart the taps used may lie, mm.
    pub tolerance: f64,
    /// Added to the contact height, mm.
    pub adjust: f64,
    /// Highest hotend reading and target, degC.
    pub max_nozzle_temperature: f64,
}

impl Default for TapConfig {
    fn default() -> Self {
        Self {
            speed: 3.0,
            lift_speed: 1.0,
            start_height: 3.0,
            arm_height: None,
            max_press: 0.25,
            sensitivity: 800.0,
            samples: 3,
            max_samples: 5,
            tolerance: 0.02,
            adjust: 0.0,
            max_nozzle_temperature: 150.0,
        }
    }
}

impl TapConfig {
    /// From how far above the expected contact the trigger looks, mm.
    pub fn arm(&self) -> f64 {
        let settled = self.start_height - self.speed * FILTER_SETTLE_S;
        self.arm_height.map_or(settled, |h| h.min(settled))
    }

    /// Travel past the contact in which the trigger fires, mm: 0.04 at
    /// 1 mm/s, 0.06 at 3 and 0.09 at 5 on the recorded touches.
    pub fn trigger_press(&self) -> f64 {
        0.03 + 0.012 * self.speed
    }

    /// Why these settings cannot work together, and what helps; `accel` is
    /// Z's, `top` the highest calibrated height.
    pub fn problem(&self, accel: f64, top: f64) -> Option<(String, String)> {
        if self.max_samples < self.samples {
            return Some((
                format!(
                    "tap: `max-samples` {} is below `samples` {}",
                    self.max_samples, self.samples
                ),
                "raise `max-samples`".into(),
            ));
        }
        if self.arm() < LEAST_ARM - 1e-9 {
            return Some((
                format!(
                    "tap: the contact trigger would look from only {:.2} mm above the bed (at least {LEAST_ARM}): its filter needs {FILTER_SETTLE_S} s of the descent first",
                    self.arm()
                ),
                "raise `start-height` or lower `speed`".into(),
            ));
        }
        let steady = self.max_press - self.speed * self.speed / (2.0 * accel.max(1e-9));
        if steady < self.trigger_press() {
            return Some((
                format!(
                    "tap: at {} mm/s Z begins to slow down {steady:.3} mm below the expected contact, and the trigger needs {:.3} mm at full speed to see it",
                    self.speed,
                    self.trigger_press()
                ),
                "lower `speed`, or raise `max-press` or Z's `max-accel`".into(),
            ));
        }
        if self.start_height > top - 0.5 {
            return Some((
                format!(
                    "tap: `start-height` {} is not at least 0.5 mm below the calibration's top, {top} mm",
                    self.start_height
                ),
                "lower `start-height`, or calibrate higher (`calibrate { height }`)".into(),
            ));
        }
        None
    }
}

/// The saved data block of these settings for the probe `name`, with `kept`,
/// the lines of the block it replaces that it does not write.
fn saved_block(name: &str, kept: &[String], set: &[(&str, f64)]) -> String {
    let mut node = KdlNode::new("eddy-probe");
    node.push(kiseki_kdl::kdl::KdlEntry::new(name.to_string()));
    let id = kiseki_kdl::effective::plain(&node);
    let lines: String = kept
        .iter()
        .cloned()
        .chain(set.iter().map(|(k, v)| format!("{k} {v:?}")))
        .map(|l| format!("        {l}\n"))
        .collect();
    format!("{id} {{\n    depends-on {id} tap\n    tap {{\n{lines}    }}\n}}\n")
}

impl crate::PrinterConfig {
    /// `sensitivity` and `adjust` (those given) of the eddy probe's tap in
    /// the saved data: the settings the next start would use and the edit
    /// that saves them. The rest of a `tap` block already there is kept.
    pub fn with_saved_tap(
        &self,
        sensitivity: Option<f64>,
        adjust: Option<f64>,
    ) -> Result<(TapConfig, crate::saved_data::Edit), String> {
        let name = &self
            .eddy_probe
            .as_ref()
            .ok_or("the config has no eddy probe")?
            .name;
        let set: Vec<(&str, f64)> = [("sensitivity", sensitivity), ("adjust", adjust)]
            .into_iter()
            .filter_map(|(k, v)| Some((k, v?)))
            .collect();
        let first = saved_block(name, &[], &set);
        let kept: Vec<String> = crate::saved_data::children_of(&self.saved_data, &first, "tap")?
            .into_iter()
            .filter(|n| set.iter().all(|(k, _)| n.name().value() != *k))
            .map(|n| kiseki_kdl::effective::plain(&n))
            .collect();
        let (cfg, edit) = self.with_saved(&saved_block(name, &kept, &set))?;
        let got = cfg
            .eddy_probe
            .and_then(|p| p.tap)
            .ok_or("the config file has no `tap` block any more")?;
        if sensitivity.is_some_and(|v| v != got.sensitivity)
            || adjust.is_some_and(|v| v != got.adjust)
        {
            return Err(format!(
                "the config would still set another value: another block of {} overrides it",
                edit.path.display()
            ));
        }
        Ok((got, edit))
    }
}

/// Parse `tap { ... }`; `None` after an error.
pub(crate) fn parse(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<TapConfig> {
    shape(ctx, node, 0, &[], true);
    let mut t = TapConfig::default();
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let good = (|| {
            match c.name().value() {
                "speed" => t.speed = ranged(ctx, c, 0.5, 5.0)?,
                "lift-speed" => t.lift_speed = ranged(ctx, c, 0.5, 5.0)?,
                "start-height" => t.start_height = ranged(ctx, c, 1.5, 5.0)?,
                "arm-height" => t.arm_height = Some(ranged(ctx, c, LEAST_ARM, 5.0)?),
                "max-press" => t.max_press = ranged(ctx, c, 0.05, MAX_PRESS_LIMIT)?,
                "sensitivity" => t.sensitivity = ranged(ctx, c, 10.0, 100_000.0)?,
                "samples" => t.samples = int_child(ctx, c, 1, 10)? as usize,
                "max-samples" => t.max_samples = int_child(ctx, c, 1, 20)? as usize,
                "tolerance" => t.tolerance = ranged(ctx, c, 0.001, 0.2)?,
                "adjust" => t.adjust = ranged(ctx, c, -ADJUST_MAX, ADJUST_MAX)?,
                "max-nozzle-temperature" => {
                    t.max_nozzle_temperature = ranged(ctx, c, 30.0, 300.0)?;
                }
                _ => {
                    unknown_child(ctx, "tap", c, TAP_CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= good.is_some();
    }
    ok.then_some(t)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{LoadOptions, PrinterConfig};

    /// The test fixture with `tap` and `homing` lines added.
    fn load(name: &str, tap: &str, homing: &str) -> Result<PrinterConfig, String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text =
            std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
                .unwrap()
                .replace(
                    "    home-trigger-height 2 ",
                    &format!("    {tap}\n    home-trigger-height 2 "),
                )
                .replace(
                    "xy-position 117.5 117.5",
                    &format!("xy-position 90 117.5\n        {homing}"),
                );
        let dir = std::env::temp_dir().join(format!("kiseki-tap-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("printer.kdl");
        std::fs::write(&file, text).unwrap();
        let r = PrinterConfig::load(
            &file,
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                ..Default::default()
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
        r.map_err(|e| e.to_string())
    }

    #[test]
    fn the_block_turns_the_tap_on_with_its_defaults() {
        let c = load("defaults", "tap", "random-distance 5").unwrap();
        assert_eq!(c.eddy_probe.unwrap().tap, Some(TapConfig::default()));
        assert_eq!(c.axes[2].homing.as_ref().unwrap().random_distance, 5.0);
        let c = load("none", "", "").unwrap();
        assert_eq!(c.eddy_probe.unwrap().tap, None);
        let c = load("some", "tap { speed 2; arm-height 0.8; samples 1 }", "").unwrap();
        let t = c.eddy_probe.unwrap().tap.unwrap();
        assert_eq!((t.speed, t.arm(), t.samples), (2.0, 0.8, 1));
    }

    /// Values no printer has: an error, no panic and no odd setting.
    #[test]
    fn values_out_of_every_range_are_refused() {
        for (i, tap) in [
            "speed #nan",
            "speed #inf",
            "speed 0",
            "speed 1e308",
            "samples 0",
            "samples 2.5",
            "samples 99999999999999999999",
            "max-press -1",
            "tolerance #nan",
            "adjust #-inf",
            "sensitivity 0",
        ]
        .iter()
        .enumerate()
        {
            let r = load(&format!("odd{i}"), &format!("tap {{ {tap} }}"), "");
            assert!(r.is_err(), "{tap}");
        }
        for (i, d) in ["#nan", "-1", "1e300"].iter().enumerate() {
            let r = load(&format!("far{i}"), "tap", &format!("random-distance {d}"));
            assert!(r.is_err(), "{d}");
        }
    }

    #[test]
    fn settings_that_cannot_work_are_refused() {
        for (i, (tap, homing, says)) in [
            ("tap { samples 4; max-samples 3 }", "", "max-samples"),
            (
                "tap { speed 5; start-height 1.6 }",
                "",
                "would look from only",
            ),
            ("tap { max-press 0.1 }", "", "begins to slow down"),
            ("tap { start-height 4.8 }", "", "calibration's top"),
            ("tap { press 1 }", "", "press"),
            ("tap", "random-distance 100", "not all inside"),
            ("tap", "random-distance -1", "0 to 100"),
            ("", "random-distance 5", "homing Z by tap"),
        ]
        .into_iter()
        .enumerate()
        {
            let e = load(&format!("bad{i}"), tap, homing).unwrap_err();
            assert!(e.contains(says), "{tap} {homing}: {e}");
        }
    }
}
