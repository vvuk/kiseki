// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One connection's printer-object subscription and the deltas it is
//! sent. Pure: a selection, the last values sent, and the difference
//! against a fresh [`crate::view::Objects`].
//!
//! Moonraker's contract (`docs/moonraker-shim-proposal.md` section 5.3):
//! `printer.objects.query` and `.subscribe` answer with a **full**
//! snapshot of the fields asked for; afterwards every change of those
//! fields goes out as `notify_status_update [delta, eventtime]`, where
//! the delta holds only the objects and fields that changed. An object
//! named in a selection that this shim does not have is left out of both
//! (a front end asking for an object this shim does not build is not an
//! error).

use crate::view::Objects;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// What a client follows: object name -> the fields it wants (`None`:
/// every field).
pub type Selection = BTreeMap<String, Option<Vec<String>>>;

/// Read a selection from the `objects` parameter of `printer.objects.*`.
pub fn selection_of(objects: &Map<String, Value>) -> Selection {
    objects
        .iter()
        .map(|(name, fields)| {
            let want = match fields {
                Value::Array(a) => Some(
                    a.iter()
                        .filter_map(|f| f.as_str().map(str::to_string))
                        .collect(),
                ),
                _ => None,
            };
            (name.clone(), want)
        })
        .collect()
}

/// The fields of `object` a selection asks for.
fn project(object: &Value, want: Option<&Vec<String>>) -> Map<String, Value> {
    let Value::Object(all) = object else {
        return Map::new();
    };
    match want {
        None => all.clone(),
        Some(fields) => fields
            .iter()
            .filter_map(|f| all.get(f).map(|v| (f.clone(), v.clone())))
            .collect(),
    }
}

/// A connection's subscription.
#[derive(Debug, Clone, Default)]
pub struct Subscription {
    /// What it follows (empty: nothing).
    select: Selection,
    /// The values last sent to it.
    sent: BTreeMap<String, Map<String, Value>>,
}

impl Subscription {
    /// Follows nothing.
    pub fn new() -> Subscription {
        Subscription::default()
    }

    /// Does it follow anything?
    pub fn is_empty(&self) -> bool {
        self.select.is_empty()
    }

    /// A full snapshot of a selection against `view` (the answer to
    /// `printer.objects.query`), without touching what this subscription
    /// has sent.
    pub fn snapshot(select: &Selection, view: &Objects) -> Map<String, Value> {
        select
            .iter()
            .filter_map(|(name, want)| {
                let object = view.get(name)?;
                Some((name.clone(), Value::Object(project(object, want.as_ref()))))
            })
            .collect()
    }

    /// Replace the selection and answer with its snapshot; what the
    /// snapshot holds counts as sent, so the next delta carries only
    /// later changes. An empty selection cancels the subscription.
    pub fn subscribe(&mut self, select: Selection, view: &Objects) -> Map<String, Value> {
        self.select = select;
        self.sent.clear();
        let snapshot = Subscription::snapshot(&self.select, view);
        for (name, value) in &snapshot {
            if let Value::Object(o) = value {
                self.sent.insert(name.clone(), o.clone());
            }
        }
        snapshot
    }

    /// Forget what has been sent, so the next delta carries the whole
    /// selection again (the daemon came back and the view was rebuilt).
    pub fn resend(&mut self) {
        self.sent.clear();
    }

    /// What changed in the selection since the last snapshot or delta
    /// (`None`: nothing, so nothing is sent). An object that appears
    /// later comes with every selected field; one that goes away is not
    /// mentioned (Klipper's objects do not come and go).
    pub fn delta(&mut self, view: &Objects) -> Option<Map<String, Value>> {
        if self.select.is_empty() {
            return None;
        }
        let mut changed: Map<String, Value> = Map::new();
        for (name, want) in &self.select {
            let Some(object) = view.get(name) else {
                continue;
            };
            let now = project(object, want.as_ref());
            let before = self.sent.get(name);
            let mut fields = Map::new();
            for (field, value) in &now {
                let same = before.and_then(|b| b.get(field)) == Some(value);
                if !same {
                    fields.insert(field.clone(), value.clone());
                }
            }
            if !fields.is_empty() {
                changed.insert(name.clone(), Value::Object(fields));
            }
            self.sent.insert(name.clone(), now);
        }
        (!changed.is_empty()).then_some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(temp: f64, state: &str) -> Objects {
        let mut v = Objects::new();
        v.insert(
            "extruder".into(),
            json!({"temperature": temp, "target": 210.0, "power": 0.5}),
        );
        v.insert(
            "print_stats".into(),
            json!({"state": state, "filename": "a.gcode"}),
        );
        v
    }

    #[test]
    fn a_selection_is_read_from_the_objects_parameter() {
        let params: Map<String, Value> =
            serde_json::from_str(r#"{"extruder":["temperature"],"toolhead":null}"#).unwrap();
        let s = selection_of(&params);
        assert_eq!(s["extruder"], Some(vec!["temperature".to_string()]));
        assert_eq!(s["toolhead"], None);
    }

    #[test]
    fn the_subscribe_answer_is_a_full_snapshot_of_what_was_asked() {
        let mut sub = Subscription::new();
        let select = selection_of(
            &serde_json::from_str(
                r#"{"extruder":["temperature"],"print_stats":null,"bed_mesh":null}"#,
            )
            .unwrap(),
        );
        let snap = sub.subscribe(select, &view(200.0, "printing"));
        assert_eq!(snap["extruder"], json!({"temperature": 200.0}));
        assert_eq!(
            snap["print_stats"],
            json!({"state": "printing", "filename": "a.gcode"})
        );
        assert!(
            !snap.contains_key("bed_mesh"),
            "an object this shim has not got is left out"
        );
        // Nothing changed yet.
        assert_eq!(sub.delta(&view(200.0, "printing")), None);
    }

    #[test]
    fn a_delta_carries_only_the_changed_fields_of_the_selection() {
        let mut sub = Subscription::new();
        let select = selection_of(
            &serde_json::from_str(r#"{"extruder":["temperature"],"print_stats":null}"#).unwrap(),
        );
        sub.subscribe(select, &view(200.0, "printing"));
        let d = sub.delta(&view(201.5, "printing")).expect("a change");
        assert_eq!(d, {
            let mut m = Map::new();
            m.insert("extruder".into(), json!({"temperature": 201.5}));
            m
        });
        // The same values again: nothing.
        assert_eq!(sub.delta(&view(201.5, "printing")), None);
        let d = sub.delta(&view(201.5, "complete")).expect("a change");
        assert_eq!(d["print_stats"], json!({"state": "complete"}));
        assert!(!d.contains_key("extruder"));
    }

    #[test]
    fn a_field_outside_the_selection_never_appears() {
        let mut sub = Subscription::new();
        let select = selection_of(&serde_json::from_str(r#"{"extruder":["target"]}"#).unwrap());
        sub.subscribe(select, &view(200.0, "printing"));
        assert_eq!(
            sub.delta(&view(230.0, "printing")),
            None,
            "temperature is not wanted"
        );
    }

    #[test]
    fn an_empty_selection_follows_nothing() {
        let mut sub = Subscription::new();
        sub.subscribe(
            selection_of(&serde_json::from_str(r#"{"extruder":null}"#).unwrap()),
            &view(200.0, "printing"),
        );
        assert!(!sub.is_empty());
        let snap = sub.subscribe(Selection::new(), &view(200.0, "printing"));
        assert!(snap.is_empty() && sub.is_empty());
        assert_eq!(sub.delta(&view(300.0, "complete")), None);
    }

    /// After the daemon came back the whole selection goes out again,
    /// even the fields that read as they did before the outage
    /// (review finding 11).
    #[test]
    fn resend_sends_the_whole_selection_again() {
        let mut sub = Subscription::new();
        let select = selection_of(
            &serde_json::from_str(r#"{"extruder":["temperature"],"print_stats":null}"#).unwrap(),
        );
        sub.subscribe(select, &view(200.0, "printing"));
        assert_eq!(sub.delta(&view(200.0, "printing")), None, "nothing changed");
        sub.resend();
        let d = sub
            .delta(&view(200.0, "printing"))
            .expect("the whole selection");
        assert_eq!(d["extruder"], json!({"temperature": 200.0}));
        assert_eq!(
            d["print_stats"],
            json!({"state": "printing", "filename": "a.gcode"})
        );
        assert_eq!(sub.delta(&view(200.0, "printing")), None, "and then quiet");
    }

    #[test]
    fn an_object_that_appears_later_comes_with_all_its_fields() {
        let mut sub = Subscription::new();
        sub.subscribe(
            selection_of(&serde_json::from_str(r#"{"heater_bed":null}"#).unwrap()),
            &view(200.0, "printing"),
        );
        let mut later = view(200.0, "printing");
        later.insert("heater_bed".into(), json!({"temperature": 60.0}));
        let d = sub.delta(&later).expect("the new object");
        assert_eq!(d["heater_bed"], json!({"temperature": 60.0}));
    }
}
