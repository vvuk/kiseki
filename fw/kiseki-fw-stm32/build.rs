// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads the board definition file and generates `memory.x` and `board.rs`.
//!
//! Every option comes from the options file `cargo fw` writes
//! (`KISEKI_FW_BUILD_OPTIONS`); without one the build fails at once. The board
//! is its `board`: a board id (`btt-ebb36-v1.2`, the file
//! `configs/boards/<id>.board.kdl`) or a path (relative paths are taken
//! from the repository root). There is no default board.

use kiseki_board::Board;
use kiseki_board::build_options::{BuildOptions, OptionKey, SMALL_FLASH_KIB, extra_features};
use kiseki_board::build_target::{chip_features, feature_fits};
use kiseki_board::model::{Bootloader, LinkKind};
use kiseki_fw_support::chip::Family;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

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

fn main() {
    // Every option comes through `BuildOptions`, from the options file
    // `KISEKI_FW_BUILD_OPTIONS` names. First, so that a bare `cargo build` in
    // fw/ (no file) fails at once,
    // before anything else is read (user decision 2026-12-08).
    let opts = BuildOptions::from_process_env().unwrap_or_else(|e| fail(e.to_string()));
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let repo = manifest.join("../..");
    println!("cargo:rerun-if-changed=build.rs");
    for l in opts.rerun_lines() {
        println!("{l}");
    }
    let board_path = match opts.raw(OptionKey::Board) {
        Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
        // A bare board id.
        Some(p) if !p.contains('/') && !p.ends_with(".kdl") => {
            repo.join("configs/boards").join(format!("{p}.board.kdl"))
        }
        Some(p) => repo.join(p),
        None => {
            fail("the options file has no `board`: write it with `cargo fw build` (fw/README.md)")
        }
    };
    // Bases live next to the file; watch the whole directory.
    if let Some(dir) = board_path.parent() {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    let board = Board::load(&board_path).unwrap_or_else(|e| {
        fail(format!(
            "board file {} does not load:\n{e}",
            board_path.display()
        ))
    });
    if board.info.simulated {
        fail(format!(
            "board file {} is marked `simulated #true`: it describes no real hardware \
             (simulator only) and cannot be built as firmware",
            board_path.display()
        ));
    }
    // Device-instance choices (a firmware image is built for one instance).
    let opt = |k: OptionKey| opts.get(k).map(str::to_string);
    // `motors-only` is the RP2040 image's bench opt-in (docs/rp2040.md):
    // an STM32 image drives every output it has.
    if opt(OptionKey::MotorsOnly).is_some() {
        fail(
            "`motors-only`: an RP2040 bench option (kiseki-fw-rp); an STM32 image drives its heaters, fans and inputs",
        );
    }
    // The same choices `cargo fw`'s plan resolves (one function), so
    // both compute the same build hash.
    let choices = kiseki_board::build_options::device_choices(&opts).unwrap_or_else(|e| fail(e));
    let device = board
        .resolve(&choices)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    let mcu = &device.mcu;

    // Chip family (kiseki_fw_support::chip): the code in src/chip/<family>.rs.
    let Some(family) = Family::of_chip(&mcu.chip) else {
        fail(format!(
            "board {}: mcu \"{}\" is not a chip family this crate supports (STM32G0B1, STM32H723, STM32H743, STM32H750, STM32F103, STM32F407, STM32F446, STM32F429, GD32F425)",
            board.id, mcu.chip
        ))
    };
    // The CAN bridge (`can-bridge`, in the build hash): the chip-level
    // refusal first (STM32H723, STM32H743 and STM32H750); the board-level checks are with the link
    // below (kiseki_fw_support::chip::can_bridge_link).
    kiseki_fw_support::chip::can_bridge_refusal(&mcu.chip, opts.get(OptionKey::CanBridge))
        .unwrap_or_else(|e| fail(e));
    println!("cargo::rustc-check-cfg=cfg(chip_family, values(\"g0\", \"h7\", \"f1\", \"f4\"))");
    println!("cargo::rustc-cfg=chip_family=\"{}\"", family.name());
    // The H7 part (`chip/h7.rs` differs per part in a few places).
    println!("cargo::rustc-check-cfg=cfg(h7_part, values(\"h723\", \"h743\"))");
    let h7_part = kiseki_fw_support::chip::H7Part::of_chip(&mcu.chip);
    if let Some(part) = h7_part {
        println!("cargo::rustc-cfg=h7_part=\"{}\"", part.cfg());
    }
    // The F4 part (`chip/f4.rs`: the GD32F425 differs in a few places).
    println!("cargo::rustc-check-cfg=cfg(f4_part, values(\"stm32\", \"gd32f425\"))");
    if let Some(part) = kiseki_fw_support::chip::F4Part::of_chip(&mcu.chip) {
        println!("cargo::rustc-cfg=f4_part=\"{}\"", part.cfg());
    }
    // The target and the chip feature are fixed before this script runs:
    // check both (a mismatch only happens to a cargo run by hand).
    let target = std::env::var("TARGET").unwrap_or_default();
    if target != family.target() {
        fail(format!(
            "board {} has an {} ({} family) and builds for {}, not {target}.\n\
             Build it with `cargo fw build`: it picks the target and the chip feature",
            board.id,
            mcu.chip,
            family.name(),
            family.target(),
        ));
    }

    // Chip feature must agree with the board file.
    let chip_feats: Vec<&str> = chip_features("kiseki-fw-stm32").collect();
    let enabled: Vec<&str> = chip_feats
        .iter()
        .copied()
        .filter(|f| std::env::var_os(format!("CARGO_FEATURE_{}", f.to_uppercase())).is_some())
        .collect();
    let want = mcu.chip.to_lowercase();
    match enabled.as_slice() {
        [one] if *one == want => {}
        [one] if feature_fits(one, &want) => println!(
            "cargo::warning=building {} with the `{one}` chip feature (same die, larger package); `--features {want}` builds for the exact part",
            mcu.chip
        ),
        [] => fail(
            "no chip feature enabled: build it with `cargo fw build`, which picks the chip feature",
        ),
        _ => fail(format!(
            "chip feature mismatch: board {} has mcu \"{}\" but the enabled chip feature(s) are {:?}.\n\
             Build it with `cargo fw build`: it picks the chip feature{}.",
            board.id,
            mcu.chip,
            enabled,
            if chip_feats.contains(&want.as_str()) {
                ""
            } else {
                " (this crate has no such feature yet; add one)"
            }
        )),
    }

    check_opt_level(&opts, &board.id, mcu.flash_kib);
    log_cfg(&opts, &board.id, mcu.window_kib());

    // memory.x
    let offset = mcu.app_offset();
    // kiseki-board has checked the layout (kiseki_board::check_flash); stay
    // checked here anyway so a bad value can never wrap.
    let flash_len = mcu
        .window_end_kib()
        .checked_mul(1024)
        .and_then(|f| f.checked_sub(offset))
        .filter(|l| *l > 0)
        .unwrap_or_else(|| {
            fail(format!(
                "flash-kib {} / offset {offset:#x} do not fit",
                mcu.flash_kib
            ))
        });
    let Some((ram_origin, ram_kib)) = kiseki_fw_support::chip::ram(&mcu.chip) else {
        fail(format!(
            "no RAM size known for {} (add it to kiseki_fw_support::chip::ram)",
            mcu.chip
        ))
    };
    // Katapult reads its bootloader request from the last 8 bytes of RAM
    // (docs/katapult-interface.md). For a Katapult build those bytes become
    // their own region holding only `boot::KATAPULT_REQUEST_SLOT` (matched
    // by its symbol name, so no `#[link_section]` and no `unsafe`), and RAM
    // (and so the stack, at its top) ends below them. The ASSERTs fail the
    // link if the static is not placed exactly there.
    // Katapult's own RAM size may be smaller than the part's (its F103
    // build: 20 KiB on an F103xE's 64, the STM32F103RE; the F103xB's
    // 20 KiB is all of it); the slot is at the end of Katapult's
    // RAM. The image then puts `.data`/`.bss` above the slot and the stack
    // below it (ksk-151w): `_stack_start` (cortex-m-rt's initial SP, here
    // the slot address) and `_stack_end` (its lowest address, the start of
    // the SRAM) are set here, before link.x's PROVIDEs, and ASSERTs check
    // that nothing linked lands below the slot or on it
    // (kiseki_fw_support::boot::katapult_layout).
    let katapult = matches!(&mcu.bootloader, Bootloader::Kind { kind, .. } if kind == "katapult");
    let ram_len = ram_kib * 1024;
    // Whether the stack sits below the statics, at the bottom of a RAM with
    // nothing mapped under it (K-618): set by the split layout below, by
    // `stack_below_statics` for the chip, or by the DTCM stack (K-665).
    let mut stack_low = false;
    let (ram_origin, ram_len, bootreq) = if katapult {
        let kat_len =
            kiseki_fw_support::chip::katapult_ram_kib(&mcu.chip).unwrap_or(ram_kib) * 1024;
        let Some(k) = kiseki_fw_support::boot::katapult_layout(ram_origin, ram_len, kat_len) else {
            fail("RAM too small for the Katapult request slot")
        };
        let (origin, len, slot) = (k.ram_origin, k.ram_len, k.slot);
        let n = kiseki_fw_support::boot::KATAPULT_SLOT_BYTES;
        let stack = match k.stack {
            None => String::new(),
            Some((bottom, top)) => {
                stack_low = true;
                format!(
                    "/* The stack below the Katapult slot (ksk-151w): from the slot down to the start of the SRAM. */\n\
                 _stack_start = {top:#010x};\n\
                 _stack_end = {bottom:#010x};\n\
                 ASSERT(_stack_start == ADDR(.kiseki_bootreq), \"stack top not at the Katapult slot\");\n\
                 ASSERT(_stack_start - _stack_end == {:#x}, \"stack region not the RAM below the Katapult slot\");\n\
                 ASSERT(__sdata >= ADDR(.kiseki_bootreq) + {n} && __sbss >= ADDR(.kiseki_bootreq) + {n} && __suninit >= ADDR(.kiseki_bootreq) + {n}, \".data/.bss linked at or below the Katapult slot (they belong above it, the stack below)\");\n",
                    top - bottom
                )
            }
        };
        (
            origin,
            len,
            format!(
                "  BOOTREQ : ORIGIN = {slot:#010x}, LENGTH = {n} /* Katapult request slot */\n}}\n\
                 SECTIONS\n{{\n  .kiseki_bootreq {slot:#010x} (NOLOAD) : ALIGN(4)\n  {{\n    \
                 KEEP(*(.bss.*KATAPULT_REQUEST_SLOT*))\n  }} > BOOTREQ\n}}\n\
                 ASSERT(ADDR(.kiseki_bootreq) == {slot:#010x}, \"Katapult slot misplaced\");\n\
                 ASSERT(SIZEOF(.kiseki_bootreq) == {n}, \"KATAPULT_REQUEST_SLOT not placed in the Katapult slot\");\n{stack}"
            ),
        )
    } else {
        (ram_origin, ram_len, "}\n".to_string())
    };
    // The stack below the statics (K-618), on the chips
    // `kiseki_fw_support::chip::stack_below_statics` names (the STM32F103)
    // when the split layout has not already put it below the slot: a stack
    // overflow then runs off the bottom of the SRAM and faults instead of
    // writing over `.bss` and `.data` (on top of it as cortex-m-rt places
    // it). `.kiseki_stack`, inserted before link.x's `.data`, starts the
    // RAM region and is as large as the RAM the statics leave: its size is
    // the region's length less the statics' span (`__sdata` to
    // `__euninit`, the padding between them included), rounded down to the
    // largest alignment among `.data`, `.bss` and `.uninit` (at least 8, the
    // stack's), so the statics start exactly at its end and their padding
    // does not depend on where they start. The size refers forward to
    // symbols placed after it: lld re-runs its address assignment until
    // they stop changing (and fails the link if they do not); the ASSERTs
    // check the result. `_stack_start`/`_stack_end` are set before link.x's
    // PROVIDEs. `cfg(stack_below_statics)` selects the HardFault entry that
    // takes a fresh stack when the overflow left none (`panic.rs`).
    //
    // The stack's size has a floor, STACK_MIN_BYTES: the link fails when
    // the statics leave less, instead of an image that boots and then
    // faults on its first deep chain. 5 KiB: the deepest peaks measured
    // after K-615 (2026-12-10, crankyfrank toolhead with logging on, static
    // analysis, fw/README.md "Boot stack") are 4 280 bytes at boot and 4 200
    // in the steady state, the deepest HAL handler and SysTick with its
    // callees nested, each with its exception frame; 5 KiB keeps about 800
    // bytes over them. The floor is a link error instead of a fault at
    // run time, not a proof (K-97 measures the depth; fw/check-boot-stack.sh
    // checks each image's boot chain against its own stack). The tightest
    // image, the crankyfrank toolhead with logging on, has 5 616 bytes.
    const STACK_MIN_BYTES: u32 = 5 * 1024;
    // The DTCM (K-665, `kiseki_fw_support::chip::dtcm`: the STM32H7): the
    // stack and the motion interrupt's statics in a region of their own,
    // `DTCM` at 0x2000_0000, less the reserved top (the H750's second
    // Katapult slot), with `.data`, `.bss` (every DMA buffer, the task
    // pool) and the Katapult slot in the AXI SRAM as before.
    //
    // `.kiseki_dtcm_bss`, at the top, takes the `.bss` input sections of
    // `motion::MOTION`, `MOTION_CTX`, `SHARED` and `M_CORE` by symbol name (v0 and
    // legacy mangling; no `#[link_section]`, no `unsafe`), before link.x's
    // `.bss` sees them; an ASSERT per static fails the link if one is not
    // there (renamed, or not zero-initialised: `.data`). Nothing else can
    // land in the DTCM, so no DMA buffer can, as long as none is inside
    // those four (fw/README.md "H7 memory"; `fw/check-h7-ram.sh` checks
    // the image). `.kiseki_dtcm_stack` fills the region below them (the
    // forward reference to the statics' span is resolved by lld's
    // repeated address assignment, as for the F103's `.kiseki_stack`).
    //
    // The stack starts at the bottom of the DTCM, so an overflow leaves it
    // into the 896 KiB reserved below 0x2000_0000 and faults on its first
    // access there (a bus error, whatever the frame size: no frame check
    // needed), never reaching the statics above it;
    // `cfg(stack_below_statics)` selects the HardFault entry that takes a
    // fresh stack (`panic.rs`). `__kiseki_dtcm_start`/`_end` bound what
    // `__pre_init` (`chip/h7.rs`) clears with whole-word stores before
    // anything runs: the whole region, the stack and the statics (which
    // that makes their zero initialisation), so that no ECC word is read
    // before it was written (`chip::dtcm`).
    let dtcm = kiseki_fw_support::chip::dtcm(&mcu.chip);
    let dtcm_region = match dtcm {
        Some((origin, kib)) => {
            let len = (kib * 1024)
                .checked_sub(kiseki_fw_support::chip::DTCM_TOP_RESERVED)
                .unwrap_or_else(|| fail("DTCM smaller than its reserved top"));
            format!(
                "  DTCM  : ORIGIN = {origin:#010x}, LENGTH = {len:#x} /* the stack and the motion statics (K-665); the last {} bytes are not linked: the H750's DTCM Katapult slot */\n",
                kiseki_fw_support::chip::DTCM_TOP_RESERVED
            )
        }
        None => String::new(),
    };
    let stack_x = if dtcm.is_some() {
        if stack_low {
            fail("the DTCM stack and the split Katapult layout both place the stack");
        }
        stack_low = true;
        // One input pattern per static: the v0 symbol ends with the name,
        // the legacy one continues with `17h<hash>E`.
        let pat_in = |module: &str, name: &str| {
            let n = format!(
                "15kiseki_fw_stm32{}{module}{}{name}",
                module.len(),
                name.len()
            );
            format!("*(.bss.*{n} .bss.*{n}17h*)")
        };
        let pat = |name: &str| pat_in("motion", name);
        // A ring static LLVM splits by field (`PLAY_STATS.0`: outside the
        // bench only the busy word is used) keeps its name with a suffix.
        let pat_split = |module: &str, name: &str| {
            let n = format!(
                "15kiseki_fw_stm32{}{module}{}{name}",
                module.len(),
                name.len()
            );
            format!("*(.bss.*{n} .bss.*{n}.* .bss.*{n}17h*)")
        };
        // precise-ring (docs/proposals/h7-precise-ring-proposal.md section 4): the
        // event ring, the player's state and its statistics beside the
        // motion statics (single-cycle, CPU only), an ASSERT each.
        let (ring, ring_asserts) = if opt(OptionKey::StepOutput).as_deref() == Some("precise-ring")
        {
            (
                format!(
                    "{}\n    __kiseki_dtcm_ring = .;\n    {}\n    __kiseki_dtcm_ring_player = .;\n    \
                         {}\n    __kiseki_dtcm_ring_stats = .;\n    ",
                    pat_split("precise_ring", "RING"),
                    pat_split("precise_ring", "PLAYER"),
                    pat_split("precise_ring", "PLAY_STATS"),
                ),
                "ASSERT(__kiseki_dtcm_ring > __kiseki_dtcm_m_core, \"precise_ring::RING not in the DTCM (renamed, or not .bss?)\");\n\
                     ASSERT(__kiseki_dtcm_ring_player > __kiseki_dtcm_ring, \"precise_ring::PLAYER not in the DTCM (renamed, or not .bss?)\");\n\
                     ASSERT(__kiseki_dtcm_ring_stats > __kiseki_dtcm_ring_player, \"precise_ring::PLAY_STATS not in the DTCM (renamed, or not .bss?)\");\n",
            )
        } else {
            (String::new(), "")
        };
        format!(
            "/* The stack and the motion statics in the DTCM (K-665). */\n\
             SECTIONS\n{{\n  .kiseki_dtcm_stack (NOLOAD) : ALIGN(8)\n  {{\n    \
             . += (LENGTH(DTCM) - (__kiseki_dtcm_statics_end - __kiseki_dtcm_statics)) & ~7;\n  \
             }} > DTCM\n  .kiseki_dtcm_bss (NOLOAD) : ALIGN(8)\n  {{\n    \
             __kiseki_dtcm_statics = .;\n    {}\n    __kiseki_dtcm_motion = .;\n    \
             {}\n    __kiseki_dtcm_motion_ctx = .;\n    {}\n    __kiseki_dtcm_shared = .;\n    \
             {}\n    __kiseki_dtcm_m_core = .;\n    {ring}. = ALIGN(8);\n    __kiseki_dtcm_statics_end = .;\n  }} > DTCM\n}}\n\
             _stack_end = ADDR(.kiseki_dtcm_stack);\n\
             _stack_start = ADDR(.kiseki_dtcm_bss);\n\
             __kiseki_dtcm_start = ORIGIN(DTCM);\n\
             __kiseki_dtcm_end = ORIGIN(DTCM) + LENGTH(DTCM);\n\
             ASSERT(__kiseki_dtcm_motion > __kiseki_dtcm_statics, \"motion::MOTION not in the DTCM (renamed, or not .bss?)\");\n\
             ASSERT(__kiseki_dtcm_motion_ctx > __kiseki_dtcm_motion, \"motion::MOTION_CTX not in the DTCM (renamed, or not .bss?)\");\n\
             ASSERT(__kiseki_dtcm_shared > __kiseki_dtcm_motion_ctx, \"motion::SHARED not in the DTCM (renamed, or not .bss?)\");\n\
             ASSERT(__kiseki_dtcm_m_core > __kiseki_dtcm_shared, \"motion::M_CORE not in the DTCM (renamed, or not .bss?)\");\n\
             ASSERT(ALIGNOF(.kiseki_dtcm_bss) <= 8, \"a DTCM static aligned to more than 8 bytes\");\n\
             ASSERT(_stack_end == ORIGIN(DTCM), \"stack not at the start of the DTCM\");\n\
             ASSERT(_stack_start == ADDR(.kiseki_dtcm_stack) + SIZEOF(.kiseki_dtcm_stack), \"DTCM statics not right above the stack\");\n\
             ASSERT(_stack_start % 8 == 0, \"stack top not 8-byte aligned\");\n\
             ASSERT(__kiseki_dtcm_statics_end <= ORIGIN(DTCM) + LENGTH(DTCM), \"DTCM statics past the end of the DTCM region\");\n\
             ASSERT(__kiseki_dtcm_start % 8 == 0 && __kiseki_dtcm_end % 8 == 0, \"DTCM clear range not 8-byte aligned\");\n\
             ASSERT(_stack_start - _stack_end >= {STACK_MIN_BYTES}, \"DTCM stack smaller than {STACK_MIN_BYTES} bytes (STACK_MIN_BYTES, build.rs)\");\n{ring_asserts}",
            pat("MOTION"),
            pat("MOTION_CTX"),
            pat("SHARED"),
            pat("M_CORE"),
        )
    } else if !stack_low && kiseki_fw_support::chip::stack_below_statics(&mcu.chip) {
        stack_low = true;
        let slot = if katapult {
            "ASSERT(__euninit <= ADDR(.kiseki_bootreq), \"statics reach into the Katapult slot\");\n"
        } else {
            ""
        };
        // A precise-ring image carries the event ring and the merger
        // (about 5 KiB on the F103): the refusal says so (an F103 toolhead
        // with its probe and accelerometer has no room for it).
        let why = if opt(OptionKey::StepOutput).as_deref() == Some("precise-ring") {
            ": step-output precise-ring (its event ring and merger) does not fit the RAM of this image; build it with burst"
        } else {
            ": the statics grew"
        };
        format!(
            "/* The stack at the bottom of RAM, below the statics (K-618). */\n\
             SECTIONS\n{{\n  .kiseki_stack (NOLOAD) : ALIGN(8)\n  {{\n    \
             . += (LENGTH(RAM) - (__euninit - __sdata)) & ~(__kiseki_statics_align - 1);\n  \
             }} > RAM\n}}\n\
             INSERT BEFORE .data;\n\
             __kiseki_statics_align = MAX(8, MAX(ALIGNOF(.data), MAX(ALIGNOF(.bss), ALIGNOF(.uninit))));\n\
             _stack_end = ADDR(.kiseki_stack);\n\
             _stack_start = ADDR(.kiseki_stack) + SIZEOF(.kiseki_stack);\n\
             ASSERT(_stack_end == ORIGIN(RAM), \"stack not at the start of RAM\");\n\
             ASSERT(_stack_start % 8 == 0, \"stack top not 8-byte aligned\");\n\
             ASSERT(__sdata == _stack_start && __sbss >= _stack_start && __suninit >= _stack_start, \".data/.bss/.uninit not above the stack\");\n\
             ASSERT(__euninit <= ORIGIN(RAM) + LENGTH(RAM), \"statics past the end of RAM\");\n\
             ASSERT(SIZEOF(.kiseki_stack) >= {STACK_MIN_BYTES}, \"stack below the statics smaller than {STACK_MIN_BYTES} bytes (STACK_MIN_BYTES, build.rs){why}\");\n{slot}"
        )
    } else {
        String::new()
    };
    println!("cargo::rustc-check-cfg=cfg(stack_below_statics)");
    if stack_low {
        println!("cargo::rustc-cfg=stack_below_statics");
    }
    // `tick-in-ram` (board build option, DECIDED 2026-11-29, default on for
    // the G0): the motion tick's code runs from SRAM. Its output section
    // goes before link.x's `.text` (`INSERT BEFORE .text`, so its patterns
    // win), VMA at the start of RAM, load image in FLASH right after the
    // vector table (`_stext` moved past it); `ramtext.rs` copies and
    // verifies it before the tick starts. Matched by section name: no
    // `#[link_section]`, fw-core untouched.
    let ram_tick = match opt(OptionKey::TickInRam).as_deref() {
        Some("on") => true,
        Some("off") => false,
        Some(v) => fail(format!("tick-in-ram \"{v}\": expected `on` or `off`")),
        None => mcu.tick_in_ram.unwrap_or(matches!(family, Family::G0)),
    };
    if ram_tick && !matches!(family, Family::G0) {
        fail(format!(
            "board {}: tick-in-ram is implemented for the STM32G0 only ({} family: not measured, \
             OPEN in docs/decisions.md); set `firmware {{ tick-in-ram #false }}`",
            board.id,
            family.name()
        ));
    }
    if ram_tick && stack_low {
        // Both want the start of RAM (`ramtext_sections` asserts its code
        // there); not combined yet (K-618).
        fail(format!(
            "board {}: tick-in-ram and the stack below the statics both take the start of RAM",
            board.id
        ));
    }
    println!("cargo::rustc-check-cfg=cfg(tick_in_ram)");
    if ram_tick {
        println!("cargo::rustc-cfg=tick_in_ram");
    }
    // Step output (bean ksk-3kkc): `burst`
    // (default: every sample's steps as one burst in the motion tick),
    // `precise-ring` (every family:
    // the motion tick merges every motor's steps into a ring of BSRR
    // writes a minimal TIM2 compare interrupt plays, `precise_ring.rs`,
    // K-736, docs/proposals/h7-precise-ring-proposal.md, K-764, and
    // docs/proposals/step-output-consolidation-proposal.md section 3,
    // K-1235, and section 3.4 on the F103, K-1236; motion tick 5 kHz on
    // the G0 and F103, 10 kHz on the H7 and F4) or
    // `precise-dma` (H7 only: timer-paced DMA playback of per-port rings,
    // `precise_dma.rs`; motion tick
    // 20 kHz).
    let step_output = opt(OptionKey::StepOutput);
    let (precise_ring, precise_dma) = match step_output.as_deref() {
        None | Some("burst") => (false, false),
        Some("precise-ring") => (true, false),
        Some("precise-dma") => (false, true),
        Some("precise-interrupt") => fail(
            "step-output \"precise-interrupt\" is removed; use step-output \"precise-ring\" (or \"burst\")"
                .to_string(),
        ),
        Some(v) => fail(format!(
            "step-output \"{v}\": expected `burst`, `precise-ring` or `precise-dma`"
        )),
    };
    if precise_dma && family != Family::H7 {
        fail(format!(
            "board {}: step-output \"precise-dma\" is built for the STM32H7 only ({} family{}); build without it",
            board.id,
            family.name(),
            if family == Family::G0 {
                ": its DMA cannot reach the GPIO ports, RM0444 Rev 6 pp. 58-59; use step-output \"precise-ring\""
            } else {
                ""
            }
        ));
    }
    println!("cargo::rustc-check-cfg=cfg(step_precise_ring)");
    println!("cargo::rustc-check-cfg=cfg(step_precise_dma)");
    println!("cargo::rustc-check-cfg=cfg(step_precise)");
    if precise_ring || precise_dma {
        println!("cargo::rustc-cfg=step_precise");
    }
    if precise_dma {
        println!("cargo::rustc-cfg=step_precise_dma");
    }
    if precise_ring {
        println!("cargo::rustc-cfg=step_precise_ring");
    }
    // (The H7 and F4 have no tick-in-ram: their code runs from flash,
    // through the I-cache on the H7, docs/proposals/h7-precise-ring-proposal.md
    // decision 3, and as the F4's burst image does.)
    if precise_ring && !ram_tick && family == Family::G0 {
        println!(
            "cargo::warning=step-output \"precise-ring\" without tick-in-ram: the step event interrupt runs from flash (wait states; not the measured configuration)"
        );
    }
    // memory.x is written below, once the motor table is known: the
    // `tick-in-ram` section list depends on whether any motor is driven.
    let memory_x = format!(
        "/* Generated by build.rs from {} */\n\
         MEMORY\n{{\n  FLASH : ORIGIN = {:#010x}, LENGTH = {flash_len:#x} /* writable flash end {} KiB - {offset:#x} bootloader */\n  \
         RAM   : ORIGIN = {ram_origin:#010x}, LENGTH = {ram_len:#x}\n{dtcm_region}{bootreq}",
        board.id,
        0x0800_0000u32 + offset,
        mcu.window_end_kib(),
    );
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");
    println!("cargo:rustc-link-arg-bins=-Tsize_budget.x");

    // Clock: the PLL settings are firmware policy per chip family, not
    // board data. G0: 64 MHz SYSCLK from a 4 MHz PLL input (VCO 128 MHz,
    // R /2). H7: 400 MHz from PLL1 (kiseki_fw_support::clock::h7_pll1).
    // F1: 72 MHz from the crystal times PLLMUL (PLL_M 1, PLL_N the
    // multiplier 2..=16; chip/f1.rs).
    let (pll_m, pll_n) = match family {
        Family::G0 => {
            let src_hz = mcu.hse_hz.unwrap_or(16_000_000);
            let pll_m = src_hz / 4_000_000;
            if !src_hz.is_multiple_of(4_000_000) || !(1..=8).contains(&pll_m) {
                fail(format!(
                    "clock source {src_hz} Hz is not supported yet (need a multiple of 4 MHz, 4..=32 MHz)"
                ));
            }
            (pll_m, 32)
        }
        Family::H7 => {
            let src_hz = mcu.hse_hz.unwrap_or(64_000_000);
            let Some(p) = kiseki_fw_support::clock::h7_pll1(src_hz) else {
                fail(format!(
                    "clock source {src_hz} Hz: no exact PLL1 setting for {} Hz SYSCLK",
                    kiseki_fw_support::clock::H7_SYSCLK_HZ
                ))
            };
            (u32::from(p.m), u32::from(p.n))
        }
        Family::F1 => {
            // The F103's PLL takes HSE (or HSE / 2) times 2..=16 and its
            // fallback tree (HSI / 2 x 16 = 64 MHz) cannot make 72 MHz, so
            // the image needs a crystal that 72 MHz is a whole multiple of
            // (RM0008 Rev 21, section 7.2 "Clocks", Figure 8, p. 93).
            let Some(src_hz) = mcu.hse_hz else {
                fail(format!(
                    "board {}: an STM32F103 image needs a crystal (`hse-hz`): its 72 MHz tree is built from it",
                    board.id
                ))
            };
            let mul = 72_000_000 / src_hz;
            if !72_000_000u32.is_multiple_of(src_hz) || !(2..=16).contains(&mul) {
                fail(format!(
                    "board {}: crystal {src_hz} Hz: 72 MHz is not 2..=16 times it (8 MHz: x9)",
                    board.id
                ));
            }
            (1, mul)
        }
        Family::F4 => {
            // 144 MHz from the crystal: / M to the 2 MHz PLL input, x 144 =
            // 288 MHz VCO, / 2 (P) = 144 MHz, / 6 (Q) = 48 MHz for USB
            // (chip/f4.rs). The USB clock needs the crystal (no HSI48), so
            // an F4 image needs one too.
            let Some(src_hz) = mcu.hse_hz else {
                fail(format!(
                    "board {}: an STM32F4 image needs a crystal (`hse-hz`): its USB clock and 144 MHz tree are built from it",
                    board.id
                ))
            };
            let m = src_hz / 2_000_000;
            if !src_hz.is_multiple_of(2_000_000) || !(2..=13).contains(&m) {
                fail(format!(
                    "board {}: crystal {src_hz} Hz: not a multiple of 2 MHz in 4..=26 MHz (the F4 tree divides it to a 2 MHz PLL input)",
                    board.id
                ));
            }
            (m, 144)
        }
    };

    // Status LED.
    // `status-pin` overrides the board's `led` too: on the EBB36 the
    // LED is on SWDIO (PA13), so a build that keeps SWD and RTT usable moves
    // the blink to a free pin.
    let status_env = opt(OptionKey::StatusPin);
    // A board with neither has no status LED: the image drives no pin.
    let led: Option<(String, bool, String, bool)> = match (board.status_led(), status_env) {
        (_, Some(p)) => {
            // Same on-board check as the spare pins: never a heater,
            // PWM output, output, stepper, bus, link or SWD pin.
            let s = kiseki_fw_support::tables::status_pin(&device, &p)
                .unwrap_or_else(|e| fail(format!("`status-pin`: board {}: {e}", board.id)));
            Some((s.pin, false, "`status-pin`".to_string(), false))
        }
        (Some((r, o)), None) => Some((
            o.pin.to_string(),
            o.active_low,
            format!("led \"{}\"", r.name),
            o.steady,
        )),
        (None, None) => None,
    };
    // Pins the LED takes (none without one).
    let led_pin: Option<String> = led.as_ref().map(|l| l.0.clone());
    // A board LED on an SWD pin (EBB36: PA13 = SWDIO) takes SWD and RTT
    // away once the firmware runs: say so in every such build.
    if let Some(swd) = &device.mcu.swd
        && let Some(led_pin) = &led_pin
        && (*led_pin == swd.swdio.to_string() || *led_pin == swd.swclk.to_string())
    {
        println!(
            "cargo::warning=status LED on {led_pin}, an SWD pin: no SWD/RTT while this image runs (flash under reset); status-pin \"<free pin>\" keeps the debug port usable"
        );
    }

    let mut rs = String::new();
    let _ = writeln!(
        rs,
        "// Generated by build.rs from {}.",
        board_path.display()
    );
    let _ = writeln!(
        rs,
        "/// Board id (file stem).\npub const BOARD_ID: &str = {:?};",
        board.id
    );
    let _ = writeln!(
        rs,
        "/// Optimisation level of the firmware crate (Cargo profile).\npub const OPT_LEVEL: &str = {:?};",
        std::env::var("OPT_LEVEL").unwrap_or_default()
    );
    // Device id override (otherwise derived from the MCU UID at run time),
    // or its prefix with the chip suffix appended at run time.
    let (device_id, chip_suffix) = match kiseki_board::build_options::device_id_spec(&opts) {
        Ok(Some((id, s))) => (Some(id), s),
        Ok(None) => (None, false),
        Err(e) => fail(e),
    };
    // CAN bit rate (CAN links; reported in every image). Default 1 Mbit/s
    // (DECIDED 2026-11-27); the bit timing is derived below and a rate the
    // FDCAN clock cannot hit exactly fails the build.
    let can_bitrate: u32 = opt(OptionKey::CanBitrate)
        .map(|v| {
            v.parse()
                .ok()
                .filter(|b| (10_000..=1_000_000).contains(b))
                .unwrap_or_else(|| fail(format!("can-bitrate \"{v}\": a bit rate 10000..=1000000")))
        })
        .unwrap_or(1_000_000);
    let _ = writeln!(
        rs,
        "/// CAN bit rate (`can-bitrate`, default 1 Mbit/s); used by CAN links.\n#[allow(dead_code)]\npub const CAN_BITRATE: u32 = {can_bitrate};"
    );
    let _ = writeln!(
        rs,
        "/// Device id set at build time (`device-id`); `None`: derived\n/// from the MCU UID.\npub const DEVICE_ID_OVERRIDE: Option<&str> = {device_id:?};"
    );
    let _ = writeln!(
        rs,
        "/// `device-id-suffix \"chip\"`: `DEVICE_ID_OVERRIDE` is a prefix and the\n/// id is `<prefix>-xxxx` from the chip's UID hash.\npub const DEVICE_ID_CHIP_SUFFIX: bool = {chip_suffix};"
    );
    let _ = writeln!(
        rs,
        "/// Device build hash, reported in identify: the must-match word (CPU, flash size or boot2, bootloader offset, board-name hash, link kind; `kiseki_board::build_word`) in the upper half, the config hash (board hash + chosen link name + the firmware-shaping options + the cargo features beyond the chip's + a term per bench option that changes the image: `BuildOptions::image_build_hash`) in the lower.\npub const BOARD_HASH: u64 = {:#018x};",
        {
            // The base (board and link) with the firmware-shaping options
            // and the cargo features other than the chip's (`watchdog-test`,
            // `bench-stream`, ...) folded in, then the bench terms
            // (`test-pwm-outputs`, `steps-per-tick-limit`, `boot-marker`, ...): such
            // an image is not the config's. The function `cargo fw`
            // computes the hash it expects with.
            // `log` resolved when not set (review finding 1): the hash says
            // whether the image logs on every build path.
            let features = extra_features(std::env::vars(), &chip_feats);
            opts.with_resolved_log(mcu.window_kib())
                .unwrap_or_else(|e| fail(e))
                .image_build_hash(device.build_hash(), &features)
        }
    );
    let _ = writeln!(
        rs,
        "/// MCU named in the board file.\npub const CHIP: &str = {:?};",
        mcu.chip
    );
    let _ = writeln!(
        rs,
        "/// External crystal, if any.\npub const HSE_HZ: Option<u32> = {:?};",
        mcu.hse_hz
    );
    let _ = writeln!(
        rs,
        "/// PLL input divider (M) and multiplier (N), per chip family.\n#[allow(dead_code)]\npub const PLL_M: u8 = {pll_m};\n#[allow(dead_code)]\npub const PLL_N: u16 = {pll_n};"
    );
    let _ = writeln!(
        rs,
        "/// Application start in flash.\npub const APP_ORIGIN: u32 = {:#010x};",
        0x0800_0000u32 + offset
    );
    let boot = match &mcu.bootloader {
        Bootloader::None => "none".to_string(),
        Bootloader::Kind { kind, .. } => kind.clone(),
    };
    let _ = writeln!(
        rs,
        "/// Chosen host link.\npub const LINK: &str = {:?};",
        device.link.name
    );
    let _ = writeln!(
        rs,
        "/// Bootloader kind.\npub const BOOTLOADER: &str = {boot:?};"
    );
    let _ = writeln!(
        rs,
        "/// The 1200-baud touch reboots into Katapult (bootloader kind `katapult`).\npub const KATAPULT: bool = {katapult};"
    );
    let kind = match boot.as_str() {
        "none" => "None",
        "sd-card" => "SdCard",
        "katapult" => "Katapult",
        _ => "Other",
    };
    let _ = writeln!(
        rs,
        "/// Bootloader kind as reported on the wire.\npub const BOOTLOADER_KIND: kiseki_proto::BootloaderKind = kiseki_proto::BootloaderKind::{kind};"
    );
    // Independent watchdog (IWDG): on in every image, whatever the
    // bootloader (user decision 2026-12-03; docs/decisions.md). The reset
    // into Katapult stops it on the SKR Mini E3 V3.0 (hardware test #45);
    // other boards are not measured. `watchdog "off"` opts out (bench).
    let watchdog = match opt(OptionKey::Watchdog).as_deref() {
        None | Some("on") => true,
        Some("off") => false,
        Some(v) => fail(format!("watchdog \"{v}\": expected `on` or `off`")),
    };
    if !watchdog {
        println!(
            "cargo::warning=build without the IWDG (watchdog \"off\"): hangs are not reset and the image refuses to heat unless built with heat-without-watchdog \"1\"."
        );
    }
    let _ = writeln!(
        rs,
        "/// Start the independent watchdog (`watchdog`).\npub const WATCHDOG: bool = {watchdog};"
    );
    // Heating without the IWDG: refused by fw-core unless this user
    // override is set (docs/thermal.md, "No watchdog, no heating").
    let heat_unguarded = match opt(OptionKey::HeatWithoutWatchdog).as_deref() {
        None | Some("0") => false,
        Some("1") => true,
        Some(v) => fail(format!("heat-without-watchdog \"{v}\": expected 1 or 0")),
    };
    if heat_unguarded && !watchdog {
        println!(
            "cargo::warning=heat-without-watchdog \"1\" without the IWDG: this image HEATS WITHOUT A WATCHDOG. A dead motion interrupt is covered only by the supervisor task, a full hang (HardFault aside) by nothing. The printer config must say `heat-without-watchdog #true` for this device. Never leave it unattended."
        );
    }
    let _ = writeln!(
        rs,
        "/// Heat even without a watchdog (`heat-without-watchdog`, user override).\npub const HEAT_WITHOUT_WATCHDOG: bool = {heat_unguarded};"
    );
    // Link pins and the link cfg (`link_usb` / `link_can`).
    println!("cargo::rustc-check-cfg=cfg(link_usb)");
    println!("cargo::rustc-check-cfg=cfg(link_can)");
    println!("cargo::rustc-check-cfg=cfg(link_uart)");
    // The CAN controller: FDCAN (G0) unless `can_bxcan` (F1, F4).
    println!("cargo::rustc-check-cfg=cfg(can_bxcan)");
    // `uart-baud` belongs to a UART link: refused on any other (the
    // printer config sets it only for one).
    if !matches!(device.link.kind, LinkKind::Uart(_))
        && let Some(v) = opt(OptionKey::UartBaud)
    {
        fail(format!(
            "uart-baud \"{v}\": link \"{}\" of board {} is not a UART link (only a UART link has a baud rate)",
            device.link.name, board.id
        ));
    }
    match &device.link.kind {
        LinkKind::Usb { dp, dm } => {
            // F1: USB beside a CAN bridge shares the packet SRAM (refused
            // above by `can_bridge_refusal`; said again here with the link).
            if let Some(why) = kiseki_board::build_target::usb_can_refusal(
                &mcu.chip,
                true,
                opts.get(OptionKey::CanBridge).is_some(),
            ) {
                fail(format!(
                    "link \"{}\" of board {}: {why}",
                    device.link.name, board.id
                ));
            }
            println!("cargo::rustc-cfg=link_usb");
            let Some(periph) = kiseki_fw_support::chip::usb_periph(&mcu.chip) else {
                fail(format!(
                    "board {}: no USB peripheral known for {}",
                    board.id, mcu.chip
                ))
            };
            let _ = writeln!(
                rs,
                "/// Takes the USB peripheral and the D+ and D- pins out of the peripherals.\nmacro_rules! usb_parts {{ ($p:ident) => {{ ($p.{periph}, $p.{dp}, $p.{dm}) }}; }}\npub(crate) use usb_parts;"
            );
        }
        LinkKind::Can { periph, rx, tx } if matches!(family, Family::F1 | Family::F4) => {
            println!("cargo::rustc-cfg=link_can");
            println!("cargo::rustc-cfg=can_bxcan");
            use kiseki_fw_support::{f4_clock, tables};
            // bxCAN clock: APB1. F1: 36 MHz on the 72 MHz tree, 32 MHz on
            // the crystal-free fallback tree (chip/f1.rs); F4: 36 MHz on
            // both (chip/f4.rs). Both timings are built; the fallback one
            // is used after a failed crystal check.
            let (irqs, wants, clock, fb_clock) = if family == Family::F4 {
                let irqs = tables::stm32f4_bxcan_irqs(&mcu.chip, periph);
                (
                    irqs,
                    "CAN1 of an STM32F4",
                    f4_clock::APB1_HZ,
                    f4_clock::APB1_HZ,
                )
            } else {
                let irqs = tables::stm32f1_bxcan_irqs(periph);
                (irqs, "CAN", 36_000_000, 32_000_000)
            };
            let Some(irqs) = irqs else {
                fail(format!(
                    "link \"{}\" of board {}: {periph} on {} is not a bxCAN this build supports ({wants})",
                    device.link.name, board.id, mcu.chip
                ))
            };
            let timing = |clock: u32| {
                kiseki_fw_support::can_timing::nominal_bxcan(clock, can_bitrate).unwrap_or_else(|e| {
                    fail(format!(
                        "can-bitrate \"{can_bitrate}\": {e:?}: no bxCAN bit timing with {} to {} quanta per bit hits it exactly from the {clock} Hz APB1 clock (try 1000000, 800000, 500000, 250000 or 125000)",
                        kiseki_fw_support::can_timing::MIN_QUANTA,
                        kiseki_fw_support::can_timing::MAX_QUANTA
                    ))
                })
            };
            let (t, f) = (timing(clock), timing(fb_clock));
            let [tx_irq, rx0, rx1, sce] = irqs;
            let _ = writeln!(
                rs,
                "/// bxCAN instance of the CAN link.\npub const CAN_PERIPH: &str = {periph:?};\n\
                 /// The CAN link's registers (filters, TSR, RFxR, ESR).\npub const CAN_REGS: embassy_stm32::pac::can::Can = embassy_stm32::pac::{periph};\n\
                 /// Takes the CAN peripheral, RX and TX pins.\nmacro_rules! can_parts {{ ($p:ident) => {{ ($p.{periph}, $p.{rx}, $p.{tx}) }}; }}\npub(crate) use can_parts;\n\
                 embassy_stm32::bind_interrupts!(pub struct CanIrqs {{ {tx_irq} => embassy_stm32::can::TxInterruptHandler<embassy_stm32::peripherals::{periph}>; {rx0} => crate::can_link::FovrLatch<0>, embassy_stm32::can::Rx0InterruptHandler<embassy_stm32::peripherals::{periph}>; {rx1} => crate::can_link::FovrLatch<1>, embassy_stm32::can::Rx1InterruptHandler<embassy_stm32::peripherals::{periph}>; {sce} => embassy_stm32::can::SceInterruptHandler<embassy_stm32::peripherals::{periph}>; }});\n\
                 /// The bxCAN's interrupt lines (TX, RX0, RX1, SCE).\npub const CAN_IRQS: [embassy_stm32::interrupt::Interrupt; 4] = [embassy_stm32::interrupt::Interrupt::{tx_irq}, embassy_stm32::interrupt::Interrupt::{rx0}, embassy_stm32::interrupt::Interrupt::{rx1}, embassy_stm32::interrupt::Interrupt::{sce}];\n\
                 /// bxCAN clock (APB1).\npub const CAN_CLOCK_HZ: u32 = {clock};\n\
                 /// Nominal bit timing (kiseki_fw_support::can_timing::nominal_bxcan): prescaler, TSEG1, TSEG2, SJW in quanta.\npub const CAN_TIMING: (u16, u16, u16, u16) = ({}, {}, {}, {});\n\
                 /// Sample point (per mille) and oscillator tolerance (ppm) of [`CAN_TIMING`].\npub const CAN_SAMPLE_PERMILLE: u32 = {};\npub const CAN_TOLERANCE_PPM: u32 = {};\n\
                 /// APB1 clock of the crystal-free fallback tree and the timing used there.\npub const CAN_FALLBACK_CLOCK_HZ: u32 = {fb_clock};\npub const CAN_TIMING_FALLBACK: (u16, u16, u16, u16) = ({}, {}, {}, {});",
                t.prescaler,
                t.seg1,
                t.seg2,
                t.sjw,
                t.sample_point_permille(),
                t.tolerance_ppm(),
                f.prescaler,
                f.seg1,
                f.seg2,
                f.sjw,
            );
        }
        LinkKind::Can { periph, rx, tx } => {
            if family != Family::G0 {
                fail(format!(
                    "link \"{}\" of board {}: the CAN link is built for the STM32G0, STM32F103 and STM32F4 only so far (FDCAN on {}: K-74); build it with `link \"usb\"`",
                    device.link.name, board.id, mcu.chip
                ));
            }
            println!("cargo::rustc-cfg=link_can");
            let Some((it0, it1)) = kiseki_fw_support::tables::stm32g0_fdcan_irqs(periph) else {
                fail(format!(
                    "link \"{}\" of board {}: {periph} is not an FDCAN this build supports",
                    device.link.name, board.id
                ))
            };
            // FDCAN kernel clock: the crystal (CCIPR2.FDCANSEL = HSE), so the
            // bit rate is exactly as accurate as the crystal and independent
            // of the PLL settings.
            let Some(kernel_hz) = mcu.hse_hz else {
                fail(format!(
                    "board {}: a CAN link needs a crystal (`hse-hz`) as the FDCAN clock",
                    board.id
                ))
            };
            let t = kiseki_fw_support::can_timing::nominal(kernel_hz, can_bitrate)
                .unwrap_or_else(|e| {
                    fail(format!(
                        "can-bitrate \"{can_bitrate}\": {e:?}: no bit timing with {} to {} quanta per bit hits it exactly from the {kernel_hz} Hz FDCAN clock (try 1000000, 500000, 250000 or 125000)",
                        kiseki_fw_support::can_timing::MIN_QUANTA,
                        kiseki_fw_support::can_timing::MAX_QUANTA
                    ))
                });
            let _ = writeln!(
                rs,
                "/// FDCAN instance of the CAN link.\npub const CAN_PERIPH: &str = {periph:?};\n\
                 /// The CAN link's registers (TXBRP/TXBCR/PSR/IR, read and cancel only).\npub const CAN_REGS: embassy_stm32::pac::can::Fdcan = embassy_stm32::pac::{periph};\n\
                 /// Takes the CAN peripheral, RX and TX pins.\nmacro_rules! can_parts {{ ($p:ident) => {{ ($p.{periph}, $p.{rx}, $p.{tx}) }}; }}\npub(crate) use can_parts;\n\
                 embassy_stm32::bind_interrupts!(pub struct CanIrqs {{ {it0} => embassy_stm32::can::IT0InterruptHandler<embassy_stm32::peripherals::{periph}>; {it1} => embassy_stm32::can::IT1InterruptHandler<embassy_stm32::peripherals::{periph}>; }});\n\
                 /// The FDCAN's interrupt line 0 (embassy's handler drains the receive FIFOs there).\npub const CAN_IT0: embassy_stm32::interrupt::Interrupt = embassy_stm32::interrupt::Interrupt::{it0};\n\
                 /// The FDCAN's interrupt line 1 (embassy binds its IT1 handler there).\npub const CAN_IT1: embassy_stm32::interrupt::Interrupt = embassy_stm32::interrupt::Interrupt::{it1};\n\
                 /// FDCAN kernel clock (HSE).\npub const CAN_CLOCK_HZ: u32 = {kernel_hz};\n\
                 /// Nominal bit timing (kiseki_fw_support::can_timing): prescaler, TSEG1, TSEG2, SJW in quanta.\npub const CAN_TIMING: (u16, u16, u16, u16) = ({}, {}, {}, {});\n\
                 /// Sample point (per mille) and oscillator tolerance (ppm) of [`CAN_TIMING`].\npub const CAN_SAMPLE_PERMILLE: u32 = {};\npub const CAN_TOLERANCE_PPM: u32 = {};",
                t.prescaler,
                t.seg1,
                t.seg2,
                t.sjw,
                t.sample_point_permille(),
                t.tolerance_ppm()
            );
        }
        // The board check refuses it on a microcontroller.
        LinkKind::Process => fail(format!(
            "link \"{}\" of board {} is a process of the Linux host",
            device.link.name, board.id
        )),
        LinkKind::Uart(u) => {
            let name = &device.link.name;
            if family != Family::F4 {
                fail(format!(
                    "link \"{name}\" of board {}: the UART link is built for the STM32F4 family only so far ({}); build another of the board's links",
                    board.id, mcu.chip
                ));
            }
            let (Some(tx), Some(rx)) = (&u.tx, &u.rx) else {
                fail(format!(
                    "link \"{name}\" of board {}: a host link needs both `tx=` and `rx=` on its `uart`",
                    board.id
                ))
            };
            let Some(hw) = kiseki_fw_support::uart_link::stm32f4_uart_link(&u.periph) else {
                fail(format!(
                    "link \"{name}\" of board {}: {} cannot carry the UART link on the STM32F4 (USART1, USART2, USART3 or USART6)",
                    board.id, u.periph
                ))
            };
            let baud: u32 = opt(OptionKey::UartBaud)
                .map(|v| {
                    v.parse()
                        .unwrap_or_else(|_| fail(format!("uart-baud \"{v}\": a baud rate")))
                })
                .unwrap_or(kiseki_board::build_options::UART_BAUD_DEFAULT);
            let b = kiseki_fw_support::uart_link::check_baud(hw.kernel_hz, baud).unwrap_or_else(
                |e| {
                    use kiseki_fw_support::uart_link::{BaudError, MAX_BAUD_ERROR_PPM, MIN_BAUD};
                    fail(match e {
                        BaudError::TooLow => format!("uart-baud \"{baud}\": below {MIN_BAUD}"),
                        BaudError::TooHigh => format!(
                            "uart-baud \"{baud}\": above what {} runs from its {} Hz clock ({} baud at most)",
                            u.periph,
                            hw.kernel_hz,
                            hw.kernel_hz / kiseki_fw_support::uart_link::MIN_BRR
                        ),
                        BaudError::Inexact(ppm) => format!(
                            "uart-baud \"{baud}\": {} from its {} Hz clock misses it by {:.2} % (at most {:.2} %); rates {} Hz divides into evenly are exact (250000, 500000, 1000000, ...)",
                            u.periph,
                            hw.kernel_hz,
                            f64::from(ppm) / 10_000.0,
                            f64::from(MAX_BAUD_ERROR_PPM) / 10_000.0,
                            hw.kernel_hz
                        ),
                    })
                },
            );
            println!("cargo::rustc-cfg=link_uart");
            let (periph, irq) = (hw.periph, hw.irq);
            let (tx_dma, tx_irq) = hw.tx_dma;
            let (rx_dma, rx_irq) = hw.rx_dma;
            let (rx_ctl, rx_stream) = hw.rx_stream;
            let kernel_hz = hw.kernel_hz;
            let apb2 = kernel_hz == kiseki_fw_support::f4_clock::APB2_HZ;
            let _ = writeln!(
                rs,
                "/// The UART link's receive stream, programmed by register (`uart_link.rs`): its DMA controller, stream number and interrupt, and the USART's registers.\npub const UART_RX_DMA: embassy_stm32::pac::dma::Dma = embassy_stm32::pac::DMA{rx_ctl};\npub const UART_RX_STREAM: usize = {rx_stream};\npub type UartLinkRxIrq = embassy_stm32::interrupt::typelevel::{rx_irq};\npub type UartLinkIrq = embassy_stm32::interrupt::typelevel::{irq};\npub const UART_LINK_REGS: embassy_stm32::pac::usart::Usart = embassy_stm32::pac::{periph};\n\
                 /// The USART's kernel clock the rate was checked against (APB2 if `UART_KERNEL_APB2`, else APB1).\npub const UART_KERNEL_HZ: u32 = {kernel_hz};\npub const UART_KERNEL_APB2: bool = {apb2};"
            );
            let _ = writeln!(
                rs,
                "/// USART of the UART link and its pins (for the log).\npub const UART_LINK: (&str, &str, &str) = ({periph:?}, \"{tx}\", \"{rx}\");\n\
                 /// Baud rate of the UART link (`uart-baud`), the rate the USART really runs ({} from BRR {} of {} Hz) and its error in ppm.\npub const UART_BAUD: u32 = {baud};\npub const UART_BAUD_ACTUAL: u32 = {};\npub const UART_BAUD_ERROR_PPM: u32 = {};\n\
                 /// The UART link's USART, pins and DMA channels as types.\npub type UartLinkPeriph = embassy_stm32::peripherals::{periph};\npub type UartLinkRx = embassy_stm32::peripherals::{rx};\npub type UartLinkTx = embassy_stm32::peripherals::{tx};\npub type UartLinkTxDma = embassy_stm32::peripherals::{tx_dma};\npub type UartLinkRxDma = embassy_stm32::peripherals::{rx_dma};\n\
                 /// Takes the USART, its RX and TX pins and its TX and RX DMA channels.\nmacro_rules! uart_link_parts {{ ($p:ident) => {{ ($p.{periph}, $p.{rx}, $p.{tx}, $p.{tx_dma}, $p.{rx_dma}) }}; }}\npub(crate) use uart_link_parts;\n\
                 embassy_stm32::bind_interrupts!(pub struct UartLinkIrqs {{ {irq} => crate::uart_link::LineIrq, embassy_stm32::usart::InterruptHandler<embassy_stm32::peripherals::{periph}>; {tx_irq} => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::{tx_dma}>; {rx_irq} => crate::uart_link::RxDmaIrq; }});",
                b.actual, b.brr, hw.kernel_hz, b.actual, b.error_ppm
            );
        }
    }
    // The USB-to-CAN bridge: the board's CAN
    // link named by `can-bridge` as a gs_usb interface beside the USB
    // link (`cfg(can_bridge)`, `can_bridge.rs`). No build-time bit rate: the
    // OS sets it (`can-bitrate` is not used by the bridge).
    println!("cargo::rustc-check-cfg=cfg(can_bridge)");
    if let Some(name) = opts.get(OptionKey::CanBridge) {
        let b = kiseki_fw_support::chip::can_bridge_link(
            &board.id,
            &board.links,
            device.link,
            name,
            mcu.hse_hz,
        )
        .unwrap_or_else(|e| fail(e));
        println!("cargo::rustc-cfg=can_bridge");
        let _ = writeln!(
            rs,
            "/// The bridged CAN link (`can-bridge`).\npub const BRIDGE_LINK: &str = {name:?};\n\
             /// Its FDCAN instance (FDCAN1 only: `chip::can_bridge_link`).\npub const BRIDGE_PERIPH: &str = {:?};\n\
             /// Its RX and TX pins (for the log).\npub const BRIDGE_PINS: (&str, &str) = ({:?}, {:?});\n\
             /// FDCAN kernel clock of the bridge (HSE).\npub const BRIDGE_CLOCK_HZ: u32 = {};\n\
             /// Takes the bridge's FDCAN peripheral, RX and TX pins.\nmacro_rules! bridge_parts {{ ($p:ident) => {{ ($p.{}, $p.{}, $p.{}) }}; }}\npub(crate) use bridge_parts;",
            b.periph, b.rx, b.tx, b.kernel_hz, b.periph, b.rx, b.tx
        );
    }
    match &led {
        Some((pin, _, note, _)) => {
            let _ = writeln!(
                rs,
                "/// Status LED pin name ({note}).\npub const STATUS_LED_PIN: &str = {pin:?};"
            );
        }
        None => {
            let _ = writeln!(
                rs,
                "/// No status LED on this board.\npub const STATUS_LED_PIN: &str = \"none\";"
            );
        }
    }
    // Motors and exposed output pins (kiseki_fw_support::gen holds the
    // index rules and their tests).
    let spare_env = opt(OptionKey::SparePins).unwrap_or_default();
    let spare: Vec<&str> = spare_env
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    // A `status-pin` (board without `led`) is driven by the firmware:
    // its input slot, if any, is unavailable (index kept).
    let status_only = (board.status_led().is_none() || opt(OptionKey::StatusPin).is_some())
        .then_some(led_pin.as_deref())
        .flatten();
    let res = kiseki_fw_support::tables::resources(&device, &spare, status_only)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    let mut res = res;
    // Motors left unused on purpose (`unused-motors "MOTOR7,..."`):
    // inert slots that keep their board-file index (ENABLE held inactive,
    // STEP/DIR untouched); the device reports them unavailable and the
    // host refuses a config that uses one.
    let unused_env = opt(OptionKey::UnusedMotors).unwrap_or_default();
    let unused: Vec<&str> = unused_env
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    kiseki_fw_support::tables::park_motors(&mut res, &unused)
        .unwrap_or_else(|e| fail(format!("`unused-motors`: board {}: {e}", board.id)));
    // Motor groups (`motor-groups`, `docs/proposals/motor-groups-proposal.md`
    // section 7, `docs/proposals/step-output-consolidation-proposal.md`
    // section 4): every output. The group table is `board::MOTOR_GROUPS`;
    // `cfg(motor_groups)` selects the group merger and the limit per
    // grouping (`precise_ring.rs`), with burst `cfg(burst_groups)` the
    // fan-out and its limit table (`hal.rs`), with precise-dma
    // `cfg(dma_groups)` the group render and its limit table
    // (`precise_dma.rs`); without the option nothing of it is in the
    // image (decision 10).
    println!("cargo::rustc-check-cfg=cfg(motor_groups)");
    println!("cargo::rustc-check-cfg=cfg(burst_groups)");
    println!("cargo::rustc-check-cfg=cfg(dma_groups)");
    let motor_groups = opt(OptionKey::MotorGroups).map(|spec| {
        kiseki_fw_support::tables::motor_groups(&res.motors, &spec)
            .unwrap_or_else(|e| fail(format!("`motor-groups`: board {}: {e}", board.id)))
    });
    if let Some(g) = motor_groups {
        println!("cargo::rustc-cfg=motor_groups");
        if precise_dma {
            println!("cargo::rustc-cfg=dma_groups");
        } else if !precise_ring {
            println!("cargo::rustc-cfg=burst_groups");
        }
        let _ = writeln!(
            rs,
            "/// Motor groups of this image (`motor-groups`): one motor mask per group, the leader the lowest bit; 0 unused.\npub const MOTOR_GROUPS: [u8; 4] = [{:#04x}, {:#04x}, {:#04x}, {:#04x}];",
            g[0], g[1], g[2], g[3]
        );
    }
    // The SPI bus only with `spi-bus "<board bus or pins>"` (`cargo
    // fw` derives it from the printer config's `spi-bus` declaration
    // on this device): without it the image never clocks, configures or
    // takes the pins of any SPI bus, and soldered SPI drivers are left
    // unused. One SPI bus per image: the driver bus, the accelerometer's
    // (read only with `accelerometer`), or another that is only opened.
    let accel_resource = kiseki_fw_support::tables::spi_bus_accelerometer(
        &board,
        &res,
        opt(OptionKey::SpiBus).as_deref(),
        opt(OptionKey::Accelerometer).as_deref(),
    )
    .unwrap_or_else(|e| fail(format!("`accelerometer`: board {}: {e}", board.id)));
    let parked_spi = kiseki_fw_support::tables::select_driver_spi(
        &board,
        &mut res,
        if accel_resource.is_some() {
            None
        } else {
            opt(OptionKey::SpiBus)
        }
        .as_deref(),
    )
    .unwrap_or_else(|e| fail(format!("`spi-bus`: board {}: {e}", board.id)));
    if !parked_spi.is_empty() {
        println!(
            "cargo::warning=no driver SPI bus in this image (`spi-bus` unset or naming another bus: no `spi-bus` declared for the drivers): its soldered SPI drivers' motors {} are left unused",
            parked_spi.join(", ")
        );
    }
    // F1: the image keeps SW-DP (AFIO_MAPR.SWJ_CFG = 010, chip/f1.rs
    // `release_jtag_pins`), which owns PA13 and PA14: a GPIO write never
    // reaches them, so nothing the firmware drives or reads may be there.
    // PA15, PB3 and PB4 (JTAG only) are released and usable.
    if family == Family::F1 {
        let users =
            kiseki_fw_support::tables::f1_swd_pin_users(&device, led_pin.as_deref(), &spare);
        if !users.is_empty() {
            fail(format!(
                "board {}: {} on PA13/PA14: on the STM32F103 these stay the SWD pins (SWDIO/SWCLK; the image releases only the JTAG pins PA15, PB3, PB4), so the firmware cannot drive or read them",
                board.id,
                users.join(", ")
            ));
        }
        // The bench pin options, whether or not the board declares `swd`.
        for key in [
            OptionKey::TestPwmOutputs,
            OptionKey::TestNeopixel,
            OptionKey::StepMirror,
        ] {
            if let Some(spec) = opt(key) {
                kiseki_fw_support::tables::f1_swd_option_pins(key.file_name(), &spec)
                    .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
            }
        }
    }
    // A motor pin on an SWD pin (Octopus: MOTOR7's DIR on SWCLK PA14)
    // takes SWD away once the motor table is set up.
    if let Some(swd) = &device.mcu.swd {
        let (dio, clk) = (swd.swdio.to_string(), swd.swclk.to_string());
        for m in res.motors.iter().filter(|m| !m.unused) {
            for p in [&m.step.pin, &m.dir.pin, &m.enable.pin] {
                if *p == dio || *p == clk {
                    println!(
                        "cargo::warning=stepper {} uses {p}, an SWD pin: no SWD/RTT after init (flash and debug under reset); unused-motors \"{}\" keeps the debug port usable",
                        m.name, m.name
                    );
                }
            }
        }
    }
    // Parallel step slots over the board's STEP ports; the limit per motor
    // and tick follows from the chip's slot cost and the port count
    // (kiseki_fw_support::step::max_steps_per_tick, docs/motion.md).
    let step_ports = kiseki_fw_support::tables::step_ports(&res);
    let driven = res.motors.iter().filter(|m| !m.unused).count() as u32;
    // An image with no driven motor (every motor unused: a toolhead or
    // mainboard the config uses for heaters, fans or a probe only) has no
    // step path: the compiler drops the step functions, so `tick-in-ram`
    // places only the tick's segment functions, and the image carries the
    // `__kiseki_no_motors` marker `check-tick-code.sh` reads.
    if (precise_ring || precise_dma) && driven == 0 {
        fail(format!(
            "board {}: step-output \"{}\" with no driven motor (every motor unused): \
             there is no step to time; build without it",
            board.id,
            if precise_dma {
                "precise-dma"
            } else {
                "precise-ring"
            }
        ));
    }
    let ramtext_sections = if ram_tick {
        ramtext_sections(
            if !precise_ring && step_ports.len() > 1 {
                StepPath::BurstPorts
            } else if !precise_ring {
                StepPath::Burst
            } else if motor_groups.is_some() {
                StepPath::GroupRing
            } else {
                StepPath::Ring
            },
            driven > 0,
        )
    } else {
        String::new()
    };
    let no_motors = if driven == 0 {
        "/* No driven motor: no step path (check-tick-code.sh). */\n__kiseki_no_motors = 1;\n"
    } else if !precise_ring && !precise_dma && step_ports.len() > 1 {
        "/* Burst on several STEP ports: no single-port loop (check-tick-code.sh). */\n__kiseki_burst_ports = 1;\n"
    } else {
        ""
    };
    write(
        &out.join("memory.x"),
        &format!("{memory_x}{stack_x}{ramtext_sections}{no_motors}"),
    );
    // precise-dma plays each port's ring, not one burst per STEP port:
    // the burst output's STEP-port refusal does not apply. precise-ring
    // likewise on every family: an event carries a word per STEP port
    // (`tables::precise_ring_bits` refuses more than five).
    let burst_chip = match family {
        Family::G0 => kiseki_fw_support::step::BurstChip::G0,
        Family::F1 => kiseki_fw_support::step::BurstChip::F1,
        Family::H7 => kiseki_fw_support::step::BurstChip::H7,
        Family::F4 => kiseki_fw_support::step::BurstChip::F4,
    };
    let Some(max_steps) = (if precise_dma || precise_ring {
        Some(0)
    } else {
        kiseki_fw_support::step::max_steps_per_tick(burst_chip, step_ports.len() as u32, driven)
    }) else {
        fail(format!(
            "board {}: STEP pins on {} GPIO ports: the step output handles at most {} (docs/motion.md \"Step output\")",
            board.id,
            step_ports.len(),
            kiseki_fw_support::step::PORTS
        ))
    };
    // Precise outputs: what the step event interrupt or the playback can
    // carry within its share of the core with every available motor at
    // the limit, and the whole motion tick within its budget.
    let (max_steps, why) = if precise_dma {
        // The pulse rule's 25 per 50 us tick, lowered if the fill's cost
        // model does not fit (user decision 7, 2026-12-11) and to the
        // reversal rule: 21 when a driven motor has DIR on another port
        // than STEP, else 24 (user decision 2026-12-12;
        // kiseki_fw_support::step_ring::h7_dma).
        let cross = kiseki_fw_support::tables::precise_dma_cross_port(&res);
        let l = kiseki_fw_support::step_ring::h7_dma(driven, cross);
        if l.steps_per_tick == 0 {
            fail(format!(
                "board {}: precise-dma: a motion tick with {driven} motors at one step per tick does not fit (kiseki_fw_support::step_ring::h7_dma)",
                board.id
            ));
        }
        (
            l.steps_per_tick,
            if cross {
                "precise-dma: kiseki_fw_support::step_ring::h7_dma, the fill's cost model and the reversal rule (a driven motor's DIR on another port than its STEP)"
            } else {
                "precise-dma: kiseki_fw_support::step_ring::h7_dma, the fill's cost model and the reversal rule (every driven motor's DIR on its STEP's port)"
            },
        )
    } else if precise_ring {
        // The family's model (kiseki_fw_support::step_event_ring::
        // RingFamily: the G0's, F4's and F103's ESTIMATES, the H7's event and fill
        // fitted) with every driven motor at the limit, the merger's
        // tracks every motor slot, an event a word per STEP port. The
        // limit 0 refusal is kept for safety.
        use kiseki_fw_support::step_event_ring::{F1_RING, F4_RING, G0_RING, H7_RING};
        let (fam, name) = match family {
            Family::G0 => (G0_RING, "G0_RING"),
            Family::H7 => (H7_RING, "H7_RING"),
            Family::F4 => (F4_RING, "F4_RING"),
            Family::F1 => (F1_RING, "F1_RING"),
        };
        let ports = step_ports.len() as u32;
        let l = match motor_groups {
            // A group image: the boot grouping (every group split)
            // (`motor_group::grouping_limit`).
            Some(g) => kiseki_fw_support::motor_group::grouping_limit(
                kiseki_fw_support::motor_group::RingChip::new(fam, res.motors.len() as u32, ports),
                driven_mask(&res),
                &g,
                &group_dirs(&res, &g),
                0,
            ),
            None => fam.limits(driven, res.motors.len() as u32, ports),
        };
        if l.steps_per_tick == 0 {
            fail(format!(
                "board {}: precise-ring: a motion tick with {driven} motors on {ports} STEP ports at one step per tick does not fit the period (kiseki_fw_support::step_event_ring::{name})",
                board.id
            ));
        }
        (
            l.steps_per_tick,
            match family {
                Family::H7 => {
                    "precise-ring: kiseki_fw_support::step_event_ring::H7_RING (event and fill fitted, the rest ESTIMATES), the player's share and the tick budget with every motor at the limit"
                }
                Family::F4 => {
                    "precise-ring: kiseki_fw_support::step_event_ring::F4_RING (ESTIMATES), the player's share and the tick budget with every motor at the limit"
                }
                Family::F1 => {
                    "precise-ring: kiseki_fw_support::step_event_ring::F1_RING (ESTIMATES), the player's share and the tick budget with every motor at the limit"
                }
                _ => {
                    "precise-ring: kiseki_fw_support::step_event_ring::G0_RING (ESTIMATES), the player's share and the tick budget with every motor at the limit"
                }
            },
        )
    } else {
        if max_steps == 0 {
            fail(format!(
                "board {}: burst step output: a motion tick with {driven} motors on {} STEP ports at one step per tick does not fit ({}; kiseki_fw_support::step::max_steps_per_tick)",
                board.id,
                step_ports.len(),
                match family {
                    Family::G0 => "G0_BURST_COST",
                    Family::F1 => "F1_BURST_COST",
                    Family::H7 => "H7_SLOT_COST",
                    Family::F4 => "F4_SLOT_COST",
                }
            ));
        }
        (
            max_steps,
            "chip, STEP port count and driven motors; kiseki_fw_support::step::max_steps_per_tick",
        )
    };
    // A burst motor group image: the limit of every grouping
    // (`burst_group::burst_grouping_limits`: the chip's burst model with
    // the grouping's schedules and every driven motor; the H7's and F4's
    // slot-loop limit for every grouping). Entry 0, every group split, is
    // the image's limit; every entry at least 1, and a join never lowers
    // it (also asserted in `hal.rs`).
    if let (Some(g), false, false) = (motor_groups, precise_ring, precise_dma) {
        use kiseki_fw_support::burst_group::{BurstModel, burst_grouping_limits};
        let ports = step_ports.len() as u32;
        let model = match family {
            Family::G0 => BurstModel::Cost(kiseki_fw_support::step::G0_BURST_COST.at_ports(ports)),
            Family::F1 => BurstModel::Cost(kiseki_fw_support::step::F1_BURST_COST.at_ports(ports)),
            Family::H7 | Family::F4 => BurstModel::Slot(max_steps),
        };
        let t = burst_grouping_limits(model, driven_mask(&res), &g);
        if u32::from(t[0]) != max_steps {
            fail(format!(
                "board {}: burst motor groups: the split grouping's limit {} is not the image's {max_steps} (kiseki_fw_support::burst_group)",
                board.id, t[0]
            ));
        }
        if let Some(j) = (0..t.len()).find(|&j| t[j] == 0) {
            fail(format!(
                "board {}: burst motor groups: grouping {j:#06b} cannot step (limit 0)",
                board.id
            ));
        }
        let _ = writeln!(
            rs,
            "/// The step limit of every grouping of this burst motor group image (entry j: the groups of mask j joined; `kiseki_fw_support::burst_group::burst_grouping_limits`, ESTIMATES).\npub const BURST_GROUP_LIMITS: [u8; 16] = {t:?};"
        );
    }
    // Bench images only: a steps-per-tick limit set by hand (1..=25) for
    // any step output, to find the real limit on hardware (`tick-bench
    // --profile s`, hardware test #73; K-697: where the overrun guard
    // trips above the fitted limit, which stays in force). Never in a
    // normal image.
    let (max_steps, why) = match opt(OptionKey::StepsPerTickLimit) {
        None => (max_steps, why),
        Some(v) => {
            if std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_none() {
                fail("`steps-per-tick-limit` is for bench images only (--features bench-stream)");
            }
            // A motor group image's limit follows the grouping in force
            // (its build-time table, `precise_ring::GROUP_LIMITS`); a
            // hand-set limit would be advertised and not checked.
            if motor_groups.is_some() {
                fail(
                    "`steps-per-tick-limit` with `motor-groups`: a motor group image's limit follows the grouping in force (its build-time table); build the bench image without groups",
                );
            }
            let n: u32 = v
                .parse()
                .ok()
                .filter(|n| (1..=kiseki_fw_support::step::MAX_STEPS_PER_TICK).contains(n))
                .unwrap_or_else(|| fail(format!("--set steps-per-tick-limit={v}: 1..=25")));
            println!(
                "cargo::warning=--set steps-per-tick-limit={n}: bench image advertises {n} steps/tick instead of the build's {max_steps}"
            );
            (n, "`steps-per-tick-limit` (bench image)")
        }
    };
    let _ = writeln!(
        rs,
        "/// Most whole steps per motor per motion tick of this build ({why}).\npub const MAX_STEPS_PER_TICK: u32 = {max_steps};"
    );
    // More heaters, PWM outputs or thermistors than the wire carries (4 each):
    // the extra ones are held inactive and can never be switched.
    {
        let (h, f, t) = kiseki_fw_support::tables::thermal_beyond_wire(&res);
        if !(h.is_empty() && f.is_empty() && t.is_empty()) {
            println!(
                "cargo::warning=board {}: only 4 heaters, PWM outputs and thermistors each are controllable (wire limit); held off and unused: heaters {h:?}, PWM outputs {f:?}, thermistors {t:?} (bean ksk-fqp8)",
                board.id
            );
        }
    }
    kiseki_fw_support::tables::check_safe_ports(&res, family.ports())
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    // The I2C bus, the eddy probe's (`i2c-bus`; docs/eddy-probe.md
    // "Firmware"): only with the option (`cargo fw` derives it from the
    // printer config's `i2c-bus` declaration on this device; user decision
    // 2026-12-08). Marks its pins' input slots unavailable, so it goes
    // before render.
    let i2c_spec = opt(OptionKey::I2cBus);
    // F1: no bus option may name the SWD pins (by board bus or as pins),
    // checked before the bus kinds the F1 does not build are refused, so
    // the reason a user meets first is the one that stays.
    if family == Family::F1 {
        for (kind, key) in [
            ("spi-bus", OptionKey::SpiBus),
            ("i2c-bus", OptionKey::I2cBus),
        ] {
            let spec = opt(key);
            let pins = kiseki_fw_support::tables::bus_option_pins(&board, kind, spec.as_deref())
                .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
            kiseki_fw_support::tables::f1_swd_bus_pins(
                &format!("{kind} `{}`", spec.as_deref().unwrap_or_default()),
                &pins,
            )
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
        }
    }
    if i2c_spec.as_deref().is_some_and(|v| v.trim() != "off") && family == Family::F4 {
        fail(format!(
            "`i2c-bus`: the I2C bus (the eddy probe's) is built for the STM32G0 and the STM32F103 only so far (not the STM32F4, {})",
            mcu.chip
        ));
    }
    if i2c_spec.as_deref().is_some_and(|v| v.trim() != "off") && family == Family::H7 {
        fail(format!(
            "`i2c-bus`: the I2C bus (the eddy probe's) is built for the STM32G0 and the STM32F103 only so far (I2C/DMA on {}: bean ksk-19g5; its DMA buffers must not be on the stack or in the DTCM statics, fw/README.md \"H7 memory\")",
            mcu.chip
        ));
    }
    let eddy_probe = match family {
        Family::G0 | Family::F1 => kiseki_fw_support::tables::eddy_probe_bus(
            &device,
            i2c_spec.as_deref(),
            &mut res,
            family,
        )
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id))),
        Family::H7 | Family::F4 => None,
    };
    // The F103's eddy-probe I2C2 has its DMA requests on DMA1 channels 4
    // and 5, the accelerometer's SPI2's too (RM0008 Rev 21, Table 78,
    // p. 282): with both in the image the two tasks share the channels,
    // one sensor at a time (K-553, user decision 2026-12-09;
    // `kiseki_fw_support::sensor_dma`, fw-core's
    // `EddyProbes::shares_dma_with_accel`).
    // A bit-banged accelerometer uses no DMA and shares nothing.
    let has_accel = accel_resource.is_some();
    let accel = accel_resource.map(|spec| {
        kiseki_fw_support::tables::accelerometer(&device, &spec, &mut res, family)
            .unwrap_or_else(|e| fail(format!("`accelerometer`: board {}: {e}", board.id)))
    });
    let shared_sensor_dma = family == Family::F1
        && eddy_probe.is_some()
        && accel.as_ref().is_some_and(|a| a.periph.is_some());
    println!("cargo::rustc-check-cfg=cfg(shared_sensor_dma)");
    if shared_sensor_dma {
        println!("cargo::rustc-cfg=shared_sensor_dma");
    }
    // Accelerometer (`accelerometer` on the bus `spi-bus` names): the
    // accelerometer task (the board resource's chip) and its SPI bus, only
    // in an image built for it. STM32G0 and STM32F103 (hardware: SPI2) only;
    // `tables::accelerometer` refuses the H7 (no H7 board has a sensor
    // fitted: slice 7). Marks its pins' input slots unavailable, so it
    // goes before render.
    println!("cargo::rustc-check-cfg=cfg(accelerometer)");
    println!("cargo::rustc-check-cfg=cfg(accel_spi_gpio)");
    if let Some(a) = accel {
        if let Some(pb) = &eddy_probe {
            let shared = [&a.sck, &a.miso, &a.mosi, &a.cs]
                .into_iter()
                .find(|p| **p == pb.scl || **p == pb.sda);
            if let Some(p) = shared {
                fail(format!(
                    "board {}: the accelerometer's SPI bus and the I2C bus (`i2c-bus`) both use {p}",
                    board.id
                ));
            }
        }
        println!("cargo::rustc-cfg=accelerometer");
        if a.periph.is_none() {
            println!("cargo::rustc-cfg=accel_spi_gpio");
        }
        rs.push_str(&kiseki_fw_support::tables::accelerometer_render(
            &a,
            shared_sensor_dma,
        ));
    }
    // A logging image on a board that logs only when asked (`log "on"`
    // on 128 KiB or less) is a debug image: only the FLASH region limits it.
    let debug_log = opts.get(OptionKey::Log).is_some_and(|v| v.trim() == "on")
        && !kiseki_board::build_options::log_default(mcu.window_kib());
    size_budget(
        &opts,
        &out,
        &board.id,
        eddy_probe.is_some(),
        debug_log,
        flash_len,
    );
    println!("cargo::rustc-check-cfg=cfg(eddy_probe_bus)");
    match &eddy_probe {
        Some(pb) => {
            let bus_err = || -> ! {
                fail(format!(
                    "board {}: eddy probe bus on {}: not an I2C this build supports (STM32G0B1: I2C1..3; STM32F103: I2C2)",
                    board.id, pb.periph
                ))
            };
            // (interrupt bindings without the DMA's, TX DMA, RX DMA, the
            // DMA interrupt bindings).
            let (i2c_irqs, tx, rx, dma_irqs) = match family {
                Family::G0 => {
                    let irq = kiseki_fw_support::tables::stm32g0_i2c_irq(&pb.periph)
                        .unwrap_or_else(|| bus_err());
                    (
                        format!(
                            "{irq} => embassy_stm32::i2c::EventInterruptHandler<EddyProbeI2c>, embassy_stm32::i2c::ErrorInterruptHandler<EddyProbeI2c>;"
                        ),
                        "DMA1_CH1",
                        "DMA1_CH2",
                        "DMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH1>; DMA1_CHANNEL2_3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH2>;",
                    )
                }
                Family::F1 => {
                    let (ev, er, tx, rx) = kiseki_fw_support::tables::stm32f1_i2c_parts(&pb.periph)
                        .unwrap_or_else(|| bus_err());
                    (
                        format!(
                            "{ev} => embassy_stm32::i2c::EventInterruptHandler<EddyProbeI2c>; {er} => embassy_stm32::i2c::ErrorInterruptHandler<EddyProbeI2c>;"
                        ),
                        tx,
                        rx,
                        "DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>; DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;",
                    )
                }
                Family::H7 | Family::F4 => bus_err(),
            };
            let built = pb.built().unwrap_or_else(|| {
                fail(format!(
                    "board {}: eddy probe bus pins {}/{}: not an STM32 port pin",
                    board.id, pb.scl, pb.sda
                ))
            });
            println!("cargo::rustc-cfg=eddy_probe_bus");
            let _ = writeln!(
                rs,
                "/// EddyProbe I2C: peripheral, SCL, SDA ({src}).\npub const EDDY_PROBE_BUS: (&str, &str, &str) = ({periph:?}, {scl:?}, {sda:?});\n\
                 /// The bus pins this image was built for, checked against the host's request (clock and pull-ups are set at run time).\npub const EDDY_PROBE_BUILT: kiseki_fw_support::i2c::BuiltBus = kiseki_fw_support::i2c::BuiltBus {{ board_index: {bi}, scl: {sc}, sda: {sd} }};\n\
                 pub type EddyProbeI2c = embassy_stm32::peripherals::{periph};\n\
                 /// Its registers (`i2c_bus.rs` disables it before the driver is dropped, K-617).\npub const EDDY_PROBE_I2C_REGS: embassy_stm32::pac::i2c::I2c = embassy_stm32::pac::{periph};\n\
                 pub type EddyProbeScl = embassy_stm32::peripherals::{scl};\n\
                 pub type EddyProbeSda = embassy_stm32::peripherals::{sda};\n\
                 /// The eddy probe I2C's DMA channels (TX, RX).\n\
                 #[allow(dead_code)] pub type EddyProbeTxDma = embassy_stm32::peripherals::{tx};\n\
                 #[allow(dead_code)] pub type EddyProbeRxDma = embassy_stm32::peripherals::{rx};",
                src = pb.source,
                bi = match built.board_index {
                    Some(i) => format!("Some({i})"),
                    None => "None".to_string(),
                },
                sc = built.scl,
                sd = built.sda,
                periph = pb.periph,
                scl = pb.scl,
                sda = pb.sda,
            );
            if shared_sensor_dma {
                let _ = writeln!(
                    rs,
                    "/// DMA1 channels 4 and 5, shared by the eddy probe's I2C and the accelerometer's SPI (K-553).\n\
                     pub type SensorDma = (embassy_stm32::Peri<'static, embassy_stm32::peripherals::DMA1_CH4>, embassy_stm32::Peri<'static, embassy_stm32::peripherals::DMA1_CH5>);\n\
                     /// Takes the shared channels into their `DmaShare`.\n\
                     macro_rules! sensor_dma {{ ($p:ident) => {{ kiseki_fw_support::sensor_dma::DmaShare::<crate::board::SensorDma>::new(($p.DMA1_CH4, $p.DMA1_CH5)) }}; }}\npub(crate) use sensor_dma;\n\
                     /// Takes (I2C, SCL, SDA) for the eddy probe as its bus port, its DMA channels from `$dma` (a `DmaShare`).\n\
                     macro_rules! eddy_probe_parts {{ ($p:ident, $dma:expr) => {{ crate::i2c_bus::Port {{ i2c: $p.{periph}, scl: $p.{scl}, sda: $p.{sda}, dma: kiseki_fw_support::sensor_dma::Claim::new($dma, kiseki_fw_support::sensor_dma::Sensor::EddyProbe) }} }}; }}\npub(crate) use eddy_probe_parts;\n\
                     embassy_stm32::bind_interrupts!(pub struct SensorIrqs {{ {i2c_irqs} {dma_irqs} }});\n\
                     pub use SensorIrqs as EddyProbeIrqs;\n\
                     pub use SensorIrqs as AccelIrqs;",
                    periph = pb.periph,
                    scl = pb.scl,
                    sda = pb.sda,
                );
            } else {
                let _ = writeln!(
                    rs,
                    "/// Takes (I2C, SCL, SDA, TX DMA, RX DMA) for the eddy probe as its bus port.\n\
                     macro_rules! eddy_probe_parts {{ ($p:ident) => {{ crate::i2c_bus::Port {{ i2c: $p.{periph}, scl: $p.{scl}, sda: $p.{sda}, tx: $p.{tx}, rx: $p.{rx} }} }}; }}\npub(crate) use eddy_probe_parts;\n\
                     embassy_stm32::bind_interrupts!(pub struct EddyProbeIrqs {{ {i2c_irqs} {dma_irqs} }});",
                    periph = pb.periph,
                    scl = pb.scl,
                    sda = pb.sda,
                );
            }
        }
        None => {
            let _ = writeln!(
                rs,
                "/// No eddy probe bus in this build.\n#[allow(dead_code)]\npub const EDDY_PROBE_BUS: Option<()> = None;"
            );
        }
    }
    // Analyser mirror pins (`step-mirror`: a printer config's
    // `stepper-mirror`, or `--set` for a bench image; any image; marks
    // their input slots unavailable, so before render).
    // precise-ring images: a STEP mirror may be on any STEP port (its
    // word in the ring's events, decision 7 of
    // docs/proposals/h7-precise-ring-proposal.md); the parsed list goes to
    // `tables::precise_ring_bits` below.
    println!("cargo::rustc-check-cfg=cfg(step_mirror)");
    let mut mirror_pins: Vec<kiseki_fw_support::tables::MirrorPin> = Vec::new();
    if let Some(spec) = opt(OptionKey::StepMirror) {
        let mut taken: Vec<String> = led_pin.iter().cloned().collect();
        if let Some(pb) = &eddy_probe {
            taken.extend([pb.scl.clone(), pb.sda.clone()]);
        }
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        let (m, pins) = kiseki_fw_support::tables::step_mirror_with(
            &device,
            &mut res,
            &spec,
            &taken,
            precise_ring,
        )
        .unwrap_or_else(|e| fail(format!("step-mirror \"{spec}\": board {}: {e}", board.id)));
        rs.push_str(&m);
        mirror_pins = pins;
        println!("cargo::rustc-cfg=step_mirror");
    }
    // Bench test PWM outputs (`test-pwm-outputs`, docs/hardware-test-queue.md):
    // free pins become this build's PWM outputs, the board's outputs stay held off.
    if let Some(spec) = opt(OptionKey::TestPwmOutputs) {
        if std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_some() {
            fail(
                "`test-pwm-outputs`: a bench-stream image drops every PWM output command; build without --features bench-stream",
            );
        }
        let mut taken: Vec<String> = led_pin.iter().cloned().collect();
        if let Some(pb) = &eddy_probe {
            taken.extend([pb.scl.clone(), pb.sda.clone()]);
        }
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        kiseki_fw_support::tables::test_pwm_outputs(&device, &mut res, &spec, &taken)
            .unwrap_or_else(|e| {
                fail(format!(
                    "--set test-pwm-outputs={spec}: board {}: {e}",
                    board.id
                ))
            });
        println!(
            "cargo::warning=TEST PWM OUTPUT IMAGE (--set test-pwm-outputs={spec}): the board's PWM outputs are held off; PWM output indices are the test pins"
        );
    }
    // Bench test chain (`test-neopixel`, docs/hardware-test-queue.md):
    // a free pin carries the LED data line instead of the board's
    // `neopixel` pin. After the test PWM outputs, so their pins count as used.
    if let Some(spec) = opt(OptionKey::TestNeopixel) {
        let mut taken: Vec<String> = led_pin.iter().cloned().collect();
        if let Some(pb) = &eddy_probe {
            taken.extend([pb.scl.clone(), pb.sda.clone()]);
        }
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        kiseki_fw_support::tables::test_neopixel(&device, &mut res, &spec, &taken).unwrap_or_else(
            |e| {
                fail(format!(
                    "--set test-neopixel={spec}: board {}: {e}",
                    board.id
                ))
            },
        );
        println!(
            "cargo::warning=TEST CHAIN IMAGE (--set test-neopixel={spec}): the LED data line is the test pin, not the board's neopixel pin"
        );
    }
    // Boot-stage marker (`boot-marker`, bench/test images only):
    // after the test PWM outputs, so their pins count as used.
    println!("cargo::rustc-check-cfg=cfg(boot_marker)");
    if let Some(spec) = opt(OptionKey::BootMarker) {
        let mut taken: Vec<String> = led_pin.iter().cloned().collect();
        if let Some(pb) = &eddy_probe {
            taken.extend([pb.scl.clone(), pb.sda.clone()]);
        }
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        let m = kiseki_fw_support::tables::boot_marker(&device, &mut res, &spec, &taken)
            .unwrap_or_else(|e| fail(format!("--set boot-marker={spec}: board {}: {e}", board.id)));
        rs.push_str(&m);
        println!("cargo::rustc-cfg=boot_marker");
        println!(
            "cargo::warning=BOOT MARKER IMAGE (--set boot-marker={spec}): the pin is driven at boot stages (fw/README.md)"
        );
    }
    // PWM outputs: hardware PWM where the board file names a timer channel, unless
    // `hardware-pwm "off"`; never in a bench-stream image (no PWM output pin
    // is written there).
    let pwm_sw = match opt(OptionKey::HardwarePwm).as_deref() {
        None | Some("on") => std::env::var_os("CARGO_FEATURE_BENCH_STREAM").is_some(),
        Some("off") => true,
        Some(v) => fail(format!("hardware-pwm \"{v}\": expected `on` or `off`")),
    };
    // F1: software PWM only (its timers' pin routing goes through the AFIO
    // remap, not built; bean ksk-ve3r's follow-ups).
    if family == Family::F1 && !pwm_sw && res.hw_pwm.iter().any(Option::is_some) {
        println!(
            "cargo::warning=board {}: hardware PWM is not built for the STM32F103 yet: every PWM output runs software PWM",
            board.id
        );
    }
    let pwm_sw = pwm_sw || family == Family::F1;
    // precise-dma takes TIM5 (pacer) and TIM8 (gate) besides the family's.
    let mut reserved: Vec<(u8, &str)> = family.reserved_timers().to_vec();
    if precise_dma {
        reserved.extend(kiseki_fw_support::tables::PRECISE_DMA_TIMERS);
    }
    for w in kiseki_fw_support::tables::hw_pwm(&mut res, &reserved, pwm_sw)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)))
    {
        println!("cargo::warning=board {}: {w}", board.id);
    }
    rs.push_str(&kiseki_fw_support::tables::hw_pwm_render(&res));
    // Addressable LEDs: the board's `neopixel ... timer=` (or the test
    // chain), unless `neopixel "off"`. After the PWM outputs: an output's PWM
    // timer cannot also make the LED waveform.
    println!("cargo::rustc-check-cfg=cfg(neopixel)");
    // Default: on, except on a board of 128 KiB flash or less (the EBB36
    // image has no room for it inside the size budget, fw/README.md).
    let neo_off = match opt(OptionKey::Neopixel).as_deref() {
        None => mcu.flash_kib <= 128 && opt(OptionKey::TestNeopixel).is_none(),
        Some("board") => false,
        Some("off") => true,
        Some(v) => fail(format!("neopixel \"{v}\": expected `board` or `off`")),
    };
    if neo_off && opt(OptionKey::TestNeopixel).is_some() {
        fail("`test-neopixel` with neopixel \"off\": the test chain would not be built");
    }
    let neo_g0 = matches!(family, kiseki_fw_support::chip::Family::G0);
    for w in kiseki_fw_support::tables::neopixel(&mut res, &reserved, neo_g0, neo_off)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)))
    {
        println!("cargo::warning=board {}: {w}", board.id);
    }
    if neo_g0 && !res.neopixels.is_empty() {
        println!("cargo::rustc-cfg=neopixel");
    }
    rs.push_str(&kiseki_fw_support::tables::neopixel_render(&res, neo_g0));
    if precise_ring {
        // Per motor a STEP word per STEP port and its DIR words, the
        // analyser mirrors in them (both families; the G0 has one STEP
        // port, refused above otherwise).
        let pins: Vec<(usize, bool, &str)> = mirror_pins
            .iter()
            .map(|(m, d, p)| (*m, *d, p.as_str()))
            .collect();
        let t = kiseki_fw_support::tables::precise_ring_bits(&res, &pins).unwrap_or_else(|e| {
            fail(format!(
                "step-output \"precise-ring\": board {}: {e}",
                board.id
            ))
        });
        rs.push_str(&t);
    }
    if precise_dma {
        let t = kiseki_fw_support::tables::precise_dma(&res).unwrap_or_else(|e| {
            fail(format!(
                "step-output \"precise-dma\": board {}: {e}",
                board.id
            ))
        });
        rs.push_str(&t);
    }
    // Driver SPI bus (TMC5160 drivers and socket modules; driver_spi.rs):
    // a hardware bus's pins checked against the chip's SPI pin sets, its
    // pins out of the input table.
    kiseki_fw_support::tables::driver_spi(&mut res, family)
        .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    // The driver table: per motor,
    // its register-bus driver from the board file and the socket modules
    // (`socket-modules`, which `cargo fw` derives from the
    // printer config's stepper `driver` lines). Rendered as `DRIVER`,
    // `DRIVER_ROUTE` and the pins of the one driver task (drivers.rs), which
    // dispatches every job by `DRIVER_ROUTE`.
    let modules = kiseki_board::build_options::parse_socket_modules(
        opt(OptionKey::SocketModules).as_deref().unwrap_or_default(),
    )
    .unwrap_or_else(|e| fail(format!("`socket-modules`: {e}")));
    kiseki_fw_support::tables::driver_table(&board, &mut res, &modules, family)
        .unwrap_or_else(|e| fail(format!("driver table: board {}: {e}", board.id)));
    // The comm pins of sockets with no module, in the state the config
    // asks for (`comm-pin-idle`, default pull-up): rendered as
    // `idle_comm_pins!`.
    let idle = kiseki_board::build_options::parse_comm_pin_idle(
        opt(OptionKey::CommPinIdle).as_deref().unwrap_or_default(),
    )
    .unwrap_or_else(|e| fail(format!("`comm-pin-idle`: {e}")));
    for w in kiseki_fw_support::tables::comm_pin_idle(
        &board,
        &mut res,
        &idle,
        opt(OptionKey::SpiBus).as_deref(),
    )
    .unwrap_or_else(|e| fail(format!("`comm-pin-idle`: board {}: {e}", board.id)))
    {
        println!("cargo::warning=board {}: {w}", board.id);
    }
    rs.push_str(&kiseki_fw_support::tables::driver_table_render(&res));
    // The transports the table routes a driver to: one cfg each, and
    // `drivers` (the task is built) with any. A transport no entry uses is
    // not built (its UART, timers, DMA streams or SPI bus are not taken;
    // a declared SPI bus is then opened by spi_open.rs).
    use kiseki_fw_support::tables::Route;
    let route = |r: Route| {
        res.motors
            .iter()
            .any(|m| m.driver.is_some_and(|e| e.route == r))
    };
    for c in [
        "drivers",
        "driver_uart",
        "driver_lines",
        "driver_spi",
        "driver_spi_hw",
    ] {
        println!("cargo::rustc-check-cfg=cfg({c})");
    }
    let (uart, lines, spi) = (route(Route::Uart), route(Route::Line), route(Route::Spi));
    if uart || lines || spi {
        println!("cargo::rustc-cfg=drivers");
    }
    if spi {
        println!("cargo::rustc-cfg=driver_spi");
        if res.driver_spi.as_ref().is_some_and(|b| b.periph.is_some()) {
            println!("cargo::rustc-cfg=driver_spi_hw");
        }
    }
    rs.push_str(&kiseki_fw_support::tables::driver_spi_render(&res));
    // A declared bus no task drives is opened all the same (spi_open.rs).
    println!("cargo::rustc-check-cfg=cfg(spi_open)");
    if let Some(b) = kiseki_fw_support::tables::spi_bus_open(
        &board,
        &mut res,
        opt(OptionKey::SpiBus).as_deref(),
        has_accel,
        family,
    )
    .unwrap_or_else(|e| fail(format!("`spi-bus`: board {}: {e}", board.id)))
    {
        if let Some(pb) = &eddy_probe
            && let Some(p) = [&b.sck, &b.miso, &b.mosi]
                .into_iter()
                .find(|p| **p == pb.scl || **p == pb.sda)
        {
            fail(format!(
                "board {}: the SPI bus {} and the I2C bus (`i2c-bus`) both use {p}",
                board.id, b.name
            ));
        }
        println!("cargo::rustc-cfg=spi_open");
        rs.push_str(&kiseki_fw_support::tables::spi_bus_open_render(&b));
    }
    rs.push_str(&kiseki_fw_support::tables::render(&res));
    rs.push_str(
        &kiseki_fw_support::chip::adc_parts(&mcu.chip, &res.adc)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id))),
    );
    // F4: the thermistor ADC (ADC1 or ADC3) from the pins (adc_parts has
    // refused a mix above).
    println!("cargo::rustc-check-cfg=cfg(f4_adc, values(\"adc1\", \"adc3\"))");
    if family == Family::F4 {
        let (which, _) = kiseki_fw_support::chip::f4_thermistor_adc(&res.adc)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
        println!("cargo::rustc-cfg=f4_adc=\"{}\"", which.cfg());
    }
    // H7: the thermistor ADC (ADC3 or ADC1 on the H723, ADC1 on the H743 and H750)
    // from the pins (adc_parts has refused a mix above).
    println!("cargo::rustc-check-cfg=cfg(h7_adc, values(\"adc1\", \"adc3\"))");
    if let Some(part) = h7_part {
        let (which, _) = kiseki_fw_support::chip::h7_thermistor_adc(part, &res.adc)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
        println!("cargo::rustc-cfg=h7_adc=\"{}\"", which.cfg());
    }
    // Driver lines and the UART driver bus: chip-family checks, the UART's
    // interrupt binding and its wiring cfg, only when an entry uses them.
    let sockets = res.motors.iter().any(|m| m.comm_pin.is_some() && !m.unused);
    if sockets {
        // The line is moved by timer-paced DMA to and from the GPIO port
        // (socket_bus.rs): the H723's DMA1/DMA2 reach the GPIO ports
        // (RM0468 Rev 3 Table 2, p. 106), and so do the H750's (AHB4
        // peripherals, RM0433 Rev 9 Table 3, p. 104); the G0's DMA does not
        // (RM0444 Rev 6 section 2.1, p. 58). The F103CB: one line, on PA12
        // (TIM1 and DMA1 channels 2/6, re-synchronised on TIM1_ETR;
        // socket_bus_f1.rs). The F103 high-density parts: any pins on ports
        // A to E (TIM6/TIM7 and DMA2, which reaches the GPIO ports through
        // the bus matrix, RM0008 Rev 21 section 3.1, p. 49;
        // socket_bus_f1hd.rs). The F4: any pins (TIM1/TIM8 and DMA2, which
        // reaches the GPIO ports; socket_bus_f4.rs).
        kiseki_fw_support::tables::socket_lines(&res, &mcu.chip)
            .unwrap_or_else(|e| fail(format!("board {}: {e}", board.id)));
    }
    if lines {
        println!("cargo::rustc-cfg=driver_lines");
    }
    println!(
        "cargo::rustc-check-cfg=cfg(driver_bus_wiring, values(\"resistor\", \"half_duplex_tx\", \"half_duplex_rx\"))"
    );
    if let Some(b) = res.driver_bus.as_ref().filter(|_| uart) {
        let wiring = match b.wiring {
            kiseki_fw_support::tables::BusWiring::Resistor { .. } => "resistor",
            kiseki_fw_support::tables::BusWiring::HalfDuplexTx(_) => "half_duplex_tx",
            kiseki_fw_support::tables::BusWiring::HalfDuplexRx(_) => "half_duplex_rx",
        };
        println!("cargo::rustc-cfg=driver_bus_wiring=\"{wiring}\"");
        // The G0: any wiring on its USARTs. The F103: the single wire on a
        // USART's own TX pin only (driver_bus.rs `F1HalfDuplex`; the
        // driver table has refused the rest).
        let irq = match family {
            Family::G0 => kiseki_fw_support::tables::stm32g0_usart_irq(&b.periph),
            Family::F1 => match &b.wiring {
                kiseki_fw_support::tables::BusWiring::HalfDuplexTx(tx) => {
                    kiseki_fw_support::tables::stm32f103_usart_tx(&b.periph, tx)
                }
                _ => None,
            },
            _ => None,
        }
        .unwrap_or_else(|| {
            fail(format!(
                "board {}: driver bus `{}` on {}: not a USART this build supports",
                board.id, b.name, b.periph
            ))
        });
        if family == Family::F1
            && let kiseki_fw_support::tables::BusWiring::HalfDuplexTx(tx) = &b.wiring
        {
            let Some((port, n)) = kiseki_fw_support::tables::port_pin(tx) else {
                fail(format!("driver bus pin {tx} is not a GPIO pin"))
            };
            let _ = writeln!(
                rs,
                "/// The driver bus USART's registers (its transmitter is enabled by\n/// `driver_bus::F1HalfDuplex`).\npub const DRIVER_UART_REGS: embassy_stm32::pac::usart::Usart = embassy_stm32::pac::{};\n\
                 /// The driver bus pin as (port, pin), port A = 0.\npub const DRIVER_UART_PIN: (u8, u8) = ({port}, {n});\n\
                 /// The driver bus line is driven high between datagrams (board `idle \"driven\"`).\npub const DRIVER_UART_DRIVEN: bool = {};",
                b.periph, b.driven
            );
        }
        println!("cargo::rustc-cfg=driver_uart");
        let _ = writeln!(
            rs,
            "embassy_stm32::bind_interrupts!(pub struct DriverIrqs {{ {irq} => embassy_stm32::usart::BufferedInterruptHandler<embassy_stm32::peripherals::{}>; }});",
            b.periph
        );
    }
    // Load cell (`load-cell`: the board resource the printer config's
    // `load-cell` node names): the HX711 reader task on its two pins
    // (`load_cell.rs`). Without the option nothing of it is built.
    println!("cargo::rustc-check-cfg=cfg(load_cell)");
    if let Some(name) = opt(OptionKey::LoadCell) {
        let Some(kiseki_board::model::ResourceKind::LoadCell(lc)) =
            board.resource(&name).map(|r| &r.kind)
        else {
            fail(format!(
                "`load-cell \"{name}\"`: board {} has no load-cell named `{name}`",
                board.id
            ))
        };
        for (what, pin) in [("sck", &lc.sck), ("dout", &lc.dout)] {
            if kiseki_fw_support::tables::port_pin(pin.as_str()).is_none() {
                fail(format!(
                    "load-cell `{name}`: {what} {} is not a GPIO pin",
                    pin.as_str()
                ));
            }
        }
        let pull = match lc.dout_pull {
            kiseki_board::model::Pull::None => "None",
            kiseki_board::model::Pull::Up => "Up",
            kiseki_board::model::Pull::Down => "Down",
        };
        println!("cargo::rustc-cfg=load_cell");
        let _ = writeln!(
            rs,
            "/// The load cell's name, PD_SCK and DOUT pins (log).
pub const LOAD_CELL: (&str, &str, &str) = (\"{name}\", \"{sck}\", \"{dout}\");
             /// Takes the load cell's PD_SCK (output, low) and DOUT (input) pins.
macro_rules! load_cell_parts {{ ($p:ident) => {{ crate::load_cell::Pins::new($p.{sck}, $p.{dout}, embassy_stm32::gpio::Pull::{pull}) }}; }}
pub(crate) use load_cell_parts;",
            sck = lc.sck.as_str(),
            dout = lc.dout.as_str(),
        );
    }
    // The status LED belongs to the firmware (never an exposed pin).
    println!("cargo::rustc-check-cfg=cfg(status_led)");
    if let Some((led_pin, led_active_low, _, led_steady)) = &led {
        let Some((led_port, led_n)) = kiseki_fw_support::tables::port_pin(led_pin) else {
            fail(format!("status LED pin {led_pin} is not a GPIO pin"))
        };
        println!("cargo::rustc-cfg=status_led");
        let _ = writeln!(
            rs,
            "/// Takes the status LED pin (inactive).\nmacro_rules! status_led {{ ($p:ident) => {{ Some(crate::hal::OutPin::new($p.{led_pin}, {led_active_low})) }}; }}\npub(crate) use status_led;\n\
             /// Status LED as (port, pin, level that lights it), for the panic handler.\npub const STATUS_LED_ON: (u8, u8, bool) = ({led_port}, {led_n}, {});\n\
             /// Normal operation keeps the status LED on (board `led` `normal=\"steady\"`).\npub const STATUS_LED_STEADY: bool = {led_steady};",
            !led_active_low
        );
    } else {
        let _ = writeln!(
            rs,
            "/// No status LED: nothing to take.\nmacro_rules! status_led {{ ($p:ident) => {{ None::<crate::hal::OutPin> }}; }}\npub(crate) use status_led;\n/// No status LED.\npub const STATUS_LED_STEADY: bool = false;"
        );
    }
    write(&out.join("board.rs"), &rs);
}

/// `bootloader`: `none` or `<kind>@<offset>` (offset decimal or 0x hex).
fn write(path: &Path, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        fail(format!("cannot write {}: {e}", path.display()));
    }
}

/// The optimisation level must fit the board's flash size (ksk-184d):
/// level 2 (`--release`) above [`SMALL_FLASH_KIB`], `s` (`--profile
/// release-small`) at or below; `cargo fw` picks the profile. The
/// `opt-level` option names the level an experiment expects instead (`2`,
/// `s`, `z`): `cargo fw build ... --set opt-level=z` sets it and the
/// profile's level together.
/// Debug builds are not checked.
fn check_opt_level(opts: &BuildOptions, board: &str, flash_kib: u32) {
    let built = std::env::var("OPT_LEVEL").unwrap_or_default();
    let small = flash_kib <= SMALL_FLASH_KIB;
    println!("cargo::rustc-check-cfg=cfg(small_flash)");
    if small {
        println!("cargo::rustc-cfg=small_flash");
    }
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        return;
    }
    let (want, why) = match opts.get(OptionKey::OptLevel).map(str::to_string) {
        Some(v) if ["2", "s", "z"].contains(&v.as_str()) => (v, "--set opt-level".to_string()),
        Some(v) => fail(format!("--set opt-level={v}: expected 2, s or z")),
        None if small => ("s".into(), format!("{flash_kib} KiB flash")),
        None => ("2".into(), format!("{flash_kib} KiB flash")),
    };
    if built != want {
        fail(format!(
            "board {board}: optimisation level {built} built, {want} expected ({why}).\n\
             Build it with `cargo fw build`: it picks the profile"
        ));
    }
    println!("cargo::warning=optimisation level {built} ({why}; motion evaluator at 2)");
}

/// Flash size budget (ksk-184d): the link fails when the image (text,
/// rodata and the .data load image) uses more than this percentage of
/// the FLASH region, so growth shows when it happens.
const SIZE_BUDGET_PCT: u32 = 85;

/// Images with a budget of their own instead of [`SIZE_BUDGET_PCT`]:
/// (board id, eddy probe bus built, percentage).
const SIZE_BUDGET_EXCEPTIONS: &[(&str, bool, u32)] = &[
    // EBB36, every image: 95 % (user decision 2026-12-06: empty flash on
    // the small toolhead board is of no use; the accelerometer driver has
    // to fit beside the eddy probe), 96 % since 2026-12-20 (user
    // decision: the keepalive-lost diagnostics took the image with the
    // eddy probe and the accelerometer from 116 416 to 117 828 bytes,
    // 95.9 %; 117 184 with the `LinkStats` encoder written by hand).
    // Both rows below.
    ("btt-ebb36-v1.2", false, 96),
    // EBB36 with the eddy probe: 107 628 of 122 880 bytes (87.6 %,
    // 2026-11-28); 111 932 (91.1 %) on 2026-11-29 with the transmit fix
    // (+1.5 KiB) and the tick from SRAM (+0.8 KiB: long-branch thunks and
    // the copy), raised 90 -> 92 (PROPOSED); 112 848 (91.8 %) after the
    // session-bounded transmit wait (+0.9 KiB, review round 4): 92 kept,
    // 245 bytes left. 114 560 (93.2 %) with contexts step 3: budget
    // switched off for this image (100 = only the FLASH region limits
    // it; user decision 2026-11-29: leave its size alone for now, even to
    // the point of not fitting; sorted out later, bean ksk-01vg).
    // 2026-12-05 (ksk-npum): 104 192 bytes (84.8 %) with logging off, the
    // new default: inside 85 % by 256 bytes; whether this exception goes
    // is open (bean ksk-k1u0). 2026-12-06: 95 % like every EBB36 image
    // (user decision), in place of the switched-off budget; 96 % since
    // 2026-12-20 (above).
    ("btt-ebb36-v1.2", true, 96),
    // Sovol Zero toolhead, every image: 92 % (user decision 2026-12-11,
    // K-639): with its extruder line built, the image with both sensors
    // is 109 936 bytes (89.5 %): the line and the driver task about
    // 3.6 KiB, motor E's step code about 4 KiB.
    ("sovol-zero-toolhead", false, 92),
    ("sovol-zero-toolhead", true, 92),
    // Sovol SV06 ACE toolhead: 90 % (user decision 2026-12-22, K-919), for
    // its accelerometer beside the load cell.
    ("sovol-sv06-ace-toolhead", false, 90),
];

/// `tick-in-ram`: the functions run from SRAM, as (name for the link
/// error, input-section pattern). Each pattern names one function by its
/// v0-mangled path (length-prefixed identifiers: `13start_segment` is
/// exactly `start_segment`), wildcards only for the crate disambiguators,
/// generic arguments and the `.text.unlikely.` prefix of `#[cold]` ones. Every one must match (an ASSERT per
/// entry), so a rename or an inlined function fails the link instead of
/// silently running from flash.
const RAMTEXT_FUNCTIONS: &[(&str, &str)] = &[
    ("SysTick", ".text.SysTick"),
    (
        "motion::start_segment",
        ".text*._R*14kiseki_fw_core6motion13start_segment*",
    ),
    (
        "motion::segment_done",
        ".text*._R*14kiseki_fw_core6motion12segment_done*",
    ),
];

/// `tick-in-ram`, burst step output only (the default): the burst's
/// out-of-line step path.
const RAMTEXT_BURST: &[(&str, &str)] = &[
    (
        "motion::step_out",
        ".text*._R*14kiseki_fw_core6motion8step_out*",
    ),
    (
        "BoardHal::emit_pending",
        ".text*._R*15kiseki_fw_stm32*8BoardHal12emit_pending",
    ),
    (
        "step::pulse_run_one",
        ".text*._R*17kiseki_fw_support4step13pulse_run_one*",
    ),
];

/// `tick-in-ram`, burst step output on several STEP ports: the
/// several-port slot loop is inlined into `emit_pending` (no
/// `pulse_run_one`: the single-port loop is not built).
const RAMTEXT_BURST_PORTS: &[(&str, &str)] = &[
    (
        "motion::step_out",
        ".text*._R*14kiseki_fw_core6motion8step_out*",
    ),
    (
        "BoardHal::emit_pending",
        ".text*._R*15kiseki_fw_stm32*8BoardHal12emit_pending",
    ),
];

/// `tick-in-ram`, burst on several STEP ports: functions placed in RAM if
/// the compiler keeps them out of line, with no check that they exist
/// (they are inlined into `emit_pending` today; `fw/check-tick-code.sh`
/// fails an `emit_pending` that calls anything on these images).
const RAMTEXT_BURST_PORTS_OUT_OF_LINE: &[&str] = &[".text*._R*17kiseki_fw_support4step9pulse_run*"];

/// `tick-in-ram` with `step-output "precise-ring"`: the step event
/// interrupt (TIM2, `RingPlayer::service` inlined into it) and the motion
/// tick's out-of-line ring functions (the hand-over with `Merger::stage`
/// inlined, the merge at the tick's end, the reciprocal update on a speed
/// change). The bench's lateness note and the capped run's return stay
/// in flash: statistics and rare.
const RAMTEXT_RING: &[(&str, &str)] = &[
    ("TIM2", ".text.TIM2"),
    (
        "motion::step_timed_out",
        ".text*._R*14kiseki_fw_core6motion14step_timed_out*",
    ),
    (
        "step_event_ring::Merger::tick_end",
        ".text*._R*17kiseki_fw_support15step_event_ring*6Merger*8tick_end*",
    ),
    (
        "step_interval::recip_change",
        ".text*._R*17kiseki_fw_support13step_interval12recip_change*",
    ),
];

/// The driven motors 0..8 of the motor table (mask; the group merger's
/// `driven`).
fn driven_mask(res: &kiseki_fw_support::tables::Resources) -> u8 {
    res.motors
        .iter()
        .take(8)
        .enumerate()
        .filter(|(_, m)| !m.unused)
        .fold(0u8, |a, (i, _)| a | (1 << i))
}

/// Per motor group, its members' DIR ports (`motor_group::group_dir_ports`,
/// as `precise_ring.rs` computes it from the image's words).
fn group_dirs(res: &kiseki_fw_support::tables::Resources, groups: &[u8; 4]) -> [u8; 4] {
    let mut ports = [0u8; 8];
    for (p, m) in ports.iter_mut().zip(&res.motors) {
        *p = kiseki_fw_support::tables::port_pin(&m.dir.pin).map_or(0xFF, |(port, _)| port);
    }
    kiseki_fw_support::motor_group::group_dir_ports(&ports, groups)
}

/// A motor group image's precise-ring path (`cfg(motor_groups)`): as
/// [`RAMTEXT_RING`] with the group merger's merge in place of `Merger`'s.
const RAMTEXT_GROUP_RING: &[(&str, &str)] = &[
    ("TIM2", ".text.TIM2"),
    (
        "motion::step_timed_out",
        ".text*._R*14kiseki_fw_core6motion14step_timed_out*",
    ),
    (
        "motor_group::GroupMerger::tick_end",
        ".text*._R*17kiseki_fw_support11motor_group*11GroupMerger*8tick_end*",
    ),
    (
        "step_interval::recip_change",
        ".text*._R*17kiseki_fw_support13step_interval12recip_change*",
    ),
];

/// Which step path `tick-in-ram` places.
#[derive(Clone, Copy)]
enum StepPath {
    Burst,
    BurstPorts,
    Ring,
    GroupRing,
}

/// The `.kiseki_ramtext` output section: [`RAMTEXT_FUNCTIONS`] in order,
/// each between two symbols an ASSERT checks; VMA at the start of RAM,
/// load image in FLASH between the vector table and `.text` (counted by
/// the size budget like all other flash). With no driven motor the step
/// path's lists are left out (the compiler drops those functions).
fn ramtext_sections(path: StepPath, motors: bool) -> String {
    let mut body = String::new();
    let mut checks = String::new();
    let step_path: &[(&str, &str)] = match (motors, path) {
        (false, _) => &[],
        (true, StepPath::Ring) => RAMTEXT_RING,
        (true, StepPath::GroupRing) => RAMTEXT_GROUP_RING,
        (true, StepPath::Burst) => RAMTEXT_BURST,
        (true, StepPath::BurstPorts) => RAMTEXT_BURST_PORTS,
    };
    let list = RAMTEXT_FUNCTIONS.iter().chain(step_path);
    for (i, (name, pat)) in list.enumerate() {
        let _ = write!(
            body,
            "    __ramtext_{i} = .;\n    *({pat})\n    __ramtext_{i}_end = .;\n"
        );
        let _ = writeln!(
            checks,
            "ASSERT(__ramtext_{i}_end > __ramtext_{i}, \"tick-in-ram: {name} not found (renamed or inlined?); update RAMTEXT_FUNCTIONS in build.rs\");"
        );
    }
    if motors && matches!(path, StepPath::BurstPorts) {
        for pat in RAMTEXT_BURST_PORTS_OUT_OF_LINE {
            let _ = writeln!(body, "    *({pat})");
        }
    }
    format!(
        "SECTIONS\n{{\n  .kiseki_ramtext : ALIGN(4)\n  {{\n    __sramtext = .;\n{body}    . = ALIGN(4);\n    __eramtext = .;\n  }} > RAM AT> FLASH\n}}\n\
         INSERT BEFORE .text;\n\
         __siramtext = LOADADDR(.kiseki_ramtext);\n\
         _stext = ALIGN(__siramtext + SIZEOF(.kiseki_ramtext), ALIGNOF(.text));\n{checks}\
         ASSERT(__siramtext == ADDR(.vector_table) + SIZEOF(.vector_table), \"tick-in-ram: load image not right after the vector table\");\n\
         ASSERT(__sramtext == ORIGIN(RAM), \"tick-in-ram: RAM code not at the start of RAM\");\n"
    )
}

fn size_budget(
    opts: &BuildOptions,
    out: &Path,
    board: &str,
    eddy_probe: bool,
    debug_log: bool,
    flash_len: u32,
) {
    let pct = SIZE_BUDGET_EXCEPTIONS
        .iter()
        .find(|(b, p, _)| *b == board && *p == eddy_probe)
        .map_or(SIZE_BUDGET_PCT, |e| e.2);
    // Logging opted in on a small board (a debug image: the debug path of
    // the user decision 2026-12-05): not held to the budget. PROPOSED in
    // ksk-npum, not decided by the user.
    let pct = if debug_log { 100 } else { pct };
    // Experiments only (an image to measure that is over its budget).
    let pct = match opts.get(OptionKey::SizeBudgetPct) {
        Some(v) => v
            .parse()
            .ok()
            .filter(|p| (1..=100).contains(p))
            .unwrap_or_else(|| fail(format!("--set size-budget-pct={v}: expected 1..=100"))),
        None => pct,
    };
    let budget = u64::from(flash_len) * u64::from(pct) / 100;
    let x = format!(
        "/* Generated by build.rs: flash size budget of {board} (eddy probe bus: {eddy_probe}). */\n\
         ASSERT(__sidata + (__edata - __sdata) - ORIGIN(FLASH) <= {budget}, \
         \"flash size budget: image above {pct} % of the FLASH region ({budget} of {flash_len} bytes; fw/kiseki-fw-stm32/build.rs SIZE_BUDGET_PCT, fw/README.md)\");\n"
    );
    write(&out.join("size_budget.x"), &x);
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
