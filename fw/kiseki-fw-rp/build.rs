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
            "cargo::warning=PLACEHOLDER board {}: test image only, never flash it ({what})",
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
    // The image drives no motor, heater, fan, input or LED chain yet (the
    // SKR Pico's; docs/rp2040.md). An image built for a board that has
    // them would flash and silently ignore them: refused, whatever the
    // config uses.
    let undriven: Vec<String> = board
        .resources
        .iter()
        .filter(|r| {
            matches!(
                r.kind,
                ResourceKind::Stepper(_)
                    | ResourceKind::Heater(_)
                    | ResourceKind::PwmOutput(_)
                    | ResourceKind::Input(_)
                    | ResourceKind::Output(_)
                    | ResourceKind::Neopixel { .. }
            )
        })
        .map(|r| format!("{} `{}`", r.kind.node_type(), r.name))
        .collect();
    if !undriven.is_empty() {
        fail(format!(
            "board {}: kiseki-fw-rp does not drive motors, heaters, fans, inputs or LED chains yet; \
             an image would ignore {}. Not built (docs/rp2040.md); `cargo fw plan` shows the \
             options it will be built with.",
            board.id,
            undriven.join(", ")
        ));
    }
    // Options the config accepts for an RP2040 device that this image
    // does not implement yet: an image must not claim them (in its build
    // hash) and ignore them.
    for k in [
        OptionKey::StatusPin,
        OptionKey::SparePins,
        OptionKey::StepMirror,
    ] {
        if opts.get(k).is_some() {
            fail(format!(
                "`{}`: not built in kiseki-fw-rp yet (docs/rp2040.md)",
                k.file_name()
            ));
        }
    }
    // No SPI bus on the RP2040 image (no SPI driver, no accelerometer
    // driver: resonance measurement slice 7, only if decided): an image
    // must not claim (in its build hash) a bus it does not open.
    if opt(OptionKey::SpiBus).is_some_and(|v| v.trim() != "off") {
        fail(
            "`spi-bus`: the RP2040 image has no SPI bus (no SPI stepper driver; the \
             accelerometer is read by the STM32G0 and STM32F103 firmware only so far)",
        );
    }
    // No CAN on the RP2040: an image must not claim the bridge (in the
    // build hash) it cannot have.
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
    if mcu.app_offset() != 0 {
        fail(format!(
            "board {}: the RP2040 image starts at the beginning of flash (bootloader \"none\")",
            board.id
        ));
    }
    if !matches!(device.link.kind, LinkKind::Usb { .. }) {
        fail(format!(
            "board {}: link `{}` is not USB; kiseki-fw-rp has a USB link only",
            board.id, device.link.name
        ));
    }
    if let Some(v) = opt(OptionKey::UartBaud) {
        fail(format!(
            "uart-baud \"{v}\": link \"{}\" of board {} is not a UART link (only a UART link has a baud rate)",
            device.link.name, board.id
        ));
    }

    log_cfg(&opts, &board.id, mcu.window_kib());

    // Safe levels (`__pre_init` in ramimage.rs, the forcing in safe.rs):
    // driver enables and STEP inactive, heaters, PWM outputs and LED data
    // lines low, as two SIO masks.
    let safe = kiseki_fw_support::tables::rp2040_safe_words(&board)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));

    // memory.x
    let flash_len = mcu
        .flash_kib
        .checked_mul(1024)
        .and_then(|f| f.checked_sub(BOOT2_BYTES))
        .filter(|l| *l > 0)
        .unwrap_or_else(|| fail(format!("flash-kib {} does not fit", mcu.flash_kib)));
    let memory = format!(
        "MEMORY\n{{\n  BOOT2 : ORIGIN = {FLASH_ORIGIN:#010x}, LENGTH = {BOOT2_BYTES:#x}\n  \
         FLASH : ORIGIN = {:#010x}, LENGTH = {flash_len:#x}\n  \
         RAM   : ORIGIN = {RAM_ORIGIN:#010x}, LENGTH = {}K\n}}\n\n\
         SECTIONS {{\n  .boot2 ORIGIN(BOOT2) :\n  {{\n    KEEP(*(.boot2));\n  }} > BOOT2\n}} INSERT BEFORE .text;\n{}",
        FLASH_ORIGIN + BOOT2_BYTES,
        RAM_KIB,
        ram_image_sections()
    );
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
    let x = format!(
        "ASSERT(__sidata + (__edata - __sdata) - ORIGIN(BOOT2) <= {SIZE_BUDGET}, \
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
        "/// Safe levels (bit n = GPIOn): driven high (driver enables).\npub const SAFE_HIGH: u32 = {:#010x};\n/// Safe levels: driven low (STEP, heaters, PWM outputs, LED data).\npub const SAFE_LOW: u32 = {:#010x};",
        safe.high, safe.low
    );
    let _ = writeln!(
        rs,
        "/// Built from a board file that still holds placeholders (`--set allow-placeholder=1`).\npub const PLACEHOLDER: bool = {};",
        board.info.placeholder.is_some()
    );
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

    // Status LED: `Board::status_led()` (the `led` named STATUS, else the first).
    println!("cargo::rustc-check-cfg=cfg(status_led)");
    // The shared outbox (`kiseki-fw-stm32/src/outbox.rs`) has link-specific
    // parts: this crate's only link is USB.
    println!("cargo::rustc-check-cfg=cfg(link_usb)");
    println!("cargo::rustc-check-cfg=cfg(link_can)");
    println!("cargo::rustc-check-cfg=cfg(link_uart)");
    println!("cargo::rustc-cfg=link_usb");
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

    // Thermistors: the board's `thermistor`s in order, ADC channel i =
    // the i-th. The RP2040's ADC inputs AIN0..3 are GPIO26..29 (datasheet
    // section 4.9, "ADC and Temperature Sensor", CS.AINSEL 0..3).
    let therms: Vec<(String, u8)> = board
        .resources
        .iter()
        .filter_map(|r| match &r.kind {
            ResourceKind::Thermistor(t) => Some((r.name.clone(), t.pin.clone())),
            _ => None,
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
    std::fs::write(out.join("board.rs"), rs).unwrap_or_else(|e| fail(e.to_string()));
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
