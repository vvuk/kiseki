// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The simulator's driver table (`kiseki_sim::SimResources::from_device`)
//! is the firmware's (`kiseki_fw_support::tables::driver_table`, run as the
//! build script runs it): for every buildable device of the repo's
//! printer, machine and simulator configs, and for an Octopus with a mix
//! of socket modules, both give each motor the same chip, address and
//! route from the same derived build options (driver table slice 3: the
//! simulator refuses what the firmware refuses).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_board::build_options::{OptionKey, parse_socket_modules};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_fwbuild::printer::{derive, resolve_stm32};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

type Entry = (kiseki_sim::DriverKind, u8, kiseki_sim::Route);

/// Compare both tables of every buildable device of `file`; returns how
/// many devices were compared.
fn compare(file: &Path) -> usize {
    let o = LoadOptions {
        board_dirs: vec![repo().join("configs/sim"), repo().join("configs/boards")],
        include_dirs: Vec::new(),
        ..Default::default()
    };
    let view = PrinterConfig::load_firmware(file, &o).unwrap();
    let mut n = 0;
    for (i, d) in view.devices.iter().enumerate() {
        let Ok(derived) = derive(&view, i) else {
            continue;
        };
        let Ok(Some(res)) = resolve_stm32(d, &derived) else {
            continue;
        };
        let get = |k: OptionKey| {
            derived
                .options
                .iter()
                .find(|(o, _, _)| *o == k)
                .map(|(_, v, _)| v.clone())
        };
        let modules =
            parse_socket_modules(&get(OptionKey::SocketModules).unwrap_or_default()).unwrap();
        let unused = get(OptionKey::UnusedMotors).unwrap_or_default();
        let unused: Vec<&str> = unused.split(',').filter(|s| !s.is_empty()).collect();
        let resolved = d.board.resolve(&d.choices).unwrap();
        let sim = kiseki_sim::SimResources::from_device(&resolved, &modules, &unused).unwrap();
        let fw: Vec<Option<Entry>> = res
            .motors
            .iter()
            .map(|m| m.driver.map(|e| (e.kind, e.address, e.route)))
            .collect();
        let got: Vec<Option<Entry>> = sim
            .motors
            .iter()
            .map(|m| m.map(|e| (e.kind, e.address, e.route)))
            .collect();
        assert_eq!(got, fw, "{} device `{}`", file.display(), d.name);
        let mask = res
            .motors
            .iter()
            .enumerate()
            .filter(|(i, m)| *i < 8 && m.unused)
            .fold(0u8, |a, (i, _)| a | (1 << i));
        assert_eq!(
            sim.unavailable_motors,
            mask,
            "{} device `{}`",
            file.display(),
            d.name
        );
        n += 1;
    }
    n
}

#[test]
fn the_simulator_builds_the_firmware_driver_table() {
    let mut n = 0;
    for dir in ["configs/printers", "configs/machines", "configs/sim"] {
        for e in std::fs::read_dir(repo().join(dir)).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".kdl")
                && !name.ends_with(".board.kdl")
                && !name.ends_with(".saved-data.kdl")
            {
                n += compare(&p);
            }
        }
    }
    // An Octopus with a TMC5160 module, a TMC2209 at address 1, a `plain`
    // module and sockets no stepper uses.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-sim-table");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("octopus.kdl");
    std::fs::write(&f, OCTOPUS).unwrap();
    assert_eq!(compare(&f), 1);
    n += 1;
    // The SKR (UART), the Trident's Manta (lines) and EBB36, at least.
    println!("{n} devices compared");
    assert!(n >= 6, "{n} devices compared");
}

const OCTOPUS: &str = r#"
format-version 1
device "main" board="btt-octopus-v1.1-h723" {
    link "usb" id="sim-table"
}
spi-bus "drivers" from="main:SPI1-BUS"
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "belt-a"
    b "belt-b"
    z "z0"
}
stepper "belt-a" motor="main:MOTOR0" {
    rotation-distance 40
    microsteps 16
    driver "tmc5160" sense-ohm=0.075 bus="drivers"
    run-current 1.5
}
stepper "belt-b" motor="main:MOTOR1" {
    rotation-distance 40
    microsteps 16
    driver "tmc2209" sense-ohm=0.11 address=1
    run-current 0.8
}
stepper "z0" motor="main:MOTOR2" {
    rotation-distance 8
    microsteps 16
    driver "plain"
}
stepper "extruder" motor="main:MOTOR4" {
    rotation-distance 5.7
    microsteps 16
    driver "tmc2209" sense-ohm=0.11
    run-current 0.5
}
heater "hotend" output="main:HE0" sensor="main:T0" {
    sensor-type "ntc-100k-3950"
    max-temp 280
    max-target 270
}
toolhead "t0" {
    heater "hotend"
    extruder {
        stepper "extruder"
        max-velocity 30
        max-accel 5000
        max-extrude-only-velocity 60
        max-extrude-only-accel 5000
        filament-diameter 1.75
        nozzle-diameter 0.4
    }
}
axis "x" {
    position-min 0
    position-max 300
    endstop "main:DIAG4" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "y" {
    position-min 0
    position-max 300
    endstop "main:DIAG5" trigger="low"
    homing { direction "max"; speed 60; second-speed 10; retract 5; }
}
axis "z" {
    position-min 0
    position-max 250
    endstop "main:DIAG6" trigger="low"
    homing { direction "min"; position 0; speed 8; second-speed 2; retract 3; }
}
"#;
