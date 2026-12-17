// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Board mode: `cargo fw build --board <board> [--config-node KDL]...` builds
//! a printer config made in memory, one device `main` on the board with its
//! first link, plus the `--config-node` layers
//!. From the loaded view on
//! it is printer-config mode ([`crate::printer::plan_view`]): one derivation,
//! so a board-mode image and a printer config with the same device carry
//! the same options and the same build hash.

use crate::args::Args;
use crate::plan::{Plan, Where};
use kiseki_board::{Board, DeviceChoices};
use kiseki_config::{DEVICE_CHILD_NAMES, LoadOptions, PrinterConfig};
use kiseki_kdl::Ctx;
use std::path::{Path, PathBuf};

/// The name of the generated base in diagnostics and `plan`.
pub const BASE_NAME: &str = "board mode config";

/// The device's name in board mode (fixed, user decision 2026-12-02).
pub const DEVICE: &str = "main";

/// The config board mode builds: the generated base and each layer, in
/// order, as `(name, text)`.
#[derive(Clone, Debug)]
pub struct BoardConfig {
    /// `(name for diagnostics, KDL text)`; the first is the base.
    pub layers: Vec<(PathBuf, String)>,
}

impl BoardConfig {
    /// The config as `plan` shows it: every layer with its name.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        for (name, text) in &self.layers {
            if text.trim().is_empty() {
                continue;
            }
            s.push_str(&format!("    // {}\n", name.display()));
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                let l = l.trim_end();
                s.push_str(&format!("    {l}\n"));
            }
        }
        s
    }
}

/// The base config's link node: the board's first link, nothing else (no
/// `id=`: the image derives its id from the chip UID).
fn link_node(board: &Board) -> Result<String, String> {
    let dev = board
        .resolve(&DeviceChoices::default())
        .map_err(|e| format!("board {}: {e}", board.id))?;
    Ok(format!("link \"{}\"", dev.link.name))
}

/// Blank `range` of `src` (spaces, newlines kept) so offsets and lines of the
/// rest stay where they were.
pub(crate) fn blank(src: &mut String, start: usize, end: usize) {
    // byte for byte: a multi-byte char becomes as many spaces as it has
    // bytes, so every later offset of the same text still holds
    let tail: String = src[start..end]
        .bytes()
        .map(|b| if b == b'\n' { '\n' } else { ' ' })
        .collect();
    src.replace_range(start..end, &tail);
}

/// Read one `--config-node` value: its diagnostic name and its text.
fn read_value(i: usize, v: &str, cwd: &Path) -> Result<(PathBuf, String), String> {
    match v.strip_prefix('@') {
        Some("") => Err("--config-node @: a file name is needed after the @".to_string()),
        Some(f) => {
            let p = cwd.join(f);
            let text = std::fs::read_to_string(&p).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    format!(
                        "--config-node @{f}: no such file (relative to {})",
                        cwd.display()
                    )
                } else {
                    format!("--config-node @{f}: {e}")
                }
            })?;
            Ok((PathBuf::from(f), text))
        }
        None => Ok((PathBuf::from(format!("--config-node #{i}")), v.to_string())),
    }
}

/// The in-memory config of a board, a test config's body (`test_layer`: its
/// path and its text with the header blanked) and the `--config-node`
/// values. The base is the device `main` on the board with its first link
/// (and the board's eddy probe); each value is one more layer, merged on
/// it by the printer config's rule (`docs/config.md`, "Includes"). A
/// value's device children (`link`, `jumper`, `firmware`, ...) are written
/// bare and belong to the device ([`PrinterConfig::load_firmware_layers`]).
pub fn board_config(
    board: &Board,
    test_layer: Option<&(PathBuf, String)>,
    values: &[String],
    cwd: &Path,
) -> Result<BoardConfig, String> {
    let mut layers = Vec::new();
    let mut own_probe = false;
    let mut inputs: Vec<(PathBuf, String)> = test_layer.into_iter().cloned().collect();
    for (i, v) in values.iter().enumerate() {
        inputs.push(read_value(i + 1, v, cwd)?);
    }
    for (name, src) in inputs {
        let mut ctx = Ctx::new(&name, &src);
        let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
            return Err(kiseki_kdl::Error(ctx.errors).to_string());
        };
        for node in doc.nodes() {
            let n = node.name().value();
            let origin = ctx.origin(node.span().offset());
            if matches!(n, "device" | "format-version" | "include") {
                return Err(format!(
                    "{origin}: `{n}` is not taken by --config-node: board mode makes the device; \
                     for more, write a printer config and use `<printer.kdl> --device <name>`"
                ));
            }
            if n == "eddy-probe" {
                own_probe = true;
            }
            if !DEVICE_CHILD_NAMES.contains(&n)
                && !matches!(
                    n,
                    "i2c-bus"
                        | "spi-bus"
                        | "eddy-probe"
                        | "neopixel"
                        | "accelerometer"
                        | "stepper-mirror"
                        | "remove"
                )
            {
                return Err(format!(
                    "{origin}: `{n}` is not a node of a firmware build: board mode takes the device's \
                     children (link, jumper, bootloader, flash-kib, host-loss-timeout, \
                     heat-without-watchdog, merge-tolerance, max-clock-uncertainty-us, firmware) and `i2c-bus` and `spi-bus` (build the bus in), `eddy-probe`, `neopixel`, `accelerometer` and `stepper-mirror` (its `stepper` names a board motor)"
                ));
            }
        }
        layers.push((name, src));
    }
    let mut base = format!(
        "format-version 1\ndevice \"{DEVICE}\" board=\"{}\" {{\n    {} // the board's first link\n}}\n",
        board.id,
        link_node(board)?
    );
    // A probe the board declares is compiled in (user decision 2026-12-02),
    // with its bus declared (a bus is opened only when the config declares
    // it, user decision 2026-12-08: the printer `i2c-bus` takes the board
    // bus's name), unless a --config-node gives the eddy-probe node itself.
    if !own_probe {
        for p in &board.eddy_probes {
            base.push_str(&format!(
                "i2c-bus \"{1}\" from=\"{DEVICE}:{1}\" // the bus of the board's eddy-probe\n\
                 eddy-probe \"{0}\" from=\"{DEVICE}:{0}\" bus=\"{1}\" {{ }} // the board's eddy-probe\n",
                p.name, p.bus
            ));
        }
    }
    let mut all = vec![(PathBuf::from(BASE_NAME), base)];
    all.extend(layers);
    Ok(BoardConfig { layers: all })
}

/// Board mode's plan.
pub fn plan_board_config(
    args: &Args,
    at: &Where,
    board: &Board,
    board_file: &Path,
) -> Result<Plan, String> {
    let cfg = board_config(board, args.test_layer.as_ref(), &args.config_nodes, &at.cwd)?;
    // The board file's own directory, then the shipped boards: where its
    // id and its bases are looked for (`plan::bare_board_search`).
    let opts = LoadOptions {
        board_dirs: crate::plan::bare_board_search(board_file, &at.repo),
        include_dirs: Vec::new(),
        ..Default::default()
    };
    let view = PrinterConfig::load_firmware_layers(
        at.cwd.join(BASE_NAME),
        &cfg.layers,
        Some(DEVICE),
        &opts,
    )
    .map_err(|e| {
        format!(
            "the board mode config does not load:\n{e}\nthe config made:\n{}",
            cfg.describe()
        )
    })?;
    let link = view.devices[0].link.name.clone();
    let mut plan = crate::printer::plan_view(args, at, &view, 0, format!("{}-{link}", board.id))?;
    // No printer config names the device: the flash step finds it by its
    // id (or the flags), not by a config's path or interface.
    plan.flash.device = None;
    // the node's `interface=` is the user's statement and stays (the flash
    // step refuses a `--can-interface` that disagrees with it); none written
    // leaves `--can-interface` to say
    if plan.flash.can_interface.as_deref() == Some("") {
        plan.flash.can_interface = None;
    }
    plan.flash.config_path = None;
    plan.config = Some(cfg.describe());
    Ok(plan)
}
