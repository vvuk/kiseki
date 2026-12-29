// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The web UI's typed model of the API (`web/src/lib/api/types.ts`) is
//! checked against these Rust types through a fixture, the way the
//! telemetry types are (`crates/kiseki-monitor/tests/schema.rs`):
//!
//! 1. This test builds the hello, one request and one result per method,
//!    an error response and one notification per topic with **every field
//!    set** (every `Option` is `Some`, every list non-empty; `ext` stays
//!    empty: its content is not typed), written as struct literals without
//!    `..Default::default()`, so a field added, removed or renamed in
//!    `kiseki-api` stops this file compiling.
//! 2. It compares their JSON with the committed
//!    `web/src/lib/api/fixture.json` and fails on any difference
//!    (`KISEKI_UPDATE_FIXTURE=1 cargo test -p kiseki-api --test fixture`
//!    rewrites it).
//! 3. On the web side `npm run check` asserts that the deep key set and
//!    leaf types of the fixture equal those of the TypeScript types
//!    (`web/src/lib/api/schema-check.ts`), and `npm test` parses it.
//! 4. Enum values: the fixture's `enums` lists every variant of every
//!    string enum (see [`enums`]); `npm test` (`schema.test.ts`) asserts
//!    each list equals the TypeScript union's value list, and that every
//!    enum-typed value elsewhere in the fixture is one of them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::objects::*;
use kiseki_api::*;
use serde_json::{Value, json};
use std::path::PathBuf;

/// An event's motors.
fn motors() -> driver::MotorsEvent {
    driver::MotorsEvent {
        change: driver::MotorChange::Homed,
        axis: Some("x".into()),
        motors: vec![driver::MotorMark {
            name: "stepper-x".into(),
            usteps: Some(-1205),
            reference_epoch: 7,
        }],
    }
}

/// `t_s` of the fixture's state document.
const STATE_T: f64 = 12.5;

/// A calibration's result.
fn heater_result() -> HeaterCalibrateResult {
    HeaterCalibrateResult {
        heater: "hotend".into(),
        model: Some(HeaterModel {
            gain: 300.0,
            time_constant: 120.0,
            dead_time: 4.5,
            fan_loss: 0.15,
            power_fall: 0.4,
            ambient: 22.0,
        }),
        rms: Some(0.05),
        // Every field, for the shape: a real result has the
        // fields of one method.
        pid: Some(kiseki_api::HeaterPid {
            gains: kiseki_api::HeaterPidGains {
                kp: 0.17,
                ki: 0.007,
                kd: 0.3,
            },
            ziegler_nichols: kiseki_api::HeaterPidGains {
                kp: 0.22,
                ki: 0.04,
                kd: 0.31,
            },
            period: 11.1,
            swing: 3.5,
        }),
        seconds: 420.0,
        samples: Some(1600),
        saved: Some("/etc/kiseki/ender3.saved-data.kdl".into()),
        not_saved: Some("cannot write".into()),
        config_text: "control \"model\" { gain 300; }".into(),
        output: vec!["done in 420 s".into()],
    }
}

fn job_status() -> JobStatus {
    JobStatus {
        name: "benchy.gcode".into(),
        state: "failed".into(),
        id: Some("i-1".into()),
        reason: Some("line 12: cold extrusion".into()),
        line: 120,
        read_line: 150,
        total_lines: Some(9000),
        bytes: 4096,
        total_bytes: Some(300_000),
        layer: Some(2),
        progress: Some(0.1),
        z_mm: Some(0.4),
        elapsed_s: 30.5,
        paused_s: 1.5,
        remaining_s: Some(270.5),
        waiting: Some("heating hotend".into()),
        current_object: Some("b".into()),
        excluded_objects: vec!["a".into()],
        object_count: 3,
    }
}

fn state() -> StateDoc {
    // `state.get` is exactly the document view of the fixture's model: the
    // daemon builds it with `Model::state_doc` (`core.rs` `store_model`).
    // Deriving the fixture's state from the model pins that mapping (the
    // committed fixture.json then changes if `state_doc` does).
    model().state_doc(STATE_T)
}

fn link_counters() -> LinkCounters {
    LinkCounters {
        sent_messages: 120,
        sent_bytes: 4096,
        received_messages: 130,
        received_bytes: 2048,
    }
}

fn heater_hold() -> HeaterHold {
    HeaterHold {
        name: "hotend".into(),
        target: Some(205.0),
        min: Some(-0.5),
        max: Some(0.5),
        samples: 40,
        earlier: 0,
        settled_now: true,
        temp: Some(204.5),
        target_now: 205.0,
    }
}

fn diagnostics() -> Diagnostics {
    Diagnostics {
        devices: vec![DeviceDiagnostics {
            name: "main".into(),
            clock_ppm: 12.5,
            clock_uncertainty_us: 1.5,
            clock_samples: 32,
            link: link_counters(),
        }],
        clock_samples: 64,
        heaters: vec![HeaterDiagnostics {
            name: "hotend".into(),
            c_per_code: Some(0.25),
        }],
        motor_position: [Some(10.5), Some(20.5), Some(0.55)],
        mesh: Some(MeshCorrection {
            x: 10.5,
            y: 20.5,
            logical_z: 0.5,
            motor_z: 0.55,
            mesh: 0.05,
            fade: 1.0,
        }),
        motors: vec![MotorDiagnostics {
            stepper: "x".into(),
            device: "main".into(),
            index: 0,
            usteps: Some(1680),
            mm: 10.5,
        }],
        sim_toolhead: Some([10.5, 20.5, 0.55]),
        can_bus: Some(CanBusDiagnostics { frames: 5000 }),
    }
}

fn eddy_reading() -> EddyReading {
    EddyReading {
        freq_hz: 3_101_234.5,
        std_hz: 2.5,
        samples: 40,
        errors: 1,
        far: 0,
        at: "height".into(),
        height_mm: Some(1.25),
        text: "3101234.5 Hz (± 2.5 Hz, 40 samples, DATA 1234567), height 1.2500 mm".into(),
    }
}

fn eddy_calibration() -> EddyCalibration {
    EddyCalibration {
        points: 51,
        range_mm: [0.0, 5.0],
        freq_hz: [3_000_000.5, 3_200_000.5],
        rms_mm: 0.0025,
        max_residual_mm: 0.005,
    }
}

fn eddy_state() -> EddyState {
    EddyState {
        name: "eddy".into(),
        problem: Some("chip ids do not match".into()),
        calibrated: Some(eddy_calibration()),
        uncalibrated: Some("not calibrated".into()),
        correction: Some(EddyCorrection {
            at_mm: 2.5,
            offset_mm: -0.125,
            scale: 0.9375,
        }),
        tap: Some(EddyTap {
            sensitivity_hz: 800.0,
            adjust_mm: 0.0625,
            homed: Some(EddyTapHomed {
                x: 75.5,
                y: 74.25,
                z: -0.125,
                spread: 0.0078125,
                samples: 3,
                taps: 4,
                pressed: 0.09375,
            }),
            measured: Some(EddySensitivity {
                lowest_hz: 390.0,
                highest_hz: 980.0,
                recommended_hz: 620.0,
                press_mm: 0.0625,
                press_max_mm: 0.078125,
                touches: 5,
                above_bed: 12,
            }),
        }),
        session: Some(EddySessionState {
            id: 4_503_599_627_370_495,
            started_by: 2,
            step: "sweeping".into(),
        }),
        last_reading: Some(eddy_reading()),
        last_reading_t_s: Some(10.5),
        sweep: Some(EddySweep {
            index: 12,
            total: 51,
            z: 3.75,
        }),
        last_result: Some(EddyLastResult {
            ok: true,
            message: "51 points, fit RMS 0.0025 mm".into(),
            calibration: Some(eddy_calibration()),
        }),
        closed: Some("machine.disable: the motors were released".into()),
    }
}

fn diagnostic() -> setup::Diagnostic {
    setup::Diagnostic {
        severity: setup::Severity::Warning,
        file: Some("printer".into()),
        path: "/home/u/.config/kiseki/printer.kdl".into(),
        line: Some(3),
        col: Some(1),
        message: "example".into(),
        help: Some("how to fix it".into()),
    }
}

/// A refusal that leaves the nozzle on the bed, as the daemon sends it:
/// the client recognises it by `data`.
fn error() -> ApiError {
    let e = ApiError {
        code: ErrorCode::Refused,
        message: "homing z: the nozzle may be resting on the bed".into(),
        summary: Some(Summary::Idle),
        data: None,
    }
    .mark_nozzle_on_bed();
    assert!(e.data.is_some());
    e
}

/// Every variant of every enum that crosses the wire as a string. The
/// `match` in each has no wildcard: a variant added in `kiseki-api` stops
/// this file compiling until it is listed.
fn enums() -> Value {
    let summary = [
        Summary::ConfigError,
        Summary::NoDevice,
        Summary::Connecting,
        Summary::Idle,
        Summary::Printing,
        Summary::Paused,
        Summary::Faulted,
        Summary::Shutdown,
    ];
    for v in &summary {
        match v {
            Summary::ConfigError
            | Summary::NoDevice
            | Summary::Connecting
            | Summary::Idle
            | Summary::Printing
            | Summary::Paused
            | Summary::Faulted
            | Summary::Shutdown => {}
        }
    }
    let error_code = [
        ErrorCode::BadRequest,
        ErrorCode::UnknownMethod,
        ErrorCode::State,
        ErrorCode::Refused,
        ErrorCode::Fault,
        ErrorCode::Busy,
        ErrorCode::Cancelled,
        ErrorCode::NotFound,
        ErrorCode::Io,
        ErrorCode::TooLarge,
        ErrorCode::Unauthorized,
        ErrorCode::Unavailable,
        ErrorCode::Timeout,
        ErrorCode::Conflict,
        ErrorCode::Forbidden,
    ];
    for v in &error_code {
        match v {
            ErrorCode::BadRequest
            | ErrorCode::UnknownMethod
            | ErrorCode::State
            | ErrorCode::Refused
            | ErrorCode::Fault
            | ErrorCode::Busy
            | ErrorCode::Cancelled
            | ErrorCode::NotFound
            | ErrorCode::Io
            | ErrorCode::TooLarge
            | ErrorCode::Unauthorized
            | ErrorCode::Unavailable
            | ErrorCode::Timeout
            | ErrorCode::Conflict
            | ErrorCode::Forbidden => {}
        }
    }
    for v in &TOPICS {
        match v {
            Topic::Event | Topic::Console | Topic::Job | Topic::Objects => {}
        }
    }
    let session = [
        Session::None,
        Session::Connecting,
        Session::Up,
        Session::Closing,
    ];
    for v in &session {
        match v {
            Session::None | Session::Connecting | Session::Up | Session::Closing => {}
        }
    }
    let level = [Level::Info, Level::Warn, Level::Error];
    for v in &level {
        match v {
            Level::Info | Level::Warn | Level::Error => {}
        }
    }
    let reload = [
        ReloadOutcome::Unchanged,
        ReloadOutcome::Invalid,
        ReloadOutcome::Reloaded,
    ];
    for v in &reload {
        match v {
            ReloadOutcome::Unchanged | ReloadOutcome::Invalid | ReloadOutcome::Reloaded => {}
        }
    }
    let abort = [
        AbortEffect::Nothing,
        AbortEffect::Signalled,
        AbortEffect::NotAbortable,
    ];
    for v in &abort {
        match v {
            AbortEffect::Nothing | AbortEffect::Signalled | AbortEffect::NotAbortable => {}
        }
    }
    for v in &KINDS {
        match v {
            Kind::Daemon
            | Kind::Config
            | Kind::Capabilities
            | Kind::Machine
            | Kind::Motion
            | Kind::Toolhead
            | Kind::Shaper
            | Kind::GcodeOffset
            | Kind::Factors
            | Kind::Heater
            | Kind::Fan
            | Kind::Sensor
            | Kind::Led
            | Kind::Device
            | Kind::Stepper
            | Kind::Job
            | Kind::JobReport
            | Kind::Files
            | Kind::Mesh
            | Kind::EddyCalibration
            | Kind::Probe
            | Kind::Accelerometer
            | Kind::Sim
            | Kind::Plugin => {}
        }
    }
    let class = [
        FieldClass::Live,
        FieldClass::Static,
        FieldClass::Diagnostic,
        FieldClass::MacroOnly,
        FieldClass::Reserved,
    ];
    for v in &class {
        match v {
            FieldClass::Live
            | FieldClass::Static
            | FieldClass::Diagnostic
            | FieldClass::MacroOnly
            | FieldClass::Reserved => {}
        }
    }
    let ext_host = [
        ext::HostStatus::Starting,
        ext::HostStatus::Ready,
        ext::HostStatus::Restarting,
        ext::HostStatus::Failed,
    ];
    for v in &ext_host {
        match v {
            ext::HostStatus::Starting
            | ext::HostStatus::Ready
            | ext::HostStatus::Restarting
            | ext::HostStatus::Failed => {}
        }
    }
    json!({
        "kind": KINDS,
        "ext_host_status": ext_host,
        "field_class": class,
        "summary": summary,
        "reload_outcome": reload,
        "abort_effect": abort,
        "error_code": error_code,
        "topic": TOPICS,
        "session": session,
        "level": level,
    })
}

fn mesh_state() -> MeshState {
    MeshState {
        min: [20.0, 20.0],
        max: [200.0, 200.0],
        count: [2, 2],
        z: vec![vec![0.0, 0.1], vec![-0.05, 0.02]],
        reference: [117.5, 117.5],
        shift: 0.03,
        fade: [1.0, 10.0],
        stats: MeshStatsState {
            min: -0.05,
            max: 0.1,
            range: 0.15,
            rms_from_plane: 0.01,
            mean: 0.0175,
        },
        active: true,
        text: vec!["in force".into()],
    }
}

fn some3(x: f64) -> Axes3Opt {
    Axes3Opt {
        x: Some(x),
        y: Some(x + 1.0),
        z: Some(x + 2.0),
    }
}

/// One instance of every kind, every field set (every `Option` is `Some`,
/// every list non-empty), with the id it has in the fixture's model.
fn kinds() -> Vec<(&'static str, Object)> {
    let toolhead = ToolheadObj {
        id: Some("toolheads.t0".into()),
        name: Some("left".into()),
        tool: Some(0),
        active: true,
        position: Axes4Opt {
            x: Some(1.0),
            y: Some(2.0),
            z: Some(3.0),
            e: Some(4.0),
        },
        live_position: some3(1.0),
        homed: AxesBool {
            x: true,
            y: true,
            z: false,
        },
        filament_diameter: Some(1.75),
        nozzle_diameter: Some(0.4),
        heater: Some("heaters.hotend".into()),
        part_fan: Some("fans.part".into()),
        extruder_steppers: Some(vec!["steppers.extruder".into()]),
        offset: Axes3::default(),
        firmware_retraction: true,
    };
    let st = diagnostics();
    vec![
        (
            "daemon",
            Object::Daemon(DaemonObj {
                summary: Summary::Printing,
                session: Session::Up,
                last_error: Some("no device".into()),
                queue_running: Some("job.start".into()),
                queue_pending: 1,
                estop_latched: false,
                instance: "5f1c0a9e3b7d2468".into(),
                version: "0.1.0".into(),
                started_wall: Some(1_765_000_000.5),
                ext_hosts: vec![ext::HostState {
                    plugin: "tune".into(),
                    state: ext::HostStatus::Restarting,
                    pid: Some(1234),
                    restarts: 1,
                    last_error: Some("it exited (exit status: 1)".into()),
                }],
            }),
        ),
        (
            "config",
            Object::Config(ConfigObj {
                ok: true,
                file: "trident.kdl".into(),
                errors: vec!["warning: x".into()],
                kind: setup::ConfigKind::Ok,
                diagnostics: vec![diagnostic()],
                axes: ConfigAxes {
                    x: AxisRange {
                        min: Some(0.0),
                        max: Some(250.0),
                        homing: Some("sensorless".into()),
                    },
                    y: AxisRange {
                        min: Some(0.0),
                        max: Some(250.0),
                        homing: Some("switch".into()),
                    },
                    z: AxisRange {
                        min: Some(-2.0),
                        max: Some(250.0),
                        homing: Some("eddy".into()),
                    },
                },
                kinematics: KinematicsLimits {
                    max_velocity: Some(300.0),
                    max_accel: Some(3000.0),
                    square_corner_velocity: Some(5.0),
                },
            }),
        ),
        (
            "capabilities",
            // Every reason set (the fixture has every `Option` filled).
            Object::Capabilities(CapabilitiesObj {
                probe: Some(Capability {
                    available: false,
                    reason: Some("the Z axis has no homing".into()),
                }),
                bed_mesh: Some(Capability {
                    available: false,
                    reason: Some("the Z axis has no homing".into()),
                }),
                z_tilt: Some(Capability {
                    available: false,
                    reason: Some(
                        "no `z-tilt` in the printer config (pivots and probe points, docs/config.md \"Z tilt\")"
                            .into(),
                    ),
                }),
                quad_gantry_level: Some(Capability {
                    available: false,
                    reason: Some(
                        "no `quad-gantry-level` in the printer config (docs/config.md \"Quad gantry level\")"
                            .into(),
                    ),
                }),
                eddy_calibration: Some(Capability {
                    available: false,
                    reason: Some("the config has no `eddy probe`".into()),
                }),
                resonance_x: Some(Capability {
                    available: false,
                    reason: Some("no accelerometer measures X: name one in resonance-test (`accel \"NAME\" axes=\"x\"`)".into()),
                }),
                resonance_y: Some(Capability {
                    available: false,
                    reason: Some(
                        "no accelerometer measures Y: name one in resonance-test (`accel \"NAME\" axes=\"y\"`)"
                            .into(),
                    ),
                }),
            }),
        ),
        (
            "machine",
            Object::Machine(MachineObj {
                state: Some("faulted".into()),
                reason: Some("emergency stop (api)".into()),
                release_in_s: Some(3.5),
                fault_released: Some(false),
                idle_timeout_s: Some(1800.0),
                idle_release_in_s: Some(1200.0),
                age_s: 0.25,
                lock_hold_max_s: Some(0.012),
                clock_samples: Some(40),
                motor_position: some3(10.0),
                mesh_correction: st.mesh.clone(),
            }),
        ),
        (
            "motion",
            Object::Motion(MotionObj {
                velocity: Some(200.0),
                accel: Some(3000.0),
                square_corner_velocity: Some(5.0),
                last_move: LastMove {
                    cruise: Some(150.0),
                },
            }),
        ),
        ("toolheads.t0", Object::Toolhead(toolhead.clone())),
        ("toolhead", Object::Toolhead(toolhead)),
        (
            "shaper",
            Object::Shaper(ShaperObj {
                x: ShaperAxis {
                    kind: Some("mzv".into()),
                    frequency: Some(52.5),
                    damping: Some(0.1),
                },
                y: ShaperAxis {
                    kind: Some("none".into()),
                    frequency: Some(40.0),
                    damping: Some(0.1),
                },
            }),
        ),
        (
            "gcode_offset",
            Object::GcodeOffset(GcodeOffsetObj {
                x: 0.0,
                y: 0.0,
                z: 0.05,
            }),
        ),
        (
            "factors",
            Object::Factors(FactorsObj {
                speed: 90.0,
                flow: 105.0,
            }),
        ),
        (
            "heaters.bed",
            Object::Heater(HeaterObj {
                temp: Some(59.8),
                target: Some(60.0),
                duty: Some(0.41),
                control: Some("model".into()),
                max_target: Some(120.0),
                min_extrude_temp: Some(170.0),
                kind: Some("bed".into()),
                c_per_code: Some(0.05),
            }),
        ),
        (
            "fans.part",
            Object::Fan(FanObj {
                duty: Some(0.5),
                set_duty: Some(0.5),
                heater: Some("extruder".into()),
                forced: Some(false),
                rule: Some("with-motors".into()),
            }),
        ),
        (
            "sensors.chamber",
            Object::Sensor(SensorObj {
                temp: Some(31.0),
                fault: Some("open circuit".into()),
            }),
        ),
        (
            "leds.status",
            Object::Led(LedObj {
                kind: "neopixel".into(),
                brightness: Some(0.5),
                colors: Some(vec![[1.0, 0.0, 0.0, 0.0]]),
            }),
        ),
        (
            "devices.main",
            Object::Device(DeviceObj {
                board: "btt-manta-m8p-v2.0".into(),
                link_failed: Some("timeout".into()),
                drivers_unreleased: Some(true),
                image_id: Some("1a2b3c4d".into()),
                clock_ppm: Some(-12.5),
                clock_uncertainty_us: Some(3.5),
                clock_samples: Some(40),
                link: Some(link_counters()),
            }),
        ),
        (
            "steppers.stepper_x",
            Object::Stepper(StepperObj {
                device: Some("devices.main".into()),
                index: Some(0),
                driver: Some("tmc2209".into()),
                microsteps: Some(16),
                steps_per_mm: Some(80.0),
                direction: Some(-1),
                mscnt_step: Some(-16),
                interpolate: Some(true),
                chopper: Some("stealthchop".into()),
                run_current: Some(0.58),
                sense_ohm: Some(0.11),
                reference_epoch: Some(7),
                usteps: Some(12800),
                mm: Some(40.0),
                stage_segment_rate: Some(840.0),
                max_velocity: Some(16_000.0),
                max_accel: Some(240_000.0),
                stage_max_rate: Some(160_000.0),
            }),
        ),
        (
            "probes.eddy",
            Object::Probe(ProbeObj {
                kind: "eddy".into(),
                offset: Axes2 { x: 0.0, y: 25.0 },
                z_endstop: true,
                last: Some(ProbeLast {
                    x: 110.0,
                    y: 135.5,
                    z: -0.042,
                    spread: 0.003,
                    samples: 5,
                    method: "scan".into(),
                }),
            }),
        ),
        (
            "accelerometers.toolhead",
            Object::Accelerometer(AccelerometerObj {
                device: "devices.toolhead".into(),
                chip: "adxl345".into(),
                axes: vec!["x".into(), "y".into()],
            }),
        ),
        (
            "ext.tune",
            Object::Plugin(PluginObj {
                stages: vec![ext::StageState {
                    name: "lead".into(),
                    kind: "motor-offset".into(),
                    error: Some("lib/liblead.so: not found".into()),
                    motors: vec![ext::StageMotorState {
                        motor: "stepper-x".into(),
                        tag: "lead 0.001".into(),
                        uses_position: true,
                        muted: Some("home".into()),
                        controls: controls(),
                        held_back: Some(0.125),
                        violations: 1,
                        last_violation: Some("too large".into()),
                    }],
                    gone: vec![ext::StageGone {
                        motor: "stepper-y".into(),
                        by: ext::StageGoneBy::Client,
                    }],
                }],
                values: [("temp".to_string(), serde_json::json!(21.5))].into(),
            }),
        ),
        ("job", Object::Job(JobObj::from_status(Some(&job_status())))),
        (
            "last_job",
            Object::JobReport(JobReportObj {
                status: Some(job_status()),
                output: Some(vec!["done".into()]),
                heaters: Some(vec![heater_hold()]),
            }),
        ),
        (
            "files",
            Object::Files(FilesObj {
                dir: "/home/pi/gcode".into(),
                files: Some(vec![FileInfo {
                    name: "benchy.gcode".into(),
                    size: 300_000,
                }]),
            }),
        ),
        (
            "mesh",
            Object::Mesh(MeshObj {
                mesh: Some(mesh_state()),
                age_s: 0.25,
            }),
        ),
        (
            "calibration.eddy",
            Object::EddyCalibration(Box::new({
                let e = eddy_state();
                EddyCalibrationObj {
                    probe: Some(format!("probes.{}", e.name)),
                    problem: e.problem,
                    calibrated: e.calibrated,
                    uncalibrated: e.uncalibrated,
                    correction: e.correction,
                    tap: e.tap.clone(),
                    session: e.session,
                    last_reading: e.last_reading,
                    last_reading_t_s: e.last_reading_t_s,
                    sweep: e.sweep,
                    last_result: e.last_result,
                    closed: e.closed,
                }
            })),
        ),
        (
            "sim",
            Object::Sim(SimObj {
                toolhead: Some(Axes3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                }),
                can_bus_frames: Some(500),
            }),
        ),
    ]
}

/// The fixture's model: one object of every kind.
fn controls() -> std::collections::BTreeMap<String, f64> {
    [("gain".to_string(), 0.5)].into()
}

fn model() -> Model {
    Model {
        seq: 41,
        generation: 2,
        objects: kinds()
            .into_iter()
            .map(|(id, o)| (id.to_string(), o))
            .collect(),
    }
}

fn fixture() -> Value {
    let calls = [
        Call::StateGet,
        Call::Subscribe(TopicsParams {
            topics: TOPICS.to_vec(),
        }),
        Call::Unsubscribe(TopicsParams {
            topics: vec![Topic::Job],
        }),
        Call::FilesList,
        Call::GcodeRun(GcodeRunParams {
            line: "G28 X".into(),
        }),
        Call::MachineHome(HomeParams {
            axes: vec!["x".into(), "y".into()],
        }),
        Call::MachineEnable,
        Call::MachineDisable,
        Call::MachineRecover,
        Call::SessionReconnect,
        Call::JobStart(JobStartParams {
            file: "benchy.gcode".into(),
            run: Some("PA_TOWER START=0".into()),
        }),
        Call::JobPause,
        Call::JobResume,
        Call::JobCancel,
        Call::JobObjects,
        Call::JobExcludeObject(ExcludeObjectParams {
            name: "left_cube.stl_id_0_copy_0".into(),
            job: Some("i-1".into()),
        }),
        Call::Estop,
        Call::ConfigReload,
        Call::MachineAbort,
        Call::MachineSkipDwell,
        Call::QueueClear,
        Call::LogGet(LogGetParams {
            after: Some(2),
            limit: Some(50),
        }),
        Call::FilesDelete(FilesDeleteParams {
            name: "benchy.gcode".into(),
        }),
        Call::EddyStatus,
        Call::EddyStart,
        Call::EddyAccept(EddyAcceptParams {
            session: 4_503_599_627_370_495,
        }),
        Call::EddyAbort,
        Call::EddySensitivity,
        Call::EddySensitivityApply,
        Call::EddyOffsetApply,
        // Every field, for the shape: the daemon takes axes or a stepper.
        Call::MachineForceMove(ForceMoveParams {
            x: Some(-10.0),
            y: Some(5.0),
            z: Some(-0.05),
            speed: Some(2.5),
            stepper: Some("z1".into()),
            distance: Some(-0.5),
        }),
        Call::GcodeBatch(GcodeBatchParams {
            lines: vec!["G28".into(), "G1 X10 F6000".into(), "G1 X9999".into()],
            stats: true,
        }),
        Call::MachineEndstops,
        Call::MachineJog(JogParams {
            x: Some(10.0),
            y: Some(-10.0),
            z: Some(0.1),
            e: Some(5.0),
            speed: Some(20.0),
        }),
        Call::HeaterSetTarget(HeaterSetTargetParams {
            heater: "hotend".into(),
            target: 210.0,
        }),
        Call::HeaterOffAll,
        Call::FanSet(FanSetParams {
            fan: "part".into(),
            duty: 0.5,
        }),
        Call::HeaterCalibrate(HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 200.0,
            fan: Some("part".into()),
            // Not the default, so that the field is there (the daemon
            // refuses a fan with it).
            method: kiseki_api::HeaterCalibrateMethod::Pid,
        }),
        Call::HeaterLast,
        Call::HeaterApply(HeaterApplyParams {
            heater: "hotend".into(),
            gains: HeaterGains::Aggressive,
        }),
        Call::ProbeAt(ProbeAtParams {
            x: 100.0,
            y: 120.5,
            method: Some("tap".into()),
        }),
        Call::MeshGet,
        Call::MacrosList,
        Call::GcodeOffsetSet(GcodeOffsetParams {
            x: Some(0.1),
            y: Some(-0.2),
            z: Some(0.05),
        }),
        Call::GcodeOffsetAdjust(GcodeOffsetParams {
            x: Some(0.01),
            y: Some(0.02),
            z: Some(-0.01),
        }),
        Call::FactorsSet(FactorsParams {
            speed: Some(90.0),
            flow: Some(105.0),
        }),
        Call::ObjectsList,
        Call::ObjectsSchema(ObjectsSchemaParams {
            kinds: Some(vec![Kind::Heater, Kind::Toolhead]),
        }),
        Call::ObjectsGet(ObjectsGetParams {
            select: [
                ("heaters.bed".to_string(), Some(vec!["temp".to_string()])),
                ("toolhead".to_string(), None),
            ]
            .into(),
        }),
        Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select: [("*".to_string(), None)].into(),
            min_interval_s: Some(1.0),
        }),
        Call::ObjectsUnsubscribe,
        Call::ResonanceCheck(ResonanceParams {
            axis: "x".into(),
            accel: Some("toolhead".into()),
            f_min: Some(20.0),
            f_max: Some(70.0),
            max_accel: Some(4000.0),
            accel_per_hz: Some(150.0),
            glide_distance: Some(40.0),
            glide_accel: Some(400.0),
        }),
        Call::ResonanceMeasure(ResonanceParams {
            axis: "y".into(),
            accel: Some("toolhead".into()),
            f_min: Some(5.0),
            f_max: Some(130.0),
            max_accel: Some(6000.0),
            accel_per_hz: Some(150.0),
            glide_distance: Some(40.0),
            glide_accel: Some(400.0),
        }),
        Call::ResonanceLast,
        Call::ResonanceData(ResonanceDataParams {
            axis: "x".into(),
            from: 0,
            count: 4096,
        }),
        Call::ResonanceApply(ResonanceApplyParams {
            axis: "x".into(),
            shaper: Some("zv".into()),
        }),
        Call::AccelRecord(AccelRecordParams {
            accel: "toolhead".into(),
            rate: 1600,
            range: 16,
            seconds: 120.0,
        }),
        Call::AccelData(AccelDataParams {
            id: 1,
            part: "samples".into(),
            from: 0,
            count: 4096,
        }),
        Call::SessionOpen,
        // Every operation, so the shape check sees them all (the daemon
        // takes exactly one).
        Call::SessionCall(ext::SessionCallParams {
            session: 1,
            gcode: Some("G1 X10 F6000".into()),
            move_to: Some(ext::SessionMove {
                x: Some(10.5),
                y: Some(20.5),
                z: Some(0.25),
                e: Some(1.5),
                feed: 100.0,
            }),
            pa: Some(ext::SessionPa {
                advance: Some(0.045),
                smooth_time: Some(0.02),
            }),
            idle: Some(Ack {}),
            home: Some(HomeParams {
                axes: vec!["x".into()],
            }),
        }),
        Call::SessionClose(ext::SessionCloseParams { session: 1 }),
        Call::MotionPosition,
        Call::ExtRestart(ext::ExtRestartParams {
            plugin: "tune".into(),
        }),
        Call::DriverRegRead(driver::DriverRegReadParams {
            motor: "stepper-x".into(),
            reg: 0x6A,
        }),
        Call::DriverRegWrite(driver::DriverRegWriteParams {
            motor: "stepper-x".into(),
            reg: 0x69,
            value: 0x00F7_0000,
        }),
        Call::StageConfigure(ext::StageConfigureParams {
            stage: "lead".into(),
            motor: "stepper-x".into(),
            params_len: 16,
            controls: controls(),
            reference_epoch: Some(4_294_967_300),
            tag: "lead 0.001".into(),
        }),
        Call::StageClear(ext::StageClearParams {
            stage: "lead".into(),
            motor: "stepper-x".into(),
            plugin: Some("tune".into()),
        }),
        Call::StageSet(ext::StageSetParams {
            stage: "lead".into(),
            motor: Some("stepper-x".into()),
            controls: controls(),
        }),
        Call::MotionMoves(ext::MotionMovesParams { moves: vec![7] }),
        Call::MotionHistory(ext::MotionHistoryParams {
            times: vec![12.5, 900.5],
        }),
        Call::StreamOpen(ext::StreamOpenParams {
            source: "accelerometers.toolhead".into(),
            rate: Some(1600),
            range: Some(16),
            seconds: Some(30.5),
        }),
        Call::StreamClose(ext::StreamCloseParams { stream: 1 }),
        Call::ExtDataDir,
        Call::ExtStateSet(ext::ExtStateSetParams {
            values: [("temp".to_string(), serde_json::json!(21.5))].into(),
        }),
    ];
    let model = model();
    let output = OutputResult {
        output: vec!["X:1.000 Y:2.000 Z:3.000 E:0.000".into()],
        machine: "ready (motors enabled)".into(),
    };
    let topics = TopicsResult {
        topics: TOPICS.to_vec(),
    };
    let mut requests = serde_json::Map::new();
    let mut results = serde_json::Map::new();
    for (i, c) in calls.iter().enumerate() {
        let result = match c {
            Call::StateGet => serde_json::to_value(state()),
            Call::Subscribe(_) | Call::Unsubscribe(_) => serde_json::to_value(&topics),
            Call::FilesList => serde_json::to_value(FilesResult {
                dir: "/var/lib/kiseki/trident/gcode".into(),
                files: vec![FileInfo {
                    name: "benchy.gcode".into(),
                    size: 300_000,
                }],
            }),
            Call::GcodeRun(_)
            | Call::MachineHome(_)
            | Call::MachineForceMove(_)
            | Call::MachineJog(_)
            | Call::HeaterSetTarget(_)
            | Call::HeaterOffAll
            | Call::FanSet(_)
            | Call::MachineEnable
            | Call::MachineDisable
            | Call::MachineRecover
            | Call::SessionReconnect => serde_json::to_value(&output),
            Call::JobStart(_) => serde_json::to_value(JobStartResult {
                file: "benchy.gcode".into(),
                total_bytes: Some(300_000),
                total_lines: Some(9000),
            }),
            Call::JobPause | Call::JobResume | Call::JobCancel | Call::JobExcludeObject(_) => {
                serde_json::to_value(Ack {})
            }
            Call::JobObjects => serde_json::to_value(JobObjectsResult {
                job: Some("i-1".into()),
                objects: vec![
                    ObjectState {
                        name: "left_cube.stl_id_0_copy_0".into(),
                        center: Some([116.0, 116.0]),
                        polygon: vec![
                            [111.0, 111.0],
                            [121.0, 111.0],
                            [121.0, 121.0],
                            [111.0, 111.0],
                        ],
                        excluded: true,
                        current: false,
                    },
                    ObjectState {
                        name: "right.stl_id_2_copy_0".into(),
                        center: Some([104.0, 110.0]),
                        polygon: vec![[99.0, 105.0], [109.0, 105.0], [109.0, 115.0]],
                        excluded: false,
                        current: true,
                    },
                ],
                bed: BedRange {
                    x: [0.0, 235.0],
                    y: [0.0, 235.0],
                },
            }),
            Call::Estop => serde_json::to_value(EstopResult {
                halted: true,
                pending: false,
                dropped: 2,
            }),
            Call::ConfigReload => serde_json::to_value(ReloadResult {
                outcome: ReloadOutcome::Reloaded,
                errors: vec!["printers/trident.kdl:3:1: warning: example".into()],
                output: vec![
                    "session ended: every device halted, heaters off, motors released".into(),
                ],
                machine: Some("configured (motors released)".into()),
                diagnostics: vec![diagnostic()],
            }),
            Call::MachineAbort => serde_json::to_value(AbortResult {
                running: Some("gcode.run".into()),
                effect: AbortEffect::Signalled,
            }),
            Call::MachineSkipDwell => serde_json::to_value(SkipDwellResult { skipped: true }),
            Call::QueueClear => serde_json::to_value(QueueClearResult { dropped: 3 }),
            Call::LogGet(_) => serde_json::to_value(LogResult {
                events: vec![Event {
                    seq: 3,
                    t_s: 12.5,
                    level: Level::Info,
                    message: "state: connecting -> idle".into(),
                    progress: Some("z-tilt".into()),
                    motors: Some(motors()),
                    nozzle_on_bed: true,
                }],
                more: true,
                first_seq: 1,
            }),
            Call::FilesDelete(_) => serde_json::to_value(FilesDeleteResult {
                name: "benchy.gcode".into(),
            }),
            Call::EddyStatus => serde_json::to_value(EddyStatusResult {
                eddy: eddy_state(),
                reading_error: Some("no eddy probe sample in 100 ms".into()),
                output: vec!["eddy-probe eddy: chip ids 0x5449 0x3055".into()],
                polls: Some(EddyPolls {
                    polls: 412,
                    poll_min_us: 1890,
                    poll_typical_us: 1905,
                    poll_max_us: 2210,
                    interval_max_us: 4400,
                }),
                // Both filled so the web type check sees every field.
                polls_error: Some("timeout".into()),
            }),
            Call::EddyStart => serde_json::to_value(EddyStartResult {
                session: 4_503_599_627_370_495,
                reading: eddy_reading(),
                output: vec!["at the calibration X/Y; Z is not homed now".into()],
            }),
            Call::EddyAccept(_) => serde_json::to_value(EddyAcceptResult {
                calibration: eddy_calibration(),
                warnings: vec!["few points".into()],
                file: "/home/user/printer.eddy-probe.kdl".into(),
                output: vec!["Z is not homed: home it with the eddy probe now".into()],
            }),
            Call::EddyAbort => serde_json::to_value(EddyAbortResult { was_open: true }),
            Call::EddySensitivity => serde_json::to_value(EddySensitivityResult {
                measured: eddy_state().tap.and_then(|t| t.measured).unwrap(),
                output: vec!["recommended: 620 Hz".into()],
            }),
            Call::EddySensitivityApply | Call::EddyOffsetApply => {
                serde_json::to_value(EddySavedResult {
                    value: 0.0625,
                    file: "printer.saved-data.kdl".into(),
                    output: vec!["tap: adjust 0.0625 mm in force now".into()],
                })
            }
            Call::MachineEndstops => serde_json::to_value(EndstopsResult {
                endstops: vec![EndstopState {
                    axis: "x".into(),
                    device: "main".into(),
                    input: "X-STOP".into(),
                    pull: "up".into(),
                    pull_from_config: true,
                    external_pull: "none".into(),
                    floating: false,
                    level_high: true,
                    triggered: false,
                }],
                output: vec![
                    "endstop X (main:X-STOP, MCU pull up, board pull none): high -> open".into(),
                ],
            }),
            Call::HeaterCalibrate(_) => serde_json::to_value(heater_result()),
            Call::HeaterLast => serde_json::to_value(HeaterLastResult {
                heaters: vec![HeaterLast {
                    heater: "hotend".into(),
                    result: Some(heater_result()),
                    error: Some("heater calibration aborted; the heater is off".into()),
                    gains: Some(HeaterGains::Standard),
                    cleared: false,
                }],
            }),
            Call::HeaterApply(_) => serde_json::to_value(HeaterApplyResult {
                heater: "hotend".into(),
                gains: HeaterGains::Aggressive,
                pid: HeaterPidGains {
                    kp: 0.22,
                    ki: 0.04,
                    kd: 0.31,
                },
                config_text: "control \"pid\" { kp 0.2200; ki 0.040000; kd 0.310; }".into(),
                saved: "/etc/kiseki/ender3.saved-data.kdl".into(),
                output: vec!["hotend: the aggressive gains are in force".into()],
            }),
            Call::AccelRecord(_) => {
                let fit = AccelFitInfo {
                    period_ticks: 99_302.5,
                    rate_hz: 1611.2,
                    reads: 1000,
                    late: 2,
                    spread_ticks: 30_000.0,
                    error_ticks: 129_302.5,
                    error_ms: 0.808,
                };
                serde_json::to_value(AccelRecordResult {
                    id: 1,
                    accel: "toolhead".into(),
                    device: "tool".into(),
                    chip: "ADXL345".into(),
                    chip_id: 0xe5,
                    rate_hz: 1600,
                    range_g: 16,
                    seconds_asked: 5.0,
                    seconds: 5.0,
                    tick_rate_hz: 160e6,
                    end: "stopped after the 5 s asked".into(),
                    samples: 8056,
                    reads: 1002,
                    batches: 1007,
                    statuses: vec![AccelStatusCount {
                        status: "ok".into(),
                        batches: 1007,
                    }],
                    refused: 0,
                    gaps: 1,
                    lost: 8,
                    device_dropped: 8,
                    overflows: 0,
                    mean_g: [0.001, -0.002, 1.0],
                    rms_g: [0.004, 0.004, 0.0041],
                    low_zero_bits: [0, 0, 0],
                    raw_min: [-5, -6, 250],
                    raw_max: [5, 6, 262],
                    fit: Some(fit.clone()),
                    stretches: vec![AccelStretchInfo {
                        from: 0,
                        to: Some(8064),
                        samples: 8056,
                        fit: Some(fit),
                    }],
                    clocks: vec![AccelClockInfo {
                        device: "tool".into(),
                        accel: true,
                        start_us: 20.0,
                        end_us: 25.0,
                        max_us: 30.0,
                        max_at_s: Some(12.5),
                    }],
                    align: Some(AccelAlignInfo {
                        bound_ms: 0.9,
                        fit_ms: 0.8,
                        clock_ms: 0.05,
                        motion_ms: 0.05,
                        motion_device: Some("main".into()),
                        stretch_from: Some(0),
                        limit_ms: 3.0,
                    }),
                })
            }
            Call::AccelData(_) => serde_json::to_value(AccelDataResult {
                id: 1,
                part: "samples".into(),
                total: 8056,
                from: 0,
                samples: vec![AccelSampleRow {
                    i: 0,
                    t: Some(1234.5),
                    x: -4,
                    y: 3,
                    z: 256,
                }],
                reads: vec![AccelReadRow {
                    i: 7,
                    t: 2_000_000,
                    r: Some(150.0),
                    late: false,
                }],
            }),
            Call::SessionOpen => serde_json::to_value(ext::SessionOpenResult { session: 1 }),
            Call::SessionCall(_) => serde_json::to_value(ext::SessionCallResult {
                output: output.output.clone(),
                machine: output.machine.clone(),
                moves: Some(7),
            }),
            Call::SessionClose(_) => serde_json::to_value(&output),
            Call::ExtRestart(_)
            | Call::StageConfigure(_)
            | Call::StageClear(_)
            | Call::StageSet(_)
            | Call::ExtStateSet(_) => serde_json::to_value(Ack {}),
            Call::MotionMoves(_) => serde_json::to_value(ext::MotionMovesResult {
                moves: vec![Some(ext::MoveTimes {
                    start: Some(12.5),
                    end: Some(14.5),
                    cruise: Some(ext::CruiseTimes {
                        start: 12.75,
                        end: 14.25,
                        speed: 60.5,
                        position: [100.5, 80.25, 0.5, 12.5],
                        motors: [(
                            "stepper_x".to_string(),
                            ext::CruiseMotor {
                                usteps: 8040.5,
                                speed: -4840.25,
                                reference_epoch: 3,
                            },
                        )]
                        .into(),
                    }),
                    cut_short: false,
                })],
            }),
            Call::MotionHistory(_) => serde_json::to_value(ext::MotionHistoryResult {
                steppers: vec!["stepper_x".into()],
                positions: vec![
                    ext::Past::At(ext::PastPosition {
                        position: [Some(100.5), Some(80.25), None],
                        usteps: vec![8040.5],
                        reference_epochs: vec![3],
                    }),
                    ext::Past::Missing {
                        missing: ext::Missing::Pending,
                    },
                ],
            }),
            Call::StreamOpen(_) => serde_json::to_value(ext::StreamOpenResult {
                stream: 1,
                columns: ["time", "x", "y", "z"].map(String::from).to_vec(),
                units: ["s", "g", "g", "g"].map(String::from).to_vec(),
                rate: 1600,
                range: 16,
                seconds: 30.5,
                align_ms: 0.75,
            }),
            Call::StreamClose(_) => serde_json::to_value(ext::StreamCloseResult {
                ended: Some("the device ended the stream at its time limit".into()),
                samples: 1600,
                batches: 20,
                dropped_batches: 1,
                dropped_samples: 80,
                gaps: 1,
                lost: 16,
                overflows: 1,
                align_ms: 1.25,
            }),
            Call::ExtDataDir => serde_json::to_value(ext::ExtDataDirResult {
                dir: "/var/lib/kiseki/ender/plugins/tune".into(),
            }),
            Call::MotionPosition => serde_json::to_value(ext::MotionPositionResult {
                queued: ext::QueuedPosition {
                    x: Some(10.5),
                    y: Some(20.5),
                    z: Some(0.25),
                    e: 1.5,
                },
                live: some3(1.5),
            }),
            Call::DriverRegRead(_) | Call::DriverRegWrite(_) => {
                serde_json::to_value(driver::DriverRegResult {
                    value: 80,
                    usteps: -1205,
                    reference_epoch: 7,
                })
            }
            // The `setup.*` methods are not in `METHODS` (nor in `calls`).
            Call::Setup(_) => unreachable!("not in the fixture"),
            Call::ResonanceCheck(_) => serde_json::to_value(res_check()),
            Call::ResonanceMeasure(_) => serde_json::to_value(res_result()),
            Call::ResonanceLast => serde_json::to_value(ResonanceLastResult {
                x: ResonanceAxisLast {
                    result: Some(res_result()),
                    error: Some("resonance measurement: aborted".into()),
                    response: Some(ResonanceResponse {
                        band: [5.0, 130.0],
                        plot: res_result().plot,
                        output: vec!["measured gain, highest per 10 Hz: 1.41 at 89 Hz".into()],
                    }),
                    samples: 100_000,
                    cleared: false,
                },
                y: ResonanceAxisLast {
                    result: Some(res_result()),
                    error: Some("resonance measurement: aborted".into()),
                    response: Some(ResonanceResponse {
                        band: [5.0, 130.0],
                        plot: res_result().plot,
                        output: vec!["measured gain, highest per 10 Hz: 1.41 at 89 Hz".into()],
                    }),
                    samples: 100_000,
                    cleared: false,
                },
            }),
            Call::ResonanceData(_) => serde_json::to_value(ResonanceDataResult {
                axis: "x".into(),
                t_s: 812.5,
                notes: vec!["resonance sweep of X: 5 to 130 Hz".into()],
                columns: vec!["time_s".into(), "commanded_mm_s2".into()],
                total: 100_000,
                from: 0,
                rows: vec![vec![0.0, 12.5]],
            }),
            Call::ResonanceApply(_) => serde_json::to_value(ResonanceApplyResult {
                axis: "x".into(),
                shaper: res_candidate(),
                saved: Some("/etc/kiseki/ender3.saved-data.kdl".into()),
                output: vec!["X: zv 47.9 Hz damping 0.08 in force and saved".into()],
            }),
            Call::ProbeAt(_) => serde_json::to_value(ProbeAtResult {
                nozzle: [100.0, 120.5],
                probe: [75.0, 102.5],
                z: 0.012,
                samples: vec![0.011, 0.013],
                spread: 0.002,
                kind: "switch".into(),
                output: vec!["probe at X75.000 Y102.500".into()],
                machine: "ready (motors enabled)".into(),
            }),
            Call::GcodeOffsetSet(_) | Call::GcodeOffsetAdjust(_) => {
                serde_json::to_value(GcodeOffsetState {
                    x: 0.1,
                    y: -0.2,
                    z: 0.04,
                })
            }
            Call::FactorsSet(_) => serde_json::to_value(FactorsState {
                speed: 90.0,
                flow: 105.0,
            }),
            Call::MacrosList => serde_json::to_value(MacrosResult {
                macros: vec![MacroInfo {
                    name: "PA_TOWER".into(),
                    description: "Pressure-advance tower".into(),
                    visible: true,
                    group: Some("calibration".into()),
                    params: vec![MacroParamInfo {
                        name: "START".into(),
                        ty: "number".into(),
                        default: Some("0".into()),
                        min: Some("0".into()),
                        max: Some("2".into()),
                        required: false,
                        description: Some("First pressure advance".into()),
                    }],
                    // One entry for the web's shape check: a plugin's command (the
                    // key is absent for a macro, which the web's shape check cannot
                    // express with both in one list).
                    plugin: Some("calibration_kit".into()),
                    during_job: true,
                }],
            }),
            Call::MeshGet => serde_json::to_value(MeshGetResult {
                mesh: Some(mesh_state()),
                age_s: 0.25,
            }),
            Call::ObjectsList => serde_json::to_value(ObjectsListResult {
                generation: model.generation,
                objects: model.list(),
            }),
            Call::ObjectsSchema(_) => serde_json::to_value(ObjectsSchemaResult {
                kinds: KINDS
                    .iter()
                    .map(|k| (k.name().to_string(), schema(*k)))
                    .collect(),
            }),
            Call::ObjectsGet(_) | Call::ObjectsSubscribe(_) => {
                serde_json::to_value(ObjectsGetResult {
                    seq: model.seq,
                    generation: model.generation,
                    objects: model.values().into_iter().collect(),
                })
            }
            Call::ObjectsUnsubscribe => serde_json::to_value(Ack {}),
            Call::GcodeBatch(_) => serde_json::to_value(BatchResult {
                lines: 2,
                output: vec![BatchOutput {
                    line: 1,
                    text: "homed x y z".into(),
                }],
                failed: Some(BatchFailure {
                    line: 3,
                    text: "G28 Z".into(),
                    error: error(),
                }),
                stats: Some(BatchStats {
                    machine_s: 12.5,
                    moves: 1,
                    queued_moves: 1,
                    dwells: 0,
                    runs: 1,
                    stops: 0,
                    distance_mm: 10.0,
                    planned_s: 0.25,
                    junction_mean: 0.0,
                    junction_max: 0.0,
                    unknown_skipped: 0,
                    min_queue_time_s: 0.1,
                    devices: vec![BatchDeviceStats {
                        name: "main".into(),
                        segments: 9,
                        bytes: 127,
                        can_frames: 25,
                        least_queued_s: 0.0,
                        below_guarantee_s: 0.0,
                    }],
                    heaters: vec![heater_hold()],
                    links: vec![BatchLinkStats {
                        name: "main".into(),
                        link: link_counters(),
                    }],
                    can_bus: Some(BatchCanBus {
                        frames: 500,
                        bit_rate: 1_000_000,
                        load: Some(0.25),
                    }),
                }),
                machine: "ready (motors enabled)".into(),
            }),
        }
        .unwrap();
        requests.insert(
            c.method().into(),
            serde_json::to_value(c.request(i as u64 + 1)).unwrap(),
        );
        results.insert(c.method().into(), result);
    }
    assert_eq!(requests.len(), METHODS.len(), "a method is missing here");
    let note = |n: Notification| serde_json::to_value(ServerMessage::Notification(n)).unwrap();
    json!({
        "enums": enums(),
        "hello": ServerMessage::Hello(Hello {
            kind: "hello".into(),
            api: API_VERSION,
            daemon: "0.1.0".into(),
            printer: "trident".into(),
            instance: "5f1c0a9e3b7d2468".into(),
            methods: METHODS.iter().map(|(n, _)| (*n).to_string()).collect(),
        }),
        "requests": requests,
        "upload": UploadResult {
            name: "benchy.gcode".into(),
            size: 300_000,
            replaced: true,
        },
        "auth": AuthStatus {
            required: true,
            ok: true,
            name: Some("phone".into()),
        },
        "login": LoginRequest {
            token: "0123456789abcdef".into(),
        },
        "results": results,
        "response": ServerMessage::Response(Response {
            id: Some(7),
            result: Some(serde_json::to_value(&output).unwrap()),
            error: Some(error()),
            seq: Some(41),
        }),
        // One instance of every kind, by kind name (the TypeScript per-kind
        // types are checked against these).
        "kinds": kinds()
            .into_iter()
            .map(|(_, o)| (o.kind().name().to_string(), o.to_value()))
            .collect::<serde_json::Map<String, Value>>(),
        "notifications": {
            "event": note(Notification::Event(Event {
                seq: 3,
                t_s: 12.5,
                level: Level::Error,
                message: "machine faulted: emergency stop (api)".into(),
                progress: Some("bed-mesh".into()),
                motors: Some(motors()),
                nozzle_on_bed: true,
            })),
            "console": note(Notification::Console(ConsoleEntry {
                seq: 4,
                t_s: 13.5,
                client: 2,
                line: "M114".into(),
                output: vec!["X:1.000 Y:2.000 Z:3.000 E:0.000".into()],
                error: Some(error()),
                truncated: false,
            })),
            "job": note(Notification::Job(job_status())),
            "objects": note(Notification::Objects(ObjectsDelta {
                seq: 42,
                generation: 2,
                changed: json!({
                    "heaters.bed": {"temp": 59.8, "duty": 0.41},
                    "toolhead": {"live_position": {"x": 120.0}},
                    "daemon": {"summary": "printing"},
                })
                .as_object()
                .cloned()
                .unwrap(),
                added: vec!["fans.part".into()],
                removed: vec!["fans.fan0".into()],
            })),
        },
    })
}

#[test]
fn web_fixture_matches_the_rust_types() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/lib/api/fixture.json");
    let want = serde_json::to_string_pretty(&fixture()).unwrap() + "\n";
    if std::env::var_os("KISEKI_UPDATE_FIXTURE").is_some() {
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        have == want,
        "{} is out of date with kiseki-api: rerun with KISEKI_UPDATE_FIXTURE=1, then update web/src/lib/api/types.ts until `npm run check` passes",
        path.display()
    );
}

/// Every fixture message parses back as what it is.
#[test]
fn fixture_messages_parse() {
    let f = fixture();
    for (_, r) in f["requests"].as_object().unwrap() {
        parse_request(&r.to_string()).unwrap();
    }
    assert!(matches!(
        serde_json::from_value::<ServerMessage>(f["hello"].clone()).unwrap(),
        ServerMessage::Hello(_)
    ));
    for (_, n) in f["notifications"].as_object().unwrap() {
        assert!(matches!(
            serde_json::from_value::<ServerMessage>(n.clone()).unwrap(),
            ServerMessage::Notification(_)
        ));
    }
    serde_json::from_value::<StateDoc>(f["results"]["state.get"].clone()).unwrap();
}

/// `state.get` in the fixture is exactly the document view of the
/// fixture's model (the daemon builds it with `Model::state_doc`). The
/// `state.get` oracle was removed, so this test plus the committed
/// fixture.json now pin the model-to-document mapping.
#[test]
fn state_get_is_the_model_document() {
    assert_eq!(
        fixture()["results"]["state.get"],
        serde_json::to_value(model().state_doc(STATE_T)).unwrap()
    );
}

/// `ks status` renders the sensors and LEDs of the state
/// document (`kiseki_api::text`).
#[test]
fn status_text_has_sensors_and_leds() {
    let s = text::status_text("p", &state());
    assert!(
        s.contains("\nsensor chamber: fault (open circuit)\n"),
        "{s}"
    );
    assert!(s.contains("\nled status: 50 %\n"), "{s}");
    assert!(text::temps_text(&state()).contains("sensor chamber"), "{s}");
    let e = Event {
        seq: 3,
        t_s: 1.0,
        level: Level::Warn,
        message: "m".into(),
        progress: None,
        motors: None,
        nozzle_on_bed: true,
    };
    assert_eq!(text::event_line(&e), "[warn] m");
    let e = Event {
        progress: Some("bed-mesh".into()),
        motors: None,
        nozzle_on_bed: true,
        ..e
    };
    assert_eq!(text::event_line(&e), "[bed-mesh] m");
    assert_eq!(text::log_line(&e), "    3      1.000 warn  m");
}

/// The schema of every kind lists exactly the fields and members of its
/// struct (from the full instance): nothing written twice by hand can
/// drift. Arrays are leaves (replaced whole).
#[test]
fn every_kind_schema_matches_its_struct() {
    fn paths(v: &Value, prefix: &str, out: &mut Vec<String>) {
        if let Value::Object(m) = v {
            for (k, x) in m {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                out.push(p.clone());
                paths(x, &p, out);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for (id, o) in kinds() {
        seen.insert(o.kind());
        let mut have = Vec::new();
        paths(&o.to_value(), "", &mut have);
        have.sort();
        let mut want: Vec<String> = schema(o.kind())
            .fields
            .into_iter()
            .map(|f| f.path)
            .collect();
        want.extend(o.own_values().into_iter().flatten().map(|v| v.0.clone()));
        want.sort();
        assert_eq!(have, want, "{id}");
        for f in schema(o.kind()).fields {
            assert!(f.unit != "?" && !f.unit.is_empty(), "{id}.{}: unit", f.path);
        }
    }
    assert_eq!(seen.len(), KINDS.len(), "a kind has no instance");
}

/// The field-count bound of `resolve` cannot refuse a legitimate
/// selection: every path of a kind's schema at once (every field and every
/// member, the longest list without repeats) is accepted for every object
/// of every kind, and normalised to the top-level fields, which cover
/// their members (OM1 delta review, finding 2).
#[test]
fn selecting_every_path_of_every_kind_is_accepted() {
    let m = model();
    let mut kinds = std::collections::BTreeSet::new();
    for (id, o) in &m.objects {
        kinds.insert(o.kind());
        let s = kind_schema(o.kind());
        let all: Vec<String> = s.fields.iter().map(|f| f.path.clone()).collect();
        let select: Selection = [(id.clone(), Some(all.clone()))].into();
        let r = resolve(&m, &select).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let kept = r[id].clone().unwrap();
        let top: Vec<String> = all.iter().filter(|p| !p.contains('.')).cloned().collect();
        assert_eq!(kept, top, "{id}");
        // Members before their parents normalise the same way.
        let mut rev = all.clone();
        rev.reverse();
        let r = resolve(&m, &[(id.clone(), Some(rev))].into()).unwrap();
        let mut kept = r[id].clone().unwrap();
        kept.sort();
        let mut top = top.clone();
        top.sort();
        assert_eq!(kept, top, "{id}");
        // One more than the schema has is refused.
        let mut over = all.clone();
        let own = o.own_values().map_or(0, |v| v.len());
        over.extend(vec![all[0].clone(); own + 1]);
        let e = resolve(&m, &[(id.clone(), Some(over))].into()).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest, "{id}");
    }
    assert_eq!(kinds.len(), KINDS.len());
}

fn res_check() -> ResonanceCheckResult {
    ResonanceCheckResult {
        axis: "x".into(),
        accel: "toolhead".into(),
        device: "tool".into(),
        sample_rate: 1600,
        band: [5.0, 130.0],
        max_accel: 6000.0,
        accel_per_hz: Some(150.0),
        glide_distance: Some(40.0),
        glide_accel: Some(400.0),
        peak_velocity: 25.0,
        travel: [-0.9, 1.6],
        start: 150.0,
        duration_s: 62.5,
        segment_rate: 260.0,
        segment_capacity: 384.0,
        min_lobe_usteps: 1.18,
        stream_s: 69,
        chip_id: Some(0xe5),
    }
}

fn res_candidate() -> ResonanceCandidate {
    ResonanceCandidate {
        shaper: "zv".into(),
        frequency: 47.9,
        damping: 0.08,
        remaining: 0.002,
        worst: 0.07,
        passes: true,
        length_ms: 10.5,
        corner_cut_mm: 0.05,
        config_line: "input-shaper \"zv\" frequency=47.9 damping=0.08".into(),
    }
}

fn res_result() -> ResonanceResult {
    ResonanceResult {
        axis: "x".into(),
        t_s: 812.5,
        check: res_check(),
        modes: vec![ResonanceMode {
            frequency: 47.96,
            damping: 0.081,
            peak_gain: 6.35,
            damping_unresolved: false,
            poorly_resolved: false,
        }],
        candidates: vec![res_candidate()],
        suggested: 0,
        flagged: true,
        unresolved: true,
        warning: Some("shape is not ideal".into()),
        tolerance: 0.05,
        config_text: "axis \"x\" { input-shaper \"zv\" frequency=47.9 damping=0.08 }".into(),
        direction: [0.87, -0.5, 0.0],
        gain: 1.02,
        scale: 1.0,
        samples: 100_000,
        lost: 0,
        overflows: 0,
        alignment_ms: 1.45,
        by_magnitude: true,
        advice: Some("the glide was too slow for this shaking".into()),
        plot: ResonancePlot {
            frequency: vec![47.0, 47.8],
            gain: vec![6.0, 6.3],
            coherence: vec![0.99, 0.99],
            used: vec![true, true],
            shaped: vec![vec![0.1, 0.05]],
        },
        output: vec!["X: 47.96 Hz damping 0.081".into()],
    }
}

/// A client's [`Mirror`]: the subscribe answer plus every delta gives the
/// daemon's model back, in the daemon's order (the wire's maps are sorted
/// by id), and the state document built from it is the daemon's.
#[test]
fn a_mirror_rebuilds_the_model_from_snapshot_and_deltas() {
    let m = model();
    let list = ObjectsListResult {
        generation: m.generation,
        objects: m.list(),
    };
    let snap = |m: &Model| ObjectsGetResult {
        seq: m.seq,
        generation: m.generation,
        objects: m.values().into_iter().collect(),
    };
    let mut c = Mirror::new(&list);
    c.snapshot(snap(&m));
    assert_eq!(c.model().unwrap(), m);
    assert_eq!(c.model().unwrap().state_doc(5.0), m.state_doc(5.0));
    let order: Vec<&str> = c.ids().map(|(id, _)| id).collect();
    let want: Vec<String> = m.objects.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(order, want);

    // A change: a heater's temperature and target, the toolhead's X; and
    // a reload that drops the sensor and adds a fan (a new generation).
    let mut n = m.clone();
    n.seq += 3;
    n.generation += 1;
    for (_, o) in &mut n.objects {
        match o {
            Object::Heater(h) => {
                h.temp = Some(61.5);
                h.target = None;
            }
            Object::Toolhead(t) => t.live_position.x = None,
            _ => {}
        }
    }
    let sensor = n
        .objects
        .iter()
        .position(|(id, _)| id.starts_with("sensors."))
        .unwrap();
    let (old_id, _) = n.objects.remove(sensor);
    let fan = n
        .objects
        .iter()
        .rposition(|(id, _)| id.starts_with("fans."))
        .unwrap();
    let fan_obj = n.objects[fan].1.clone();
    n.objects.insert(fan + 1, ("fans.new".to_string(), fan_obj));
    let (changed, added, removed) = compute_delta(&m.values(), &n.values()).unwrap();
    assert_eq!(added, ["fans.new"]);
    assert_eq!(removed, [old_id]);
    let d = ObjectsDelta {
        seq: n.seq,
        generation: n.generation,
        changed,
        added,
        removed,
    };
    assert!(c.apply(&d));
    assert_eq!(
        c.model().unwrap(),
        n,
        "the new fan comes after the other fans"
    );
    // The same delta again (or an older one) is ignored.
    assert!(!c.apply(&d));
    assert_eq!(c.model().unwrap(), n);

    // A new snapshot replaces every value; an id the last list did not
    // have goes after its collection (or at the end), so a client lists
    // again on a new generation for the daemon's order.
    c.snapshot(snap(&m));
    assert_eq!(c.values(), &m.values());
    let mut c = Mirror::new(&list);
    c.snapshot(snap(&m));
    assert_eq!(c.model().unwrap(), m);
}

/// Every id the model has names its kind.
#[test]
fn every_id_names_its_kind() {
    for (id, o) in &model().objects {
        assert_eq!(Kind::of_id(id), Some(o.kind()), "{id}");
    }
    assert_eq!(Kind::of_id("heaters."), None);
    assert_eq!(Kind::of_id("nothing"), None);
    assert_eq!(Kind::of_id("toolheads.t1"), Some(Kind::Toolhead));
}
