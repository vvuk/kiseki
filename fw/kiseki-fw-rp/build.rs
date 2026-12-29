// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads the board definition file and generates `memory.x` and `board.rs`
//! for an RP-series board (RP2040).
//!
//! Every option comes from the options file `cargo fw` writes
//! (`KISEKI_FW_BUILD_OPTIONS`); without one the build fails at once. The board
//! is its `board`: a board id (`btt-eddy-usb`, the file
//! `configs/boards/<id>.board.kdl`) or a path (relative paths are taken
//! from the repository root). There is no default board. A board file that
//! still holds placeholders (`board { placeholder "..." }`) is refused
//! unless `--set allow-placeholder=1` (a test build that is never to be
//! flashed: its identify reports the firmware version with `-placeholder`).

use kiseki_board::Board;
use kiseki_board::build_options::{BuildOptions, OptionKey, extra_features};
use kiseki_board::build_target::ChipFamily;
use kiseki_board::build_target::chip_features;
use kiseki_board::model::{BusKind, LinkKind, ResourceKind};
use kiseki_fw_support::tables::Rp2040Drivers;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The crystal frequency embassy-rp's `ClockConfig::crystal` set-up is
/// made for (its system PLL: refdiv 1, feedback divider 125, VCO 1500 MHz,
/// post dividers 6 and 2: 125 MHz system clock; embassy-rp 0.10.0
/// `src/clocks.rs`). Another crystal needs its own PLL values (not built).
const XOSC_HZ: u32 = 12_000_000;
/// System clock from that set-up.
const SYSCLK_HZ: u32 = 125_000_000;

/// RP2040 SRAM: 264 KiB, of which the four striped 64 KiB banks at
/// 0x2000_0000 are used (SRAM4/5, 4 KiB each at 0x2004_0000, are left
/// free; RP2040 datasheet section 2.6.2).
const RAM_ORIGIN: u32 = 0x2000_0000;
const RAM_KIB: u32 = 256;
/// Flash (XIP) starts at 0x1000_0000; the first 256 bytes are the
/// second-stage bootloader the ROM loads and checks (datasheet 2.8.1).
const FLASH_ORIGIN: u32 = 0x1000_0000;
const BOOT2_BYTES: u32 = 256;
/// The head of an image behind Katapult (`src/katboot.rs`): vectors, stamp
/// and the code up to the completeness check, inside the first 4 KiB flash
/// sector.
const HEAD_BYTES: u32 = 1024;
/// Flash size budget of the image, bytes (second stage included): 512 KiB
/// (user decision 2026-12-01; the Eddy USB has 2 MiB of flash).
const SIZE_BUDGET: u32 = 512 * 1024;

fn fail(msg: impl AsRef<str>) -> ! {
    let msg = msg.as_ref();
    // A file diagnostic (`<file>[:l:c]: error: ...`) says "error" itself.
    if msg.lines().next().is_some_and(|l| l.contains(": error: ")) {
        eprintln!("\n{msg}\n");
    } else {
        eprintln!("\nerror: {msg}\n");
    }
    std::process::exit(1);
}

/// `GPIO<n>` -> n.
fn gpio(pin: &str) -> Option<u8> {
    pin.strip_prefix("GPIO")?.parse().ok().filter(|n| *n <= 29)
}

fn main() {
    // Every option comes through `BuildOptions`, from the options file
    // `KISEKI_FW_BUILD_OPTIONS` names. First, so that a bare `cargo build` (no
    // file) fails at once (user decision 2026-12-08).
    let opts = BuildOptions::from_process_env().unwrap_or_else(|e| fail(e.to_string()));
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let repo = manifest.join("../..");
    println!("cargo:rerun-if-changed=build.rs");
    for l in opts.rerun_lines() {
        println!("{l}");
    }
    let board_path = match opts.raw(OptionKey::Board) {
        Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
        Some(p) if !p.contains('/') && !p.ends_with(".kdl") => {
            repo.join("configs/boards").join(format!("{p}.board.kdl"))
        }
        Some(p) => repo.join(p),
        None => {
            fail("the options file has no `board`: write it with `cargo fw build` (fw/README.md)")
        }
    };
    if let Some(dir) = board_path.parent() {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    let board = Board::load(&board_path).unwrap_or_else(|e| {
        fail(format!(
            "board file {} does not load:\n{e}",
            board_path.display()
        ))
    });
    let opt = |k: OptionKey| opts.get(k).map(str::to_string);
    if board.info.simulated {
        fail(format!(
            "board file {} is marked `simulated #true`: simulator only, not firmware",
            board_path.display()
        ));
    }
    let allow_placeholder = opt(OptionKey::AllowPlaceholder).as_deref() == Some("1");
    if let Some(what) = &board.info.placeholder {
        if !allow_placeholder {
            fail(format!(
                "board file {} still holds placeholders ({what}).\n\
                 Every line marked PLACEHOLDER must be replaced from the board's schematic and the \
                 `placeholder` line removed (docs/rp2040.md, \"Board facts\").\n\
                 `--set allow-placeholder=1` builds a test image that must never be flashed.",
                board_path.display()
            ));
        }
        println!(
            "cargo::warning=placeholder board {}: a test image, not for flashing ({what})",
            board.id
        );
    }
    // The device-instance choices (`link`, `bootloader`, `flash-kib`) the
    // options state: the same function `cargo fw`'s plan resolves
    // with, so both compute the same build hash (K-622 review finding 1).
    let choices = kiseki_board::build_options::device_choices(&opts).unwrap_or_else(|e| fail(e));
    let device = board
        .resolve(&choices)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    let mcu = &device.mcu;
    if ChipFamily::of_chip(&mcu.chip) != Some(ChipFamily::Rp2040) {
        fail(format!(
            "board {}: mcu \"{}\" is not built by kiseki-fw-rp (RP2040 only); STM32 boards build \
             with kiseki-fw-stm32 (fw/README.md)",
            board.id, mcu.chip
        ));
    }
    // The image drives motors, drivers, heaters, fans (`pwm-output`s),
    // thermistors, inputs and the LED chain; not yet plain `output`s
    // (docs/rp2040.md, "What the image drives"). An image built
    // for a board that has an `output` would flash and silently ignore
    // it: refused, unless the explicit bench opt-in `motors-only=1` (a
    // bench option: its own build hash term, so bring-up of a printer
    // config never accepts the image). An LED chain the config does not
    // use (`neopixel "off"`) is held at its safe level (data low) by the
    // boot code's masks.
    //
    // The `motors-only` image drives the motors and drivers and reads the
    // thermistors only: its heater and fan gates and LED data stay at the
    // boot code's safe levels (`board::SAFE_LOW`), its inputs are not
    // read, and the image says so in identify (the firmware version's
    // `-motors`) and in its boot log. The `neopixel` option a config
    // derives for a board with an LED chain is accepted (and hashed) in
    // such an image although nothing drives the chain: the `motors-only`
    // hash term already keeps every printer bring-up from accepting the
    // image, and the boot log names the chain.
    let motors_only = match opt(OptionKey::MotorsOnly).as_deref().map(str::trim) {
        None => false,
        Some("1") => true,
        Some(v) => fail(format!("--set motors-only={v}: 1 (or leave it out)")),
    };
    let neopixel_used = match opt(OptionKey::Neopixel).as_deref().map(str::trim) {
        None | Some("board") => true,
        Some("off") => false,
        Some(v) => fail(format!("neopixel \"{v}\": expected `board` or `off`")),
    };
    let undriven: Vec<String> = board
        .resources
        .iter()
        .filter(|r| match r.kind {
            ResourceKind::Heater(_)
            | ResourceKind::PwmOutput(_)
            | ResourceKind::Input(_)
            | ResourceKind::Neopixel { .. } => motors_only,
            ResourceKind::Output(_) => true,
            _ => false,
        })
        .map(|r| format!("{} `{}`", r.kind.node_type(), r.name))
        .collect();
    if !undriven.is_empty() && !motors_only {
        fail(format!(
            "board {}: kiseki-fw-rp does not drive plain `output`s yet; an image would ignore {}. \
             Not built (docs/rp2040.md, \"What the image drives\"). A bench image that \
             holds every gate off: `--set motors-only=1`.",
            board.id,
            undriven.join(", ")
        ));
    }
    // `heat-without-watchdog` and `hardware-pwm` act on heaters and fans,
    // which the `motors-only` image does not drive: refused there rather
    // than carried in its build hash and ignored.
    let heat_unguarded = match opt(OptionKey::HeatWithoutWatchdog)
        .as_deref()
        .map(str::trim)
    {
        None | Some("0") => false,
        Some("1") => true,
        Some(v) => fail(format!("heat-without-watchdog \"{v}\": expected 1 or 0")),
    };
    let hardware_pwm = match opt(OptionKey::HardwarePwm).as_deref().map(str::trim) {
        None | Some("on") => true,
        Some("off") => false,
        Some(v) => fail(format!("hardware-pwm \"{v}\": expected `on` or `off`")),
    };
    if motors_only {
        for k in [OptionKey::HeatWithoutWatchdog, OptionKey::HardwarePwm] {
            if opts.get(k).is_some() {
                fail(format!(
                    "`{}`: the `motors-only` bench image drives no heater or fan",
                    k.file_name()
                ));
            }
        }
    }
    if motors_only && board.steppers().next().is_none() {
        fail(format!(
            "`motors-only`: board {} has no stepper; the option is for a bench image of a board with motors",
            board.id
        ));
    }
    // The `bench-stream` image (fw-core's `bench`: heater and PWM output
    // requests refused) is built on the `motors-only` image only, so it
    // has no heater, fan or LED code at all.
    let bench_stream = std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_some();
    if bench_stream && !motors_only {
        fail(
            "`--features bench-stream` on the RP2040: build it with `--set motors-only=1` (the bench image drives the motors only; docs/rp2040.md, \"Tick statistics and the bench image\")",
        );
    }
    if motors_only {
        println!(
            "cargo::warning=motors-only bench image of board {}: never a printer's image; not driven (gates and LED data held at their safe levels) or not read (inputs): {}",
            board.id,
            if undriven.is_empty() {
                "nothing".to_string()
            } else {
                undriven.join(", ")
            }
        );
    }
    // Options the config accepts for an RP2040 device, or bench options,
    // that this image does not implement yet: an image must not claim
    // them (in its build hash) and ignore them.
    for k in [
        OptionKey::StatusPin,
        OptionKey::SparePins,
        OptionKey::SocketModules,
        OptionKey::CommPinIdle,
        OptionKey::TestPwmOutputs,
        OptionKey::TestNeopixel,
        OptionKey::BootMarker,
    ] {
        if opts.get(k).is_some() {
            fail(format!(
                "`{}`: not built in kiseki-fw-rp yet (docs/rp2040.md)",
                k.file_name()
            ));
        }
    }
    // Step output: burst or precise-pio (`cargo fw` and the config refuse
    // the others for an RP2040 already; checked again so an options file
    // written by hand cannot claim one).
    println!("cargo::rustc-check-cfg=cfg(step_precise_pio)");
    let precise_pio = match opt(OptionKey::StepOutput).map(|v| v.trim().to_string()) {
        None => false,
        Some(v) if v == "burst" => false,
        Some(v) if v == "precise-pio" => true,
        Some(v) => fail(format!(
            "step-output \"{v}\": the RP2040 image has the burst and precise-pio step outputs only"
        )),
    };
    if precise_pio {
        // One PIO0 state machine per board stepper, used or not: at least
        // one motor (the config refuses it on a device that drives none,
        // as the Eddy USB), at most four steppers on the board, each STEP
        // active high. The config refuses the same cases first
        // (`kiseki-config` `firmware_options`); this is the backstop for an
        // options file made by hand.
        if board.steppers().count() == 0 {
            fail(format!(
                "step-output \"precise-pio\": board {} has no stepper, so the step output has nothing to drive: remove it",
                board.id
            ));
        }
        for (r, m) in board.steppers() {
            if m.step.active_low {
                fail(format!(
                    "step-output \"precise-pio\": board {} has an active-low STEP pin (stepper `{}`), which the PIO program does not drive; use step-output \"burst\"",
                    board.id, r.name
                ));
            }
        }
        if board.steppers().count() > kiseki_fw_support::pio_run::MAX_MOTORS {
            fail(format!(
                "step-output \"precise-pio\": board {} has {} steppers, more than {} (one PIO0 state machine each, used or not); use step-output \"burst\"",
                board.id,
                board.steppers().count(),
                kiseki_fw_support::pio_run::MAX_MOTORS
            ));
        }
        println!("cargo::rustc-cfg=step_precise_pio");
    }
    // No USB-to-CAN bridge on the RP2040: an image must not claim it (in
    // the build hash).
    kiseki_fw_support::chip::can_bridge_refusal(&mcu.chip, opts.get(OptionKey::CanBridge))
        .unwrap_or_else(|e| fail(e));
    let target = std::env::var("TARGET").unwrap_or_default();
    if target != ChipFamily::Rp2040.target() {
        fail(format!(
            "the RP2040 builds for {}, not {target}: build it with `cargo fw build`",
            ChipFamily::Rp2040.target(),
        ));
    }
    if mcu.hse_hz != Some(XOSC_HZ) {
        fail(format!(
            "board {}: hse-hz {:?}; this crate's clock set-up needs a {XOSC_HZ} Hz crystal",
            board.id, mcu.hse_hz
        ));
    }
    // At the start of flash, or behind Katapult (katboot.rs).
    let behind_katapult =
        kiseki_board::build_target::rp2040_behind_katapult(&mcu.bootloader, &device.link.kind)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    println!("cargo::rustc-check-cfg=cfg(behind_katapult)");
    if behind_katapult {
        println!("cargo::rustc-cfg=behind_katapult");
    }
    if behind_katapult != std::env::var_os("CARGO_FEATURE_BEHIND_KATAPULT").is_some() {
        fail(format!(
            "board {}: the feature `{}` and the bootloader option disagree: build with `cargo fw build`",
            board.id,
            kiseki_board::build_target::RP2040_KATAPULT_FEATURE
        ));
    }
    let can = match &device.link.kind {
        LinkKind::Usb { .. } => None,
        LinkKind::Can { rx, tx, .. } => {
            let pin = |p: &kiseki_board::model::Pin| {
                gpio(p.as_str()).unwrap_or_else(|| {
                    fail(format!(
                        "board {}: link `{}`: {p} is not a GPIO0..29",
                        board.id, device.link.name
                    ))
                })
            };
            Some((pin(rx), pin(tx)))
        }
        LinkKind::Uart(_) | LinkKind::Process => fail(format!(
            "board {}: link `{}` is not a USB or CAN link; kiseki-fw-rp has no other",
            board.id, device.link.name
        )),
    };
    if let Some(v) = opt(OptionKey::UartBaud) {
        fail(format!(
            "uart-baud \"{v}\": link \"{}\" of board {} is not a UART link (only a UART link has a baud rate)",
            device.link.name, board.id
        ));
    }

    log_cfg(&opts, &board.id, mcu.window_kib());

    // Safe levels (`__pre_init` in ramimage.rs, the forcing in safe.rs):
    // driver enables and STEP inactive, heaters, PWM outputs and LED data
    // lines low, CAN TX high (recessive), as two SIO masks.
    let safe = kiseki_fw_support::tables::rp2040_safe_words(&device)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));

    // The bit-banged SPI buses: RTD converters (`rtd-bus`, `rtd`,
    // `thermistors`; the shared rtd.rs) and the accelerometer
    // (`accelerometer` on `spi-bus`, or on the converters' wires; the shared
    // accel.rs). A bus nothing reads is refused: an image must not claim (in
    // its build hash) one it does not open.
    let spi = kiseki_fw_support::tables::rp2040_spi(&board, &opts, safe)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    let rtd = &spi.rtd;
    // `shared_sensor_dma` (accel.rs) is the STM32F103's: never set here.
    for c in [
        "rtd",
        "accelerometer",
        "accel_spi_gpio",
        "accel_on_rtd_bus",
        "shared_sensor_dma",
    ] {
        println!("cargo::rustc-check-cfg=cfg({c})");
    }

    // memory.x
    // What comes before `.vector_table`: the second stage, or Katapult and
    // the image's head.
    let before = if behind_katapult {
        mcu.app_offset() + HEAD_BYTES
    } else {
        BOOT2_BYTES
    };
    let flash_len = mcu
        .flash_kib
        .checked_mul(1024)
        .and_then(|f| f.checked_sub(before))
        .filter(|l| *l > 0)
        .unwrap_or_else(|| fail(format!("flash-kib {} does not fit", mcu.flash_kib)));
    let memory = if behind_katapult {
        katapult_memory(FLASH_ORIGIN + mcu.app_offset(), flash_len)
    } else {
        format!(
            "MEMORY\n{{\n  BOOT2 : ORIGIN = {FLASH_ORIGIN:#010x}, LENGTH = {BOOT2_BYTES:#x}\n  \
         FLASH : ORIGIN = {:#010x}, LENGTH = {flash_len:#x}\n  \
         RAM   : ORIGIN = {RAM_ORIGIN:#010x}, LENGTH = {}K\n}}\n\n\
         SECTIONS {{\n  .boot2 ORIGIN(BOOT2) :\n  {{\n    KEEP(*(.boot2));\n  }} > BOOT2\n}} INSERT BEFORE .text;\n{}",
            FLASH_ORIGIN + BOOT2_BYTES,
            RAM_KIB,
            ram_image_sections()
        )
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    std::fs::write(out.join("memory.x"), memory).unwrap_or_else(|e| fail(e.to_string()));
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rustc-link-arg-bins=--nmagic");
    // `Reset` calls our `__pre_init` (ramimage.rs), not embassy-rp's.
    println!("cargo:rustc-link-arg-bins=--wrap=__pre_init");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");
    println!("cargo:rustc-link-arg-bins=-Tsize_budget.x");
    // Flash size budget (fw/README.md "Size budget"): the link fails above it.
    // The image is far below the flash; the budget catches growth.
    let first = if behind_katapult { "HEAD" } else { "BOOT2" };
    let x = format!(
        "ASSERT(__sidata + (__edata - __sdata) - ORIGIN({first}) <= {SIZE_BUDGET}, \
         \"kiseki-fw-rp image above its {SIZE_BUDGET}-byte budget (fw/README.md, Size budget)\");\n"
    );
    std::fs::write(out.join("size_budget.x"), x).unwrap_or_else(|e| fail(e.to_string()));

    // board.rs
    let mut rs = String::new();
    let _ = writeln!(
        rs,
        "/// Board id (file stem).\npub const BOARD_ID: &str = {:?};",
        board.id
    );
    let _ = writeln!(
        rs,
        "/// MCU named in the board file.\npub const CHIP: &str = {:?};",
        mcu.chip
    );
    let _ = writeln!(
        rs,
        "/// Device build hash, reported in identify: the must-match word (CPU, flash size or boot2, bootloader offset, board-name hash, link kind; `kiseki_board::build_word`) in the upper half, the config hash (board hash + chosen link name + the firmware-shaping options + the cargo features beyond the chip's + a term per bench option that changes the image: `BuildOptions::image_build_hash`) in the lower.\npub const BOARD_HASH: u64 = {:#018x};",
        {
            // The function `cargo fw` computes the hash it expects
            // with (a bench option set here adds its term, used or not).
            let chip_feats: Vec<&str> = chip_features("kiseki-fw-rp").collect();
            let features = extra_features(std::env::vars(), &chip_feats);
            opts.with_resolved_log(mcu.window_kib())
                .unwrap_or_else(|e| fail(e))
                .image_build_hash(device.build_hash(), &features)
        }
    );
    let _ = writeln!(
        rs,
        "/// Safe levels (bit n = GPIOn): driven high (driver enables, CAN TX).\npub const SAFE_HIGH: u32 = {:#010x};\n/// Safe levels: driven low (STEP, heaters, PWM outputs, LED data).\npub const SAFE_LOW: u32 = {:#010x};",
        safe.high, safe.low
    );
    let _ = writeln!(
        rs,
        "/// Chip selects on the SPI wires (bit n = GPIOn): high from the boot code on, not forced by a fault.\npub const SPI_CS: u32 = {:#010x};",
        spi.cs_mask
    );
    let _ = writeln!(
        rs,
        "/// Built from a board file that still holds placeholders (`--set allow-placeholder=1`).\npub const PLACEHOLDER: bool = {};",
        board.info.placeholder.is_some()
    );
    let _ = writeln!(
        rs,
        "/// The `motors-only` bench image: the board's heaters, fans, LED chains held at their safe levels, its inputs not read.\npub const MOTORS_ONLY: bool = {motors_only};\n/// What that image holds off (boot log).\n#[allow(dead_code)]\npub const HELD_OFF: &str = {:?};",
        undriven.join(", ")
    );
    let motor_pins = motor_tables(&device, &opts, &safe, &mut rs);
    let _ = writeln!(
        rs,
        "/// Crystal (checked: the clock set-up's).\npub const XOSC_HZ: u32 = {XOSC_HZ};\n/// System clock.\npub const SYSCLK_HZ: u32 = {SYSCLK_HZ};"
    );
    let _ = writeln!(
        rs,
        "/// Flash size, KiB.\npub const FLASH_KIB: u32 = {};",
        mcu.flash_kib
    );
    let _ = writeln!(
        rs,
        "/// Optimisation level of the firmware crate (Cargo profile).\npub const OPT_LEVEL: &str = {:?};",
        std::env::var("OPT_LEVEL").unwrap_or_default()
    );
    // The id, or its prefix with the chip suffix appended at run time.
    let (device_id, chip_suffix) = match kiseki_board::build_options::device_id_spec(&opts) {
        Ok(Some((id, s))) => (Some(id), s),
        Ok(None) => (None, false),
        Err(e) => fail(e),
    };
    let _ = writeln!(
        rs,
        "/// Device id set at build time (`device-id`); `None`: derived from the flash unique id.\npub const DEVICE_ID_OVERRIDE: Option<&str> = {device_id:?};"
    );
    let _ = writeln!(
        rs,
        "/// `device-id-suffix \"chip\"`: `DEVICE_ID_OVERRIDE` is a prefix and the\n/// id is `<prefix>-xxxx` from the flash unique id's hash.\npub const DEVICE_ID_CHIP_SUFFIX: bool = {chip_suffix};"
    );
    // Watchdog: on unless `watchdog "off"` (no bootloader that could
    // be reset by it: the ROM's BOOTSEL mode does not run the watchdog).
    let watchdog = match opt(OptionKey::Watchdog).as_deref() {
        None | Some("on") => true,
        Some("off") => false,
        Some(v) => fail(format!("watchdog \"{v}\": on or off")),
    };
    let _ = writeln!(
        rs,
        "/// Hardware watchdog (`watchdog`, default on).\npub const WATCHDOG: bool = {watchdog};"
    );
    // Heating without the watchdog: refused by fw-core unless this user
    // override is set (docs/thermal.md, "No watchdog, no heating"), as on
    // the STM32 images.
    if !watchdog {
        println!(
            "cargo::warning=build without the watchdog (watchdog \"off\"): hangs are not reset and the image refuses to heat unless built with heat-without-watchdog \"1\"."
        );
    }
    if heat_unguarded && !watchdog {
        println!(
            "cargo::warning=heat-without-watchdog \"1\" without the watchdog: this image heats without a watchdog. A dead motion interrupt is covered only by the supervisor task, a full hang (HardFault aside) by nothing. The printer config must say `heat-without-watchdog #true` for this device. Stay with the printer while it heats."
        );
    }
    let _ = writeln!(
        rs,
        "/// Heat even without a watchdog (`heat-without-watchdog`, user override).\n#[allow(dead_code)]\npub const HEAT_WITHOUT_WATCHDOG: bool = {heat_unguarded};"
    );

    // Status LED: `Board::status_led()` (the `led` named STATUS, else the first).
    println!("cargo::rustc-check-cfg=cfg(status_led)");
    // The link (`main.rs`; the shared `kiseki-fw-stm32/src/outbox.rs` has
    // link-specific parts).
    println!("cargo::rustc-check-cfg=cfg(link_usb)");
    // `usb_link_common.rs` (the STM32 crate's file) mentions the STM32-only
    // CAN bridge; the cfg is never set here.
    println!("cargo::rustc-check-cfg=cfg(can_bridge)");
    println!("cargo::rustc-check-cfg=cfg(link_can)");
    println!("cargo::rustc-check-cfg=cfg(link_uart)");
    match can {
        None => println!("cargo::rustc-cfg=link_usb"),
        Some((rx, tx)) => {
            println!("cargo::rustc-cfg=link_can");
            can_tables(&opts, rx, tx, &mut rs);
        }
    }
    println!("cargo::rustc-check-cfg=cfg(eddy_probe_bus)");
    println!("cargo::rustc-check-cfg=cfg(adc)");
    // Same pick as the STM32 image: `Board::status_led()`.
    let led = board.status_led().map(|(r, o)| (r.name.clone(), o.clone()));
    match &led {
        Some((name, o)) => {
            let n = gpio(o.pin.as_str())
                .unwrap_or_else(|| fail(format!("led `{name}`: pin {} is not a GPIO0..29", o.pin)));
            println!("cargo::rustc-cfg=status_led");
            let _ = writeln!(
                rs,
                "/// Status LED `{name}` ({}).\npub const STATUS_LED_PIN: &str = {:?};\n/// Its polarity.\npub const STATUS_LED_ACTIVE_LOW: bool = {};\n\
                 /// Normal operation keeps it on (`normal=\"steady\"`).\npub const STATUS_LED_STEADY: bool = {};\n\
                 /// The LED pin.\nmacro_rules! status_led_pin {{ ($p:ident) => {{ $p.PIN_{n} }}; }}\npub(crate) use status_led_pin;",
                o.pin,
                o.pin.as_str(),
                o.active_low,
                o.steady
            );
        }
        None => {
            let _ = writeln!(
                rs,
                "/// No status LED.\npub const STATUS_LED_PIN: &str = \"none\";\npub const STATUS_LED_STEADY: bool = false;"
            );
        }
    }

    // Heaters, fans and inputs (`power.rs`, `inputs.rs`): not in the
    // `motors-only` image.
    let led_pin = led.as_ref().and_then(|(_, o)| gpio(o.pin.as_str()));
    println!("cargo::rustc-check-cfg=cfg(power)");
    println!("cargo::rustc-check-cfg=cfg(inputs)");
    if !motors_only {
        power_tables(&board, hardware_pwm, &safe, &mut rs);
        let driven = safe.high
            | safe.low
            | motor_pins
            | led_pin.map_or(0, |n| 1u32 << n)
            | spi.cs_mask
            | spi.bus_mask
            | can.map_or(0, |(rx, tx)| 1u32 << rx | 1u32 << tx);
        input_tables(&device, driven, &mut rs);
    }

    // The LED chain (`neopixel.rs`): the board's first `neopixel`, unless
    // the config does not use it (`neopixel "off"`) or the image is the
    // `motors-only` one. Its pin is in `SAFE_LOW` (every `neopixel` pin
    // is), so the boot code holds it low until the PIO takes it.
    println!("cargo::rustc-check-cfg=cfg(neopixel)");
    let (chain, warns) = kiseki_fw_support::tables::rp2040_neopixel(&board)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    match chain.filter(|_| neopixel_used && !motors_only) {
        // The CAN controller takes PIO1 whole.
        Some((name, n)) if can.is_some() => {
            println!(
                "cargo::warning=board {}: neopixel `{name}` is not driven: with the CAN link PIO1 is the CAN controller; its data line (GPIO{n}) stays low",
                board.id
            );
            no_chain(&mut rs);
        }
        Some((name, n)) => {
            for w in warns {
                println!("cargo::warning=board {}: {w}", board.id);
            }
            if safe.low & (1u32 << n) == 0 {
                fail(format!(
                    "neopixel `{name}`: GPIO{n} is not in the safe low mask"
                ));
            }
            println!("cargo::rustc-cfg=neopixel");
            let _ = writeln!(
                rs,
                "/// The addressable LED chain `{name}`: its data pin (GPIO number).\npub const NEOPIXEL_PIN: u8 = {n};\n/// Its name.\npub const NEOPIXEL_NAME: &str = {name:?};\n\
                 /// (PIO1, DMA channel 0, the data pin) for the LED chain.\nmacro_rules! neopixel_parts {{ ($p:ident) => {{ ($p.PIO1, $p.DMA_CH0, $p.PIN_{n}) }}; }}\npub(crate) use neopixel_parts;"
            );
        }
        None => no_chain(&mut rs),
    }

    // The I2C bus, the eddy probe's: only with the `i2c-bus` option (a
    // board i2c-bus name; `cargo fw` derives it from the printer config's
    // `i2c-bus` declaration on this device; user decision 2026-12-08).
    // Without it the image never touches an I2C block or its pins. A board
    // bus only: pins (`<scl>,<sda>`) are refused (pin functions:
    // `kiseki_fw_support::chip::rp2040_i2c_pin`, host-tested).
    let i2c = match opt(OptionKey::I2cBus).as_deref().map(str::trim) {
        None | Some("off") => None,
        Some(w) if w.contains(',') => fail(format!(
            "i2c-bus \"{w}\": the RP2040 image drives a board i2c-bus by name, not pins"
        )),
        Some(w) => Some(
            board
                .buses
                .iter()
                .enumerate()
                .find_map(|(i, b)| match &b.kind {
                    BusKind::I2c { periph, scl, sda } if b.name == w => {
                        Some((i, b.name.clone(), periph.clone(), scl.clone(), sda.clone()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| {
                    fail(format!(
                        "i2c-bus \"{w}\": board {} has no i2c-bus `{w}`",
                        board.id
                    ))
                }),
        ),
    };
    // The bus clock and the internal pull-ups are not build options: the
    // device applies the printer config's mode at run time (the
    // `bus_mode` byte; power-on default 400 kHz, external pull-ups; user
    // decision 2026-12-02).
    if let Some((i, name, periph, scl, sda)) = &i2c {
        let block = match periph.as_str() {
            "I2C0" => 0u8,
            "I2C1" => 1,
            _ => fail(format!(
                "i2c-bus `{name}`: peripheral {periph} is not I2C0 or I2C1"
            )),
        };
        let pin = |p: &kiseki_board::model::Pin, what: &str, odd: u8| {
            let n = gpio(p.as_str()).unwrap_or_else(|| {
                fail(format!("i2c-bus `{name}`: {what} {p} is not a GPIO0..29"))
            });
            if kiseki_fw_support::chip::rp2040_i2c_pin(n) != Some((block, odd == 1)) {
                fail(format!(
                    "i2c-bus `{name}`: {p} is not {periph} {what} (RP2040 datasheet 1.4.3, Table 2)"
                ));
            }
            n
        };
        let (scl_n, sda_n) = (pin(scl, "SCL", 1), pin(sda, "SDA", 0));
        println!("cargo::rustc-cfg=eddy_probe_bus");
        // Board bus index as the printer config's `i2c-bus from=` sends
        // it (`EddyProbeBus::Board`); a pin request never matches
        // (0xFE: no STM32-style pin code exists for an RP2040 GPIO).
        let index = board
            .buses
            .iter()
            .take(*i)
            .filter(|b| matches!(b.kind, BusKind::I2c { .. }))
            .count();
        let _ = writeln!(
            rs,
            "/// The eddy probe bus (board `i2c-bus`, its block and pins).\npub const EDDY_PROBE_BUS: (&str, &str, &str) = ({name:?}, {:?}, {:?});\n\
             /// The bus this image drives, for the host's request check (clock and pull-ups at run time).\npub const EDDY_PROBE_BUILT: kiseki_fw_support::i2c::BuiltBus = kiseki_fw_support::i2c::BuiltBus {{ board_index: Some({index}), scl: 0xFE, sda: 0xFE }};\n\
             /// (I2C block, SCL, SDA) peripherals.\nmacro_rules! eddy_probe_parts {{ ($p:ident) => {{ ($p.{periph}, $p.PIN_{scl_n}, $p.PIN_{sda_n}) }}; }}\npub(crate) use eddy_probe_parts;\n\
             // The I2C block's interrupt binding.\nembassy_rp::bind_interrupts!(pub struct EddyProbeIrqs {{ {periph}_IRQ => embassy_rp::i2c::InterruptHandler<embassy_rp::peripherals::{periph}>; }});",
            scl.as_str(),
            sda.as_str(),
        );
    }

    // Thermistors: the board's `thermistor`s in order (with an RTD
    // converter the ones the config uses), ADC channel i = the i-th. The RP2040's ADC inputs AIN0..3 are GPIO26..29 (datasheet
    // section 4.9, "ADC and Temperature Sensor", CS.AINSEL 0..3).
    let therms: Vec<(String, u8)> = board
        .resources
        .iter()
        .filter_map(|r| match &r.kind {
            ResourceKind::Thermistor(t) => Some((r.name.clone(), t.pin.clone())),
            _ => None,
        })
        .filter(|(name, _)| {
            rtd.as_ref()
                .is_none_or(|r| r.channels.thermistors().contains(name))
        })
        .map(|(name, pin)| {
            let n = gpio(pin.as_str())
                .filter(|n| (26..=29).contains(n))
                .unwrap_or_else(|| {
                    fail(format!(
                        "thermistor `{name}`: {pin} is not an ADC input (GPIO26..29, RP2040 datasheet 4.9)"
                    ))
                });
            (name, n)
        })
        .collect();
    if therms.len() > 4 {
        fail("more than 4 thermistors (the wire carries 4)");
    }
    let _ = writeln!(
        rs,
        "/// Board `thermistor`s (ADC channels).\npub const ADC_COUNT: usize = {};\n/// Their names and GPIOs.\n#[allow(dead_code)]\npub const ADC_PINS: [(&str, u8); {}] = {:?};",
        therms.len(),
        therms.len(),
        therms
    );
    if !therms.is_empty() {
        println!("cargo::rustc-cfg=adc");
        let chans: Vec<String> = therms
            .iter()
            .map(|(_, n)| {
                format!(
                    "embassy_rp::adc::Channel::new_pin($p.PIN_{n}, embassy_rp::gpio::Pull::None)"
                )
            })
            .collect();
        let _ = writeln!(
            rs,
            "/// (ADC, its channels) for the thermistors.\nmacro_rules! adc_parts {{ ($p:ident) => {{ ($p.ADC, [{}]) }}; }}\npub(crate) use adc_parts;",
            chans.join(", ")
        );
    }
    rs.push_str(&kiseki_fw_support::tables::rtd_render(
        rtd.as_ref(),
        therms.len(),
    ));
    if rtd.is_some() {
        println!("cargo::rustc-cfg=rtd");
    }
    rs.push_str(&kiseki_fw_support::tables::rp2040_rtd_pins_render(
        rtd.as_ref(),
    ));
    if let Some(a) = &spi.accel {
        println!("cargo::rustc-cfg=accelerometer");
        println!(
            "cargo::rustc-cfg={}",
            if a.shared {
                "accel_on_rtd_bus"
            } else {
                "accel_spi_gpio"
            }
        );
        rs.push_str(&kiseki_fw_support::tables::accelerometer_render(a, false));
    }
    std::fs::write(out.join("board.rs"), rs).unwrap_or_else(|e| fail(e.to_string()));
}

/// No LED chain in `board.rs`.
fn no_chain(rs: &mut String) {
    let _ = writeln!(
        rs,
        "/// No addressable LED chain driven.\n#[allow(dead_code)]\npub const NEOPIXEL_NAME: &str = \"none\";"
    );
}

/// The CAN link (`can_link.rs`): its pins and bit rate. A rate the
/// controller cannot make fails the build.
fn can_tables(opts: &BuildOptions, rx: u8, tx: u8, rs: &mut String) {
    let rate: u32 = opts.get(OptionKey::CanBitrate).map_or(1_000_000, |v| {
        v.trim()
            .parse()
            .ok()
            .filter(|b| (10_000..=1_000_000).contains(b))
            .unwrap_or_else(|| fail(format!("can-bitrate \"{v}\": a bit rate 10000..=1000000")))
    });
    if let Err(e) = rp_pio_can::programs::divider(SYSCLK_HZ, rate) {
        fail(format!(
            "can-bitrate \"{rate}\": {e:?}: the PIO's clock divider does not make it from {SYSCLK_HZ} Hz"
        ));
    }
    let _ = writeln!(
        rs,
        "/// CAN bit rate (`can-bitrate`, default 1 Mbit/s).\npub const CAN_BITRATE: u32 = {rate};\n\
         /// CAN RX and TX (`GPIOn`).\npub const CAN_PINS: (u8, u8) = ({rx}, {tx});\n\
         /// (PIO1, RX pin, TX pin, DMA channels 1 and 2) for the CAN controller.\nmacro_rules! can_parts {{ ($p:ident) => {{ ($p.PIO1, $p.PIN_{rx}, $p.PIN_{tx}, ($p.DMA_CH1, $p.DMA_CH2)) }}; }}\npub(crate) use can_parts;"
    );
}

/// The motors (`stepper.rs`): the board's steppers in file order
/// (`kiseki_fw_support::tables::rp2040_motors`, host-tested against the
/// board files), the TMC2209 driver table and its bus or line, the step limit and the
/// analyser mirrors. Emits `cfg(motors)` when the board has a stepper,
/// `cfg(driver_uart)` or `cfg(driver_line)` when a driven motor has a TMC2209
/// on the bus or on a line of its own, and
/// `cfg(step_mirror)` with the `step-mirror` option. Returns the pins it
/// takes (bit n = `GPIOn`).
fn motor_tables(
    device: &kiseki_board::Device<'_>,
    opts: &BuildOptions,
    safe: &kiseki_fw_support::tables::SafeWords,
    rs: &mut String,
) -> u32 {
    let board = device.board;
    println!("cargo::rustc-check-cfg=cfg(motors)");
    println!("cargo::rustc-check-cfg=cfg(driver_uart)");
    println!("cargo::rustc-check-cfg=cfg(driver_line)");
    println!("cargo::rustc-check-cfg=cfg(step_mirror)");
    println!("cargo::rustc-check-cfg=cfg(motor_groups)");
    let unused_opt = opts.get(OptionKey::UnusedMotors).unwrap_or_default();
    let unused: Vec<&str> = unused_opt
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let (motors, bus) = kiseki_fw_support::tables::rp2040_motors(board, &unused)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    let n = motors.len();
    let driven = motors.iter().filter(|m| !m.unused).count() as u32;
    // For `fw/check-rp-ram.sh`: how many motors the image drives, an
    // absolute symbol of the linked image (no byte of it).
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    std::fs::write(
        out.join("motors.x"),
        format!("__kiseki_driven_motors = {driven};\n"),
    )
    .unwrap_or_else(|e| fail(e.to_string()));
    println!("cargo:rustc-link-arg-bins=-Tmotors.x");
    let _ = writeln!(
        rs,
        "/// Motors (the board's steppers, file order; unused ones are inert slots).\npub const MOTOR_COUNT: usize = {n};"
    );
    // Step limit (docs/rp2040.md "Step limit and motion tick"): the
    // RP2040 cost model's value for the driven motors (fitted on the SKR
    // Pico, hardware test 431 part B).
    let precise_pio = opts
        .get(OptionKey::StepOutput)
        .is_some_and(|v| v.trim() == "precise-pio");
    // Which STEP edges step the motor (`step-edges`; burst only, the config
    // refuses precise-pio first).
    use kiseki_fw_support::step::StepEdges;
    let edges = StepEdges::parse(opts.get(OptionKey::StepEdges)).unwrap_or_else(|e| fail(e));
    let both_edges = edges == StepEdges::Both;
    if both_edges && precise_pio {
        fail("step-edges \"both\" is built for step-output \"burst\" only");
    }
    if both_edges {
        kiseki_fw_support::tables::rp2040_both_edges_drivers(&motors)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    }
    let kept = kiseki_fw_support::tables::rp2040_step_pins_kept(&motors, both_edges);
    let release = kiseki_fw_support::tables::rp2040_release_pins(board);
    let _ = writeln!(
        rs,
        "/// Every STEP edge is a step (`step-edges \"both\"`).\n#[allow(dead_code)]\npub const STEP_BOTH_EDGES: bool = {both_edges};\n/// The STEP pins a fault leaves at their level (bit n = GPIOn): every one if every edge steps.\npub const STEP_PINS_KEPT: u32 = {kept:#010x};\n/// Driver enables, heaters and PWM outputs: a fault forces them in every image (`safe.rs` checks it).\npub const RELEASE_PINS: u32 = {release:#010x};"
    );
    let max_steps = if driven == 0 {
        0
    } else if precise_pio {
        // precise-pio: no per-step work in the tick, so its cost model
        // (`step::RP2040_PIO_COST`) gives the cap or refuses the motor
        // count.
        let m = kiseki_fw_support::step::rp2040_pio_max_steps_per_tick(driven);
        if m == 0 {
            fail(format!(
                "board {}: {driven} motors do not fit the motion tick (kiseki_fw_support::step::RP2040_PIO_COST)",
                board.id
            ));
        }
        m
    } else {
        let m = kiseki_fw_support::step::rp2040_max_steps_per_tick(driven, edges);
        if m == 0 {
            fail(format!(
                "board {}: {driven} motors at one step per tick do not fit the motion tick (kiseki_fw_support::step::RP2040_BURST_COST)",
                board.id
            ));
        }
        m
    };
    // Bench images only: a limit set by hand to find the real one
    // on the bench (`ks-device tick-bench --profile s`), as on the STM32
    // images. The overrun monitor and guard stay in force.
    let (max_steps, why) = match opts.get(OptionKey::StepsPerTickLimit) {
        None => (
            max_steps,
            if precise_pio {
                format!("RP2040_PIO_COST for {driven} driven motors")
            } else {
                format!("RP2040_BURST_COST for {driven} driven motors")
            },
        ),
        Some(v) => {
            if std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_none() {
                fail("`steps-per-tick-limit` is for bench images only (--features bench-stream)");
            }
            if driven == 0 {
                fail(format!(
                    "`steps-per-tick-limit`: board {} drives no motor",
                    board.id
                ));
            }
            // The top is the step output's own.
            let cap = if precise_pio {
                kiseki_fw_support::step::PIO_STEP_CAP
            } else {
                kiseki_fw_support::step::BURST_STEP_CAP
            };
            let n: u32 = v
                .trim()
                .parse()
                .ok()
                .filter(|n| (1..=cap).contains(n))
                .unwrap_or_else(|| fail(format!("--set steps-per-tick-limit={v}: 1..={cap}")));
            println!(
                "cargo::warning=--set steps-per-tick-limit={n}: bench image advertises {n} steps/tick instead of the build's {max_steps}"
            );
            (n, "`steps-per-tick-limit` (bench image)".to_string())
        }
    };
    let _ = writeln!(
        rs,
        "/// Most whole steps per motor per motion tick ({why}).\npub const MAX_STEPS_PER_TICK: u32 = {max_steps};"
    );
    // Motor groups (`motor-groups`, docs/rp2040.md
    // "Precise step output"): burst fans the leader's count out to the joined members
    // (`kiseki_fw_support::burst_group`, `stepper.rs`); precise-pio encodes
    // a joined group once and writes the words into every member's state
    // machine (`pio_step.rs`). The group table is `board::MOTOR_GROUPS`,
    // the limit of every grouping `board::GROUP_LIMITS`; without the
    // option nothing of it is in the image.
    if let Some(spec) = opts.get(OptionKey::MotorGroups) {
        let g = kiseki_fw_support::tables::motor_groups(&motors, spec)
            .unwrap_or_else(|e| fail(format!("`motor-groups`: board {}: {e}", board.id)));
        if opts.get(OptionKey::StepsPerTickLimit).is_some() {
            fail(
                "`steps-per-tick-limit` with `motor-groups`: a motor group image's limit follows the grouping in force (its build-time table); build the bench image without groups",
            );
        }
        let driven_mask = motors
            .iter()
            .take(8)
            .enumerate()
            .filter(|(_, m)| !m.unused)
            .fold(0u8, |a, (i, _)| a | (1u8 << i));
        let t: [u8; 16] = if precise_pio {
            kiseki_fw_support::pio_group::pio_grouping_limits(driven_mask, &g)
        } else {
            use kiseki_fw_support::burst_group::{BurstModel, burst_grouping_limits};
            burst_grouping_limits(
                BurstModel::Cost(kiseki_fw_support::step::RP2040_BURST_COST.with_edges(edges)),
                driven_mask,
                &g,
            )
        };
        if u32::from(t[0]) != max_steps {
            fail(format!(
                "board {}: motor groups: the split grouping's limit {} is not the image's {max_steps}",
                board.id, t[0]
            ));
        }
        if let Some(j) = (0..t.len()).find(|&j| t[j] == 0) {
            fail(format!(
                "board {}: motor groups: grouping {j:#06b} cannot step (limit 0)",
                board.id
            ));
        }
        println!("cargo::rustc-cfg=motor_groups");
        let _ = writeln!(
            rs,
            "/// Motor groups of this image (`motor-groups`): one motor mask per group, the leader the lowest bit; 0 unused.\npub const MOTOR_GROUPS: [u8; 4] = [{:#04x}, {:#04x}, {:#04x}, {:#04x}];\n/// The step limit of every grouping (entry j: the groups of mask j joined; ESTIMATES for the group terms).\npub const GROUP_LIMITS: [u8; 16] = {t:?};",
            g[0], g[1], g[2], g[3]
        );
    }
    let mirror = match opts.get(OptionKey::StepMirror) {
        None => None,
        Some(spec) => {
            if n == 0 {
                fail(format!(
                    "step-mirror \"{spec}\": board {} has no stepper",
                    board.id
                ));
            }
            let reserved = device
                .reserved_pins
                .iter()
                .filter_map(|p| kiseki_fw_support::tables::bank_pin(p.as_str()))
                .fold(0u32, |w, b| w | 1 << b);
            Some(
                kiseki_fw_support::tables::rp2040_step_mirror(
                    &motors,
                    spec,
                    reserved,
                    kiseki_fw_support::tables::rp2040_header_pins(board),
                )
                .unwrap_or_else(|e| {
                    fail(format!("step-mirror \"{spec}\": board {}: {e}", board.id))
                }),
            )
        }
    };
    // The PIO blocks' state machines: the LED chain's, the step output's,
    // precise-pio's mirrors (`pio_step::mirrors`), its bench image's pulse
    // counter, the driver line and the CAN controller.
    let line = match &bus {
        Some(Rp2040Drivers::Line(n)) => Some(*n),
        _ => None,
    };
    let copies = mirror
        .as_ref()
        .map_or(0, |x| x.step_pairs.len() + x.dir.iter().flatten().count());
    let bench = std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_some();
    let can = matches!(device.link.kind, LinkKind::Can { .. });
    kiseki_fw_support::tables::rp2040_pio_check(can, precise_pio, bench, n, copies, line)
        .unwrap_or_else(|e| fail(e));
    if n == 0 {
        return 0;
    }
    println!("cargo::rustc-cfg=motors");
    let rows: Vec<String> = motors
        .iter()
        .map(|m| {
            format!(
                "crate::stepper::MotorDef {{ step: {}, step_low: {}, dir: {}, dir_low: {}, enable: {}, enable_low: {}, available: {} }}",
                m.step.0, m.step.1, m.dir.0, m.dir.1, m.enable.0, m.enable.1, !m.unused
            )
        })
        .collect();
    let names: Vec<&str> = motors.iter().map(|m| m.name.as_str()).collect();
    let drivers: Vec<String> = motors
        .iter()
        .map(|m| format!("{:?}", m.driver_address))
        .collect();
    let _ = writeln!(
        rs,
        "/// The motors' pins (`GPIOn`) and levels.\npub const MOTORS: [crate::stepper::MotorDef; {n}] = [{}];\n\
         /// Their names (board file).\npub const MOTOR_NAMES: [&str; {n}] = {names:?};\n\
         /// Per motor: the TMC2209 address on the driver bus (`None`: plain STEP/DIR or unused).\npub const DRIVER: [Option<u8>; {n}] = [{}];",
        rows.join(", "),
        drivers.join(", ")
    );
    // Every driven STEP and ENABLE pin must be in the boot code's safe
    // masks (it drives them from the first instructions on).
    for m in motors.iter().filter(|m| !m.unused) {
        let (st, en) = (1u32 << m.step.0, 1u32 << m.enable.0);
        let step_ok = if m.step.1 { safe.high } else { safe.low } & st != 0;
        let en_ok = if m.enable.1 { safe.high } else { safe.low } & en != 0;
        if !step_ok || !en_ok {
            fail(format!(
                "stepper `{}`: STEP or ENABLE not in the safe masks (kiseki_fw_support::tables::rp2040_safe_words)",
                m.name
            ));
        }
    }
    // The pins this image takes for the motors (`motor_pins!`): STEP, DIR
    // and ENABLE of a driven motor, ENABLE of an unused one (its STEP
    // stays at the boot code's safe level, its DIR untouched), and the
    // mirror pins.
    let mut taken: Vec<u8> = Vec::new();
    for m in &motors {
        if !m.unused {
            taken.extend([m.step.0, m.dir.0]);
        }
        taken.push(m.enable.0);
    }
    let (marker, pairs, dir_mirror, mirror_pins) = match &mirror {
        Some(x) => {
            println!("cargo::rustc-cfg=step_mirror");
            for b in 0..30u8 {
                if x.pins() & 1 << b != 0 {
                    taken.push(b);
                }
            }
            (
                format!("{:?}", x.marker),
                x.step_pairs
                    .iter()
                    .map(|(s, m)| format!("({s}, {m})"))
                    .collect::<Vec<_>>()
                    .join(", "),
                x.dir
                    .iter()
                    .map(|d| format!("{:#x}", d.map_or(0u32, |b| 1 << b)))
                    .collect::<Vec<_>>()
                    .join(", "),
                x.pins(),
            )
        }
        None => ("None".into(), String::new(), vec!["0"; n].join(", "), 0),
    };
    let dir_pins = motors
        .iter()
        .filter(|m| !m.unused)
        .fold(0u32, |w, m| w | 1 << m.dir.0);
    let _ = writeln!(
        rs,
        "/// DIR pins of the driven motors (SIO outputs, low at start).\npub const DIR_PINS: u32 = {dir_pins:#010x};\n\
         /// Analyser mirrors (`step-mirror`): the motion-tick marker, the (STEP, mirror) pairs, per motor the DIR mirror's bit, every mirror pin.\n#[allow(dead_code)]\npub const MIRROR_MARKER: Option<u8> = {marker};\n#[allow(dead_code)]\npub const MIRROR_PAIRS: &[(u8, u8)] = &[{pairs}];\n#[allow(dead_code)]\npub const DIR_MIRROR: [u32; {n}] = [{dir_mirror}];\n#[allow(dead_code)]\npub const MIRROR_PINS: u32 = {mirror_pins:#010x};\n\
         /// Take the motor pins from the peripherals (never handed to anything else; they are driven through SIO).\nmacro_rules! motor_pins {{ ($p:ident) => {{ let _ = ({},); }}; }}\npub(crate) use motor_pins;",
        taken
            .iter()
            .map(|b| format!("$p.PIN_{b}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if let Some(n) = line {
        println!("cargo::rustc-cfg=driver_line");
        let _ = writeln!(
            rs,
            "/// The TMC2209's own line (`comm-pin`): its pin.\npub const DRIVER_LINE: u8 = {n};\n\
             /// The line's pin.\nmacro_rules! driver_line_pin {{ ($p:ident) => {{ $p.PIN_{n} }}; }}\npub(crate) use driver_line_pin;"
        );
    }
    if let Some(Rp2040Drivers::Uart(b)) = bus {
        println!("cargo::rustc-cfg=driver_uart");
        let periph = format!("UART{}", b.block);
        let _ = writeln!(
            rs,
            "/// The TMC2209 bus (`single-wire-resistor`): name, TX, RX.\npub const DRIVER_BUS: (&str, u8, u8) = ({:?}, {}, {});\n\
             /// (UART block, TX pin, RX pin).\nmacro_rules! driver_uart_parts {{ ($p:ident) => {{ ($p.{periph}, $p.PIN_{}, $p.PIN_{}) }}; }}\npub(crate) use driver_uart_parts;\n\
             // The UART's interrupt binding.\nembassy_rp::bind_interrupts!(pub struct DriverUartIrqs {{ {periph}_IRQ => embassy_rp::uart::BufferedInterruptHandler<embassy_rp::peripherals::{periph}>; }});",
            b.name, b.tx, b.rx, b.tx, b.rx
        );
    }
    taken.iter().fold(0u32, |w, b| w | 1 << b)
}

/// The heaters and PWM outputs (`power.rs`): the board's in file order
/// (`kiseki_fw_support::tables::rp2040_power`, host-tested), hardware PWM
/// on the pin's slice where the board names it and `hardware-pwm` is on.
/// Emits `cfg(power)` when the board has any.
fn power_tables(
    board: &kiseki_board::Board,
    hardware_pwm: bool,
    safe: &kiseki_fw_support::tables::SafeWords,
    rs: &mut String,
) {
    let p = kiseki_fw_support::tables::rp2040_power(board, hardware_pwm, SYSCLK_HZ)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    if p.heaters.is_empty() && p.pwm_outputs.is_empty() {
        return;
    }
    println!("cargo::rustc-cfg=power");
    // Every gate must be in the boot code's safe masks at its inactive
    // level: the forces (safe.rs) and the boot rely on it.
    for g in p.heaters.iter().chain(&p.pwm_outputs) {
        let mask = if g.active_low { safe.high } else { safe.low };
        if mask & 1 << g.pin == 0 {
            fail(format!(
                "`{}`: GPIO{} not in the safe masks at its inactive level (kiseki_fw_support::tables::rp2040_safe_words)",
                g.name, g.pin
            ));
        }
    }
    let gate = |g: &kiseki_fw_support::tables::Rp2040Gate| {
        let (hw, period) = match g.hw {
            Some((slice, b)) => {
                let s = p
                    .slices
                    .iter()
                    .find(|s| s.slice == slice)
                    .unwrap_or_else(|| fail(format!("`{}`: slice {slice} missing", g.name)));
                (format!("Some(({slice}, {b}))"), s.timing.period())
            }
            None => ("None".to_string(), 0),
        };
        format!(
            "crate::power::Gate {{ pin: {}, active_low: {}, hw: {hw}, period: {period} }}",
            g.pin, g.active_low
        )
    };
    let heaters: Vec<String> = p.heaters.iter().map(&gate).collect();
    let fans: Vec<String> = p.pwm_outputs.iter().map(&gate).collect();
    let slices: Vec<String> = p
        .slices
        .iter()
        .map(|s| {
            let pins: u32 = p
                .pwm_outputs
                .iter()
                .filter(|g| g.hw.is_some_and(|(n, _)| n == s.slice))
                .fold(0, |w, g| w | 1 << g.pin);
            format!(
                "crate::power::Slice {{ slice: {}, div_int: {}, top: {}, inv_a: {}, inv_b: {}, pins: {pins:#010x} }}",
                s.slice,
                s.timing.div_int,
                s.timing.top,
                s.a == Some(true),
                s.b == Some(true)
            )
        })
        .collect();
    let names = |v: &[kiseki_fw_support::tables::Rp2040Gate]| -> Vec<String> {
        v.iter().map(|g| g.name.clone()).collect()
    };
    // The pins and slices this image takes from the peripherals: every
    // gate pin and the slices it runs.
    let mut parts: Vec<String> = p
        .heaters
        .iter()
        .chain(&p.pwm_outputs)
        .map(|g| format!("$p.PIN_{}", g.pin))
        .collect();
    parts.extend(p.slices.iter().map(|s| format!("$p.PWM_SLICE{}", s.slice)));
    let _ = writeln!(
        rs,
        "/// Heaters (board order): software PWM through SIO.\npub const HEATERS: [crate::power::Gate; {}] = [{}];\n\
         /// Their names.\n#[allow(dead_code)]\npub const HEATER_NAMES: [&str; {}] = {:?};\n\
         /// PWM outputs (board order): hardware PWM where `hw` is set, else software PWM through SIO.\npub const PWM_OUTPUTS: [crate::power::Gate; {}] = [{}];\n\
         /// Their names.\n#[allow(dead_code)]\npub const PWM_OUTPUT_NAMES: [&str; {}] = {:?};\n\
         /// The PWM slices of the hardware-PWM outputs.\npub const PWM_SLICES: [crate::power::Slice; {}] = [{}];\n\
         /// Take the gate pins and the PWM slices from the peripherals (never handed to anything else).\nmacro_rules! power_pins {{ ($p:ident) => {{ let _ = ({},); }}; }}\npub(crate) use power_pins;",
        heaters.len(),
        heaters.join(", "),
        heaters.len(),
        names(&p.heaters),
        fans.len(),
        fans.join(", "),
        fans.len(),
        names(&p.pwm_outputs),
        slices.len(),
        slices.join(", "),
        parts.join(", ")
    );
}

/// The input slots (`inputs.rs`): the device's input table
/// (`kiseki_fw_support::tables::rp2040_inputs`, host-tested); a slot on a
/// pin in `driven` is unavailable; the rest pull-down mask
/// (`rp2040_input_rest_down`, host-tested). Emits `cfg(inputs)` when there
/// is any.
fn input_tables(device: &kiseki_board::Device<'_>, driven: u32, rs: &mut String) {
    let v = kiseki_fw_support::tables::rp2040_inputs(device, driven)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", device.board.id)));
    if v.is_empty() {
        return;
    }
    println!("cargo::rustc-cfg=inputs");
    let rows: Vec<String> = v
        .iter()
        .map(|i| format!("({}, {})", i.pin, i.available))
        .collect();
    let names: Vec<&str> = v.iter().map(|i| i.name.as_str()).collect();
    let pins: Vec<String> = v
        .iter()
        .filter(|i| i.available)
        .map(|i| format!("$p.PIN_{}", i.pin))
        .collect();
    let _ = writeln!(
        rs,
        "/// Input slots (the device's input table): (GPIO, available).\npub const INPUTS: [(u8, bool); {}] = [{}];\n\
         /// Their names.\n#[allow(dead_code)]\npub const INPUT_NAMES: [&str; {}] = {names:?};\n\
         /// Available slots that rest on the pad pull-down (bit n = GPIOn): no external pull on the board.\npub const INPUT_REST_DOWN: u32 = {:#010x};\n\
         /// Take the available input pins from the peripherals (never handed to anything else).\nmacro_rules! input_pins {{ ($p:ident) => {{ let _ = ({}); }}; }}\npub(crate) use input_pins;",
        rows.len(),
        rows.join(", "),
        rows.len(),
        kiseki_fw_support::tables::rp2040_input_rest_down(&v),
        pins.iter().map(|p| format!("{p},")).collect::<String>()
    );
}

/// The stack's floor, bytes: the link fails when the image (code and
/// read-only data in SRAM, the vector table copy, `.data`, `.bss`,
/// `.uninit`) leaves less of the 256 KiB, i.e. above 240 KiB of static RAM
/// (`docs/rp2040.md`, "Image in SRAM").
const STACK_MIN_BYTES: u32 = 16 * 1024;

/// The whole image in SRAM, the stack below it (`docs/rp2040.md`, "Image
/// in SRAM"):
///
/// * `.kiseki_boot` (FLASH): `__pre_init` (ramimage.rs), the only code
///   besides cortex-m-rt's `Reset` (and lld's long-branch thunks from it)
///   that runs from flash;
/// * `.kiseki_stack` (RAM, NOLOAD, at the start of RAM): the stack, as
///   large as the RAM the image leaves; an overflow runs off the bottom of
///   the SRAM (below 0x2000_0000, no memory: a bus error, RP2040 datasheet
///   2.2) and faults instead of writing over the statics, the vector
///   table copy or the code above it. Its size is the region's length less
///   the span from `.kiseki_ram` to `__euninit`, rounded down to the
///   largest alignment among the sections above it (at least 256, the
///   vector table copy's), so the span does not depend on where it starts;
///   it refers forward to symbols placed after it, and lld repeats its
///   address assignment until they stop changing (as the STM32F103's
///   `.kiseki_stack`, `kiseki-fw-stm32/build.rs`). `_stack_start` (the
///   initial SP) and `_stack_end` are set here, before link.x's PROVIDEs.
///   The HardFault entry (panic.rs) takes a fresh SP when SP is below it;
/// * `.kiseki_ram` (VMA right above the stack, load image in FLASH right
///   after `.kiseki_boot`): every `.text` and `.rodata` input section and
///   the HardFault entry (`.HardFault.*`, before link.x's `.text` takes
///   it), so the `.text` and `.rodata` output sections keep only `Reset`;
///   copied and read back by `__pre_init`;
/// * `.kiseki_vectors` (RAM, NOLOAD, 256-byte aligned for VTOR): the copy
///   of the vector table `__pre_init` makes and points VTOR at.
///
/// ASSERTs: the copy region is not empty, the stack starts the RAM and
/// the image follows it, every static is above it and inside the RAM, and
/// the stack has at least [`STACK_MIN_BYTES`]. `fw/check-rp-ram.sh` checks
/// the linked image from the outside.
fn ram_image_sections() -> String {
    format!(
        "SECTIONS\n{{\n  .kiseki_boot : ALIGN(4)\n  {{\n    KEEP(*(.kiseki_boot .kiseki_boot.*));\n    . = ALIGN(8);\n  }} > FLASH\n\
         \x20 .kiseki_stack (NOLOAD) : ALIGN(256)\n  {{\n    . += (LENGTH(RAM) - (__euninit - __kiseki_ram_start)) & ~(__kiseki_ram_align - 1);\n  }} > RAM\n\
         \x20 .kiseki_ram : ALIGN(8)\n  {{\n    __kiseki_ram_start = .;\n    *(.text .text.*);\n    *(.HardFaultTrampoline);\n    *(.HardFault.*);\n    *(.rodata .rodata.*);\n    . = ALIGN(4);\n    __kiseki_ram_end = .;\n  }} > RAM AT> FLASH\n\
         \x20 .kiseki_vectors (NOLOAD) : ALIGN(256)\n  {{\n    __kiseki_vectors = .;\n    . += SIZEOF(.vector_table);\n    __kiseki_vectors_end = .;\n  }} > RAM\n}}\n\
         INSERT BEFORE .text;\n\
         __kiseki_ram_align = MAX(256, MAX(ALIGNOF(.kiseki_ram), MAX(ALIGNOF(.data), MAX(ALIGNOF(.bss), ALIGNOF(.uninit)))));\n\
         __kiseki_ram_load = LOADADDR(.kiseki_ram);\n\
         _stext = ALIGN(__kiseki_ram_load + SIZEOF(.kiseki_ram), ALIGNOF(.text));\n\
         _stack_end = ADDR(.kiseki_stack);\n\
         _stack_start = ADDR(.kiseki_stack) + SIZEOF(.kiseki_stack);\n\
         ASSERT(__kiseki_ram_end > __kiseki_ram_start, \"kiseki-fw-rp: no code in the SRAM image\");\n\
         ASSERT(_stack_end == ORIGIN(RAM), \"kiseki-fw-rp: stack not at the start of RAM\");\n\
         ASSERT(_stack_start % 8 == 0, \"kiseki-fw-rp: stack top not 8-byte aligned\");\n\
         ASSERT(__kiseki_ram_start == _stack_start, \"kiseki-fw-rp: SRAM image not right above the stack\");\n\
         ASSERT(__sdata >= __kiseki_vectors_end && __sbss >= __kiseki_vectors_end && __suninit >= __kiseki_vectors_end, \"kiseki-fw-rp: .data/.bss/.uninit not above the SRAM image\");\n\
         ASSERT(__euninit <= ORIGIN(RAM) + LENGTH(RAM), \"kiseki-fw-rp: statics past the end of RAM\");\n\
         ASSERT(SIZEOF(.kiseki_stack) >= {STACK_MIN_BYTES}, \"kiseki-fw-rp: stack below {STACK_MIN_BYTES} bytes: static RAM above its budget (docs/rp2040.md, Image in SRAM)\");\n"
    )
}

/// `memory.x` of an image behind Katapult, which starts at `start`: the
/// head (katboot.rs) in place of the second stage, then the same image, and
/// the request slot at Katapult's address, in SRAM5 above the image's RAM
/// (matched by the static's name, as the STM32's). `__kiseki_image_max`:
/// the longest image the boot code's check accepts.
fn katapult_memory(start: u32, flash_len: u32) -> String {
    use kiseki_fw_support::boot::{KATAPULT_SLOT_BYTES, RP2040_KATAPULT_SLOT};
    format!(
        "MEMORY\n{{\n  HEAD  : ORIGIN = {start:#010x}, LENGTH = {HEAD_BYTES:#x}\n  \
         FLASH : ORIGIN = {:#010x}, LENGTH = {flash_len:#x}\n  \
         RAM   : ORIGIN = {RAM_ORIGIN:#010x}, LENGTH = {RAM_KIB}K\n  \
         BOOTREQ : ORIGIN = {RP2040_KATAPULT_SLOT:#010x}, LENGTH = {KATAPULT_SLOT_BYTES}\n}}\n\n\
         SECTIONS\n{{\n  /DISCARD/ : {{ *(.boot2) }}\n\
         \x20 .kiseki_head ORIGIN(HEAD) :\n  {{\n    KEEP(*(.kiseki_head));\n  }} > HEAD\n\
         \x20 .kiseki_bootreq ORIGIN(BOOTREQ) (NOLOAD) :\n  {{\n    KEEP(*(.bss.*KATAPULT_REQUEST_SLOT*));\n  }} > BOOTREQ\n}} INSERT BEFORE .text;\n\
         __kiseki_image_max = {:#x};\n\
         ASSERT(kiseki_head == ORIGIN(HEAD), \"kiseki-fw-rp: the head is not at the image's start\");\n\
         ASSERT(IMAGE_STAMP == ORIGIN(HEAD) + 16, \"kiseki-fw-rp: image stamp misplaced\");\n\
         ASSERT(SIZEOF(.kiseki_bootreq) == {KATAPULT_SLOT_BYTES}, \"kiseki-fw-rp: KATAPULT_REQUEST_SLOT not placed in the Katapult slot\");\n\
         ASSERT(ADDR(.kiseki_bootreq) >= ORIGIN(RAM) + LENGTH(RAM), \"kiseki-fw-rp: the Katapult slot inside the image's RAM\");\n{}",
        start + HEAD_BYTES,
        HEAD_BYTES + flash_len,
        ram_image_sections()
    )
}

/// defmt logging (user decision 2026-12-05): off by default when the
/// writable window (chip flash after the bootloader offset) is 128 KiB or
/// less, on above; the `log` option (`firmware { log }`) overrides
/// (`BuildOptions::check_log`, which also checks `DEFMT_LOG`). Emits
/// `cfg(log)` when on: the logger, its drop report and the statistics line
/// are compiled only then.
fn log_cfg(opts: &BuildOptions, board: &str, flash_kib: u32) {
    println!("cargo:rerun-if-env-changed=DEFMT_LOG");
    println!("cargo::rustc-check-cfg=cfg(log)");
    let env = std::env::var("DEFMT_LOG").ok();
    if opts
        .check_log(board, flash_kib, env.as_deref())
        .unwrap_or_else(|e| fail(e))
    {
        println!("cargo::rustc-cfg=log");
    }
}
