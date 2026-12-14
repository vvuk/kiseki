// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Board mode: `cargo fw build <board> --board [--config-node KDL]...` builds
//! a printer config made in memory, one device `main` on the board with its
//! first link, plus the `--config-node` layers
//! (`docs/board-mode-config-proposal.md` section 2). From the loaded view on
//! it is printer-config mode ([`crate::printer::plan_view`]): one derivation,
//! so a board-mode image and a printer config with the same device carry
//! the same options and the same build hash.

use crate::args::Args;
use crate::plan::{Plan, Where};
use kiseki_board::{Board, DeviceChoices};
use kiseki_config::{DEVICE_CHILD_NAMES, LoadOptions, PrinterConfig};
use kiseki_kdl::Ctx;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The name of the generated base in diagnostics and `print`.
pub const BASE_NAME: &str = "board mode config";

/// The device's name in board mode (fixed, user decision 2026-12-02).
pub const DEVICE: &str = "main";

/// One `device "main"` child: its key (name, and the jumper's name), its
/// text and where it came from.
struct Child {
    key: (String, Option<String>),
    text: String,
    from: String,
    /// The layer it came from (0: the base; the test config's layer is 1).
    layer: usize,
}

/// The config board mode builds: the generated base (with the device
/// children of every layer merged in) and each layer's remaining top-level
/// nodes, in order, as `(name, text)`.
#[derive(Clone, Debug)]
pub struct BoardConfig {
    /// `(name for diagnostics, KDL text)`; the first is the base.
    pub layers: Vec<(PathBuf, String)>,
}

impl BoardConfig {
    /// The config as `print` shows it: every layer with its name.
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
/// path and its text with the header blanked; one layer, in which a device
/// child given twice is an error) and the `--config-node` values.
pub fn board_config(
    board: &Board,
    test_layer: Option<&(PathBuf, String)>,
    values: &[String],
    cwd: &Path,
) -> Result<BoardConfig, String> {
    let mut children = vec![Child {
        key: ("link".into(), None),
        text: link_node(board)?,
        from: "the board's first link".into(),
        layer: 0,
    }];
    let mut layers = Vec::new();
    let mut own_probe = false;
    let mut inputs: Vec<(PathBuf, String, bool)> = test_layer
        .iter()
        .map(|(n, t)| (n.clone(), t.clone(), true))
        .collect();
    for (i, v) in values.iter().enumerate() {
        let (name, src) = read_value(i + 1, v, cwd)?;
        inputs.push((name, src, false));
    }
    for (li, (name, src, one_layer)) in inputs.into_iter().enumerate() {
        let mut ctx = Ctx::new(&name, &src);
        let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
            return Err(kiseki_kdl::Error(ctx.errors).to_string());
        };
        let mut rest = src.clone();
        for node in doc.nodes() {
            let n = node.name().value();
            let span = node.span();
            let origin = ctx.origin(span.offset());
            if matches!(n, "device" | "format-version" | "include") {
                return Err(format!(
                    "{origin}: `{n}` is not taken by --config-node: board mode makes the device; \
                     for more, write a printer config and use `<printer.kdl> --device <name>`"
                ));
            }
            if n == "eddy-probe" {
                own_probe = true;
            }
            if !DEVICE_CHILD_NAMES.contains(&n) {
                if !matches!(
                    n,
                    "i2c-bus"
                        | "spi-bus"
                        | "eddy-probe"
                        | "neopixel"
                        | "accelerometer"
                        | "stepper-mirror"
                        | "remove"
                ) {
                    return Err(format!(
                        "{origin}: `{n}` is not a node of a firmware build: board mode takes the device's \
                         children (link, jumper, bootloader, flash-kib, host-loss-timeout, \
                         heat-without-watchdog, merge-tolerance, max-clock-uncertainty-us, firmware) and `i2c-bus` and `spi-bus` (build the bus in), `eddy-probe`, `neopixel`, `accelerometer` and `stepper-mirror` (its `stepper` names a board motor)"
                    ));
                }
                continue;
            }
            let end = (span.offset() + span.len()).min(src.len());
            let text = src[span.offset()..end]
                .trim()
                .trim_end_matches(';')
                .trim_end()
                .to_string();
            let sub = (n == "jumper")
                .then(|| {
                    node.entries()
                        .iter()
                        .find(|e| e.name().is_none())
                        .and_then(|e| e.value().as_string().map(str::to_string))
                })
                .flatten();
            let c = Child {
                layer: li + 1,
                key: (n.to_string(), sub),
                text,
                from: format!(
                    "{}:{}",
                    origin
                        .file
                        .display()
                        .to_string()
                        .replace(char::is_control, "?"),
                    origin.line
                ),
            };
            match children.iter().position(|o| o.key == c.key) {
                Some(p) => {
                    if one_layer && children[p].layer == c.layer {
                        return Err(format!(
                            "{origin}: duplicate `{n}` (also at {}): a test config states each node once",
                            children[p].from
                        ));
                    }
                    // the generated base link is meant to be replaced
                    if p > 0 {
                        let _ = writeln!(
                            kiseki_term::stderr(),
                            "warning: `{n}` at {} replaces the one from {} (the whole node, not merged: \
                         put everything in one `{n}` node)",
                            c.from,
                            children[p].from
                        );
                    }
                    children[p] = c;
                }
                None => children.push(c),
            }
            // and the node's `;` terminator, if the span stops before it
            let after = &src[end..];
            let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
            let end = if after[ws..].starts_with(';') {
                end + ws + 1
            } else {
                end
            };
            blank(&mut rest, span.offset(), end);
        }
        layers.push((name, rest));
    }
    let mut base = format!(
        "format-version 1\ndevice \"{DEVICE}\" board=\"{}\" {{\n",
        board.id
    );
    for c in &children {
        base.push_str(&format!("    {} // {}\n", c.text, c.from));
    }
    base.push_str("}\n");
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
    let dir = board_file
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let opts = LoadOptions {
        board_dirs: vec![dir],
        include_dirs: Vec::new(),
    };
    let view = PrinterConfig::load_firmware_layers(at.cwd.join(BASE_NAME), &cfg.layers, &opts)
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
