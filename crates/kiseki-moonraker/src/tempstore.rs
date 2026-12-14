// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `server.temperature_store`: the last [`SAMPLES`] readings of every
//! heater and temperature sensor, one a second, so that a front end's
//! graph is not empty when its page opens.
//!
//! The samples are taken from the Klipper view the shim already builds
//! ([`crate::view`]), by the names `heaters.available_sensors` lists, so
//! the store and the live values can never disagree about what a sensor
//! is called. A heater also carries its `targets` and `powers`, as
//! Moonraker's answer does. `speeds` belongs to Klipper's
//! `temperature_fan`, which Kiseki has not got, so no series carries it.
//!
//! Nothing here is persisted: a restart of the shim starts the graph
//! again, as a restart of Moonraker does.

use crate::view::Objects;
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

/// Samples kept per sensor (Moonraker's default: 1200, one a second, so
/// twenty minutes).
pub const SAMPLES: usize = 1200;
/// How often a sample is taken.
pub const INTERVAL: Duration = Duration::from_secs(1);
/// Sensors followed at once (a printer has a handful; this is the bound
/// that keeps a config reload from growing the store for ever).
pub const MAX_SERIES: usize = 64;

/// One sensor's history.
#[derive(Debug, Default, Clone)]
struct Series {
    /// It is a heater, so it has a target and a duty cycle.
    heater: bool,
    temperatures: VecDeque<f64>,
    targets: VecDeque<f64>,
    powers: VecDeque<f64>,
}

fn push(ring: &mut VecDeque<f64>, value: f64) {
    if ring.len() >= SAMPLES {
        ring.pop_front();
    }
    ring.push_back(value);
}

fn numbers(ring: &VecDeque<f64>) -> Value {
    Value::Array(
        ring.iter()
            .map(|v| Number::from_f64(*v).map_or(Value::Null, Value::Number))
            .collect(),
    )
}

/// The temperature history of every sensor.
#[derive(Debug, Default)]
pub struct TempStore {
    state: Mutex<BTreeMap<String, Series>>,
}

/// The names of the sensors and the heaters among them, as the view's
/// `heaters` object lists them.
fn sensor_names(view: &Objects) -> (Vec<String>, Vec<String>) {
    let list = |field: &str| -> Vec<String> {
        view.get("heaters")
            .and_then(|h| h.get(field))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    (list("available_sensors"), list("available_heaters"))
}

impl TempStore {
    /// A store with nothing in it.
    pub fn new() -> TempStore {
        TempStore::default()
    }

    /// Take one sample of every sensor the view lists. A sensor with no
    /// reading yet is left out until it has one; one that stops
    /// reporting keeps its last value, so every series stays the same
    /// length and a front end can line them up.
    pub fn sample(&self, view: &Objects) {
        let (sensors, heaters) = sensor_names(view);
        if sensors.is_empty() {
            // Nothing is configured, or the daemon is away: keep what is
            // there rather than filling it with zeros.
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A config reload can rename sensors; only what the printer has
        // now is followed.
        state.retain(|name, _| sensors.contains(name));
        for name in sensors.iter().take(MAX_SERIES) {
            let field = |f: &str| -> Option<f64> {
                view.get(name)
                    .and_then(|o| o.get(f))
                    .and_then(Value::as_f64)
            };
            let known = state.get(name).and_then(|s| s.temperatures.back().copied());
            let Some(temperature) = field("temperature").or(known) else {
                continue;
            };
            let series = state.entry(name.clone()).or_insert_with(|| Series {
                heater: heaters.contains(name),
                ..Series::default()
            });
            push(&mut series.temperatures, temperature);
            if series.heater {
                push(&mut series.targets, field("target").unwrap_or(0.0));
                push(&mut series.powers, field("power").unwrap_or(0.0));
            }
        }
    }

    /// The answer of `server.temperature_store`.
    pub fn answer(&self) -> Value {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Map::new();
        for (name, series) in state.iter() {
            let mut o = Map::new();
            o.insert("temperatures".into(), numbers(&series.temperatures));
            if series.heater {
                o.insert("targets".into(), numbers(&series.targets));
                o.insert("powers".into(), numbers(&series.powers));
            }
            out.insert(name.clone(), Value::Object(o));
        }
        Value::Object(out)
    }

    /// How many samples a sensor has (tests, and the shim's own checks).
    pub fn len(&self, name: &str) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .map_or(0, |s| s.temperatures.len())
    }

    /// Has nothing been sampled yet?
    pub fn is_empty(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }
}

/// Sample the temperatures once a second for as long as the shim runs.
pub fn poll(shim: std::sync::Arc<crate::Shim>) {
    while !shim.stopping() {
        shim.sleep(INTERVAL);
        if shim.stopping() || !shim.link.ready() {
            continue;
        }
        shim.temps.sample(&shim.view());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(hotend: Value, bed_target: f64, sensor: Value) -> Objects {
        let mut v: Objects = BTreeMap::new();
        v.insert(
            "heaters".into(),
            json!({
                "available_heaters": ["extruder", "heater_bed"],
                "available_sensors": ["extruder", "heater_bed", "temperature_sensor board"],
                "available_monitors": [],
            }),
        );
        v.insert(
            "extruder".into(),
            json!({"temperature": hotend, "target": 210.0, "power": 0.5}),
        );
        v.insert(
            "heater_bed".into(),
            json!({"temperature": 60.0, "target": bed_target, "power": 0.25}),
        );
        v.insert(
            "temperature_sensor board".into(),
            json!({"temperature": sensor}),
        );
        v
    }

    #[test]
    fn a_sample_carries_every_sensor_in_moonrakers_shape() {
        let store = TempStore::new();
        assert_eq!(store.answer(), json!({}), "empty until it has sampled");
        store.sample(&view(json!(205.0), 60.0, json!(34.5)));
        let a = store.answer();
        assert_eq!(a["extruder"]["temperatures"], json!([205.0]));
        assert_eq!(a["extruder"]["targets"], json!([210.0]));
        assert_eq!(a["extruder"]["powers"], json!([0.5]));
        assert_eq!(a["heater_bed"]["targets"], json!([60.0]));
        assert_eq!(a["temperature_sensor board"]["temperatures"], json!([34.5]));
        assert!(
            a["temperature_sensor board"].get("targets").is_none(),
            "a sensor has no target or power: {a}"
        );
        assert!(
            a["temperature_sensor board"].get("speeds").is_none(),
            "Kiseki has no temperature fan"
        );
    }

    #[test]
    fn the_ring_is_bounded_and_keeps_the_newest() {
        let store = TempStore::new();
        for i in 0..SAMPLES + 5 {
            store.sample(&view(json!(100.0 + i as f64), 60.0, json!(30.0)));
        }
        assert_eq!(store.len("extruder"), SAMPLES);
        let a = store.answer();
        let temps = a["extruder"]["temperatures"].as_array().cloned().unwrap();
        assert_eq!(temps.len(), SAMPLES);
        assert_eq!(
            temps.last().and_then(Value::as_f64),
            Some(100.0 + (SAMPLES + 4) as f64),
            "index 0 is the oldest"
        );
        assert_eq!(
            a["extruder"]["targets"].as_array().map(Vec::len),
            Some(SAMPLES)
        );
    }

    #[test]
    fn a_sensor_without_a_reading_waits_and_then_holds_its_value() {
        let store = TempStore::new();
        // The first sample arrives before the hotend has read anything.
        store.sample(&view(Value::Null, 60.0, json!(30.0)));
        assert_eq!(store.len("extruder"), 0, "nothing is made up for it");
        assert_eq!(store.len("heater_bed"), 1);
        store.sample(&view(json!(200.0), 60.0, json!(30.0)));
        assert_eq!(store.len("extruder"), 1);
        // It stops reporting: the last value is held, so the series stay
        // the same length.
        store.sample(&view(Value::Null, 60.0, json!(30.0)));
        assert_eq!(store.len("extruder"), 2);
        assert_eq!(store.len("heater_bed"), 3);
        assert_eq!(
            store.answer()["extruder"]["temperatures"],
            json!([200.0, 200.0])
        );
    }

    #[test]
    fn an_empty_view_keeps_what_was_sampled() {
        let store = TempStore::new();
        store.sample(&view(json!(205.0), 60.0, json!(34.5)));
        store.sample(&BTreeMap::new());
        assert_eq!(store.len("extruder"), 1, "a disconnect keeps the graph");
        assert!(!store.is_empty());
    }

    #[test]
    fn a_sensor_the_printer_no_longer_has_is_dropped() {
        let store = TempStore::new();
        store.sample(&view(json!(205.0), 60.0, json!(34.5)));
        assert_eq!(store.len("temperature_sensor board"), 1);
        // A config reload without that sensor.
        let mut fewer = view(json!(205.0), 60.0, json!(34.5));
        fewer.insert(
            "heaters".into(),
            json!({
                "available_heaters": ["extruder"],
                "available_sensors": ["extruder"],
                "available_monitors": [],
            }),
        );
        store.sample(&fewer);
        assert_eq!(store.len("temperature_sensor board"), 0);
        assert_eq!(store.len("extruder"), 2);
        assert_eq!(
            store.answer().as_object().map(Map::len),
            Some(1),
            "only what the printer has now"
        );
    }
}
