// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate tab offers what the config can do: a procedure the
//! `capabilities` object says is not available shows its key dimmed with
//! the daemon's reason; no object, or a `null` field, behaves as before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::calib::{MeshPanel, ProbePanel, ShaperPanel};
use crate::dump::{self, DashFixture};
use crate::panel::{KeyId, Panel, View};
use crate::tests_dash::{Tui, app};
use serde_json::{Value, json};

const NO_MESH: &str = "no `bed-mesh` in the printer config";
const NO_X: &str = "no accelerometer measures X: name one in resonance-test";

/// The Calibrate fixture (homed, idle) with `caps` as the `capabilities`
/// object (`None`: the object is not there).
fn with_caps(a: &mut Tui, caps: Option<Value>) {
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        if let Some(c) = caps {
            o["capabilities"] = c;
        }
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
}

fn ok() -> Value {
    json!({"available": true, "reason": null})
}

fn no(why: &str) -> Value {
    json!({"available": false, "reason": why})
}

fn caps(f: impl FnOnce(&mut Value)) -> Value {
    let mut c = json!({
        "probe": ok(), "bed_mesh": ok(), "z_tilt": ok(), "eddy_calibration": ok(),
        "resonance_x": ok(), "resonance_y": ok(),
    });
    f(&mut c);
    c
}

/// The reason key `k` of `p` is off (`None`: on).
fn why(a: &Tui, p: &dyn Panel, k: char) -> Option<String> {
    let cx = a.screen.cx(a.clock().now());
    let h = p
        .keys(&cx, View::Basic)
        .into_iter()
        .find(|h| h.keys == [KeyId::Char(k)])
        .unwrap_or_else(|| panic!("no key {k}"));
    h.enabled.err()
}

fn no_cap_reason(r: Option<String>) -> bool {
    r.is_none_or(|r| !r.contains("config") && !r.contains("accelerometer"))
}

#[test]
fn available_procedures_are_offered() {
    let (mut a, _c) = app(DashFixture::Idle, (140, 42));
    with_caps(&mut a, Some(caps(|_| {})));
    assert_eq!(why(&a, &MeshPanel::default(), 'm'), None);
    assert_eq!(why(&a, &MeshPanel::default(), 'l'), None);
    assert_eq!(why(&a, &ShaperPanel::default(), 'k'), None);
    assert_eq!(why(&a, &ShaperPanel::default(), 'r'), None);
    assert_eq!(why(&a, &ProbePanel::default(), 'e'), None);
}

#[test]
fn an_unavailable_procedure_is_dimmed_with_the_reason() {
    let (mut a, _c) = app(DashFixture::Idle, (140, 42));
    with_caps(
        &mut a,
        Some(caps(|c| {
            c["bed_mesh"] = no(NO_MESH);
            c["z_tilt"] = no("no `z-tilt` in the printer config");
            c["eddy_calibration"] = no("the config has no `eddy probe`");
            c["resonance_x"] = no(NO_X);
        })),
    );
    assert_eq!(
        why(&a, &MeshPanel::default(), 'm').as_deref(),
        Some(NO_MESH)
    );
    assert!(
        why(&a, &MeshPanel::default(), 'l')
            .unwrap()
            .contains("z-tilt")
    );
    assert!(
        why(&a, &ProbePanel::default(), 'e')
            .unwrap()
            .contains("eddy probe")
    );
    // X is the shaper panel's axis; Y is available: the arrows switch.
    let mut s = ShaperPanel::default();
    assert_eq!(why(&a, &s, 'k').as_deref(), Some(NO_X));
    assert_eq!(why(&a, &s, 'r').as_deref(), Some(NO_X));
    let now = a.clock().now();
    s.act(KeyId::Right, &a.screen.cx(now), View::Basic);
    assert_eq!(why(&a, &s, 'k'), None);
    assert_eq!(why(&a, &s, 'r'), None);
}

#[test]
fn an_object_that_is_missing_or_null_changes_nothing() {
    let (mut a, _c) = app(DashFixture::Idle, (140, 42));
    for c in [
        None,
        Some(json!({"probe": null, "bed_mesh": null, "z_tilt": null,
            "eddy_calibration": null, "resonance_x": null, "resonance_y": null})),
    ] {
        with_caps(&mut a, c);
        assert!(no_cap_reason(why(&a, &MeshPanel::default(), 'm')));
        assert!(no_cap_reason(why(&a, &MeshPanel::default(), 'l')));
        assert!(no_cap_reason(why(&a, &ShaperPanel::default(), 'k')));
        assert!(no_cap_reason(why(&a, &ShaperPanel::default(), 'r')));
        assert!(no_cap_reason(why(&a, &ProbePanel::default(), 'e')));
    }
}

#[test]
fn an_old_dump_without_the_object_loads() {
    // The shipped fixtures were captured before the object existed.
    let m = crate::tests_gate::model_with("dash-idle.json", |_| {});
    assert!(m.get("capabilities").is_none());
}

#[test]
fn the_config_reason_comes_before_the_machine_state() {
    // Not homed: the config reason still says what the config lacks.
    let (mut a, _c) = app(DashFixture::Idle, (140, 42));
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        o["toolhead"]["homed"] = json!({"x": false, "y": false, "z": false});
        o["capabilities"] = caps(|c| c["bed_mesh"] = no(NO_MESH));
    });
    a.screen.objs = Some(m);
    assert_eq!(
        why(&a, &MeshPanel::default(), 'm').as_deref(),
        Some(NO_MESH)
    );
    assert!(
        why(&a, &MeshPanel::default(), 'l')
            .unwrap()
            .contains("not homed")
    );
}

#[test]
fn an_unavailable_capability_without_a_reason_has_the_shared_fallback() {
    let (mut a, _c) = app(DashFixture::Idle, (140, 42));
    with_caps(
        &mut a,
        Some(caps(|c| {
            c["bed_mesh"] = json!({"available": false, "reason": null})
        })),
    );
    assert_eq!(
        why(&a, &MeshPanel::default(), 'm').as_deref(),
        Some("The printer config does not allow it.")
    );
}
