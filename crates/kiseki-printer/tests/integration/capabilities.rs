// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `capabilities` object against the daemon's refusals
//! (`docs/dev/09-host.md`, "The object model"), on every printer
//! config of `configs/printers/` and `configs/sim/` on the simulator in
//! virtual time. Each config comes up ready, motors enabled (nothing
//! homed, nothing moves); then each capability's procedure is called, and
//! once more after `G28` where the config's simulator rig homes. Not
//! available: it is refused with the capability's reason. Available: it
//! is refused only for a readiness reason (an explicit short list: not
//! homed, home X and Y first, not calibrated), any other refusal fails.
//! The
//! model's `capabilities` is the config's, and its ids are the ones the
//! macro resolver knows (`probes.<name>`, `accelerometers.<name>`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::objects::{Capability, ObjectsGetParams, ObjectsGetResult, ObjectsListResult};
use kiseki_api::{Call, GcodeRunParams, ProbeAtParams, ResonanceParams};
use kiseki_config::capabilities::Capabilities;
use kiseki_config::{LoadOptions, PrinterConfig, macros};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
        include_dirs: vec![root().join("configs"), root().join("configs/sim")],
        ..Default::default()
    }
}

/// Every printer config of `configs/printers/` and `configs/sim/` (not
/// board files, not the plugin example's manifest).
fn configs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for d in ["configs/printers", "configs/sim"] {
        let mut f: Vec<PathBuf> = std::fs::read_dir(root().join(d))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let n = p.file_name().unwrap().to_string_lossy();
                n.ends_with(".kdl") && !n.ends_with(".board.kdl")
            })
            .collect();
        f.sort();
        v.extend(f);
    }
    v
}

/// The capabilities as (name, rule result), in the object's field order.
fn named(k: &Capabilities) -> [(&'static str, &Result<(), String>); 7] {
    [
        ("probe", &k.probe),
        ("bed_mesh", &k.bed_mesh),
        ("z_tilt", &k.z_tilt),
        ("quad_gantry_level", &k.quad_gantry_level),
        ("eddy_calibration", &k.eddy_calibration),
        ("resonance_x", &k.resonance_x),
        ("resonance_y", &k.resonance_y),
    ]
}

/// Call the procedure of capability `name`; `Err` is its refusal text.
fn call(c: &LocalClient, cfg: &PrinterConfig, name: &str) -> Result<(), String> {
    let gcode = |line: &str| {
        c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
            .map(|_| ())
            .map_err(|e| e.message)
    };
    let resonance = |axis: &str| {
        c.call(Call::ResonanceCheck(ResonanceParams {
            axis: axis.into(),
            ..Default::default()
        }))
        .map(|_| ())
        .map_err(|e| e.message)
    };
    let mid = |i: usize| (cfg.axes[i].min + cfg.axes[i].max) / 2.0;
    match name {
        "probe" => c
            .call(Call::ProbeAt(ProbeAtParams {
                x: mid(0),
                y: mid(1),
                ..Default::default()
            }))
            .map(|_| ())
            .map_err(|e| e.message),
        "bed_mesh" => gcode("BED_MESH_CALIBRATE"),
        "z_tilt" => gcode("Z_TILT_ADJUST"),
        "quad_gantry_level" => gcode("QUAD_GANTRY_LEVEL"),
        "eddy_calibration" => c.call(Call::EddyStart).map(|_| ()).map_err(|e| e.message),
        "resonance_x" => resonance("x"),
        "resonance_y" => resonance("y"),
        _ => unreachable!("{name}"),
    }
}

/// The refusals of the moment an available procedure may give: the
/// machine is not homed, or not calibrated. Anything else is a reason of
/// the config, which the capability must have given.
const READINESS: [&str; 3] = ["not homed", "home X and Y first", "not calibrated"];

/// One config under the daemon, ready, nothing homed.
struct Rig {
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    fn spawn(tag: &str, cfg: PrinterConfig, seed: u64) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-capabilities-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..SimOptions::default()
        });
        let mut o = DaemonOptions::new(tag, Ok(cfg), source, &dir);
        o.retry = None;
        let daemon = Daemon::spawn(&clock, o).unwrap();
        oneshot::wait_ready(&daemon.handle().client(), &Signals::default())
            .unwrap_or_else(|e| panic!("{tag}: not ready: {e:?}"));
        // Motors enabled (the machine `ready`); nothing homed.
        daemon
            .handle()
            .client()
            .call(Call::GcodeRun(GcodeRunParams { line: "M17".into() }))
            .unwrap_or_else(|e| panic!("{tag}: M17: {}", e.message));
        Rig {
            daemon: Some(daemon),
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Each capability against its procedure's refusal on a running config.
fn check(
    n: &str,
    c: &LocalClient,
    cfg: &PrinterConfig,
    k: &Capabilities,
    homed: bool,
    seen: &mut [(usize, usize); 7],
) {
    for (i, (name, rule)) in named(k).into_iter().enumerate() {
        let r = call(c, cfg, name);
        let _ = c.call(Call::EddyAbort);
        match rule {
            Err(why) => {
                if !homed {
                    seen[i].1 += 1;
                }
                let e = r.expect_err(&format!("{n}: {name} is not available but ran"));
                assert!(
                    e.contains(why.as_str()),
                    "{n}: {name} refused with `{e}`, not its reason `{why}` (homed {homed})"
                );
            }
            Ok(()) => {
                if !homed {
                    seen[i].0 += 1;
                }
                if let Err(e) = r {
                    assert!(
                        READINESS.iter().any(|w| e.contains(w)),
                        "{n}: {name} is available but refused for a reason that is not readiness (homed {homed}): {e}"
                    );
                }
            }
        }
    }
}

#[test]
fn capabilities_agree_with_the_refusals_on_every_config() {
    let loaded: Vec<(String, PrinterConfig)> = configs()
        .into_iter()
        .map(|p| {
            let n = p.file_stem().unwrap().to_string_lossy().to_string();
            let c = PrinterConfig::load(&p, &opts()).unwrap_or_else(|e| panic!("{n}: {e}"));
            (n, c)
        })
        .collect();
    let mut seen = [(0usize, 0usize); 7];
    let mut homed_configs = 0;
    for (seed, (n, cfg)) in loaded.into_iter().enumerate() {
        let k = cfg.capabilities();
        let ids = macros::object_ids(&cfg);
        let rig = Rig::spawn(
            &n,
            kiseki_machine::sim::with_model_calibration(cfg.clone()),
            100 + seed as u64,
        );
        let c = rig.client();
        // The model's ids are the macro resolver's, the new collections
        // among them.
        let list: ObjectsListResult =
            serde_json::from_value(c.call(Call::ObjectsList).unwrap()).unwrap();
        let model_ids: Vec<(String, _)> =
            list.objects.into_iter().map(|e| (e.id, e.kind)).collect();
        assert_eq!(model_ids, ids, "{n}: the model's ids");
        // The published object is the config's.
        let got: ObjectsGetResult = serde_json::from_value(
            c.call(Call::ObjectsGet(ObjectsGetParams {
                select: [("capabilities".to_string(), None)].into(),
            }))
            .unwrap(),
        )
        .unwrap();
        for (name, rule) in named(&k) {
            let want = serde_json::to_value(Capability::of(rule)).unwrap();
            assert_eq!(
                got.objects["capabilities"][name], want,
                "{n}: capabilities.{name}"
            );
        }
        check(&n, &c, &cfg, &k, false, &mut seen);
        // The same after homing, where the config's rig homes.
        if c.call(Call::GcodeRun(GcodeRunParams { line: "G28".into() }))
            .is_ok()
        {
            homed_configs += 1;
            check(&n, &c, &cfg, &k, true, &mut seen);
        }
    }
    assert!(homed_configs >= 10, "only {homed_configs} configs home");
    // Both ways happen for every capability across the configs.
    for (i, (a, u)) in seen.iter().enumerate() {
        assert!(
            *a > 0 && *u > 0,
            "capability {i}: {a} configs have it, {u} do not"
        );
    }
}
