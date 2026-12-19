// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Setup guidance methods: `setup.schema` (the schema files of
//! `kiseki-config` and `kiseki-board` as wire types) and
//! `setup.board_resources` (a board file's resources by kind). Both read
//! only: no device, no state; they answer in every daemon state.

use kiseki_api::setup_schema as api;
use kiseki_api::{ApiError, ErrorCode};
use kiseki_board::Board;
use kiseki_board::model::{
    Bootloader, BusKind, DriverKind, HeaderPinKind, LinkKind, Resource, ResourceKind,
};
use kiseki_kdl::schema::{Field, Repeat, Scalar, Schema, SchemaNode};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The schema of `kind`, parsed once.
pub fn schema(kind: api::SchemaKind) -> Result<&'static api::Schema, ApiError> {
    static PRINTER: OnceLock<Result<api::Schema, String>> = OnceLock::new();
    static BOARD: OnceLock<Result<api::Schema, String>> = OnceLock::new();
    let (cell, files) = match kind {
        api::SchemaKind::Printer => (&PRINTER, kiseki_config::SCHEMA),
        api::SchemaKind::Board => (&BOARD, kiseki_board::SCHEMA),
    };
    cell.get_or_init(|| {
        let files: Vec<(&Path, &str)> = files.iter().map(|(n, t)| (Path::new(*n), *t)).collect();
        Schema::parse_all(&files)
            .map(|s| to_api(kind, &s))
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| {
        ApiError::new(
            ErrorCode::Unavailable,
            format!("setup.schema: the schema does not parse: {e}"),
        )
    })
}

fn repeat(r: Repeat) -> api::Repeat {
    match r {
        Repeat::Single => api::Repeat::Single,
        Repeat::Keyed => api::Repeat::Keyed,
        Repeat::List => api::Repeat::List,
    }
}

fn field(f: &Field) -> api::Field {
    api::Field {
        name: f.name.clone(),
        ty: f.ty.clone(),
        kind: f.kind.clone(),
        unit: f.unit.clone(),
        default: f.default.as_ref().map(|d| match d {
            Scalar::Str(s) => serde_json::Value::from(s.as_str()),
            Scalar::Int(i) => serde_json::Value::from(*i),
            Scalar::Float(x) => serde_json::Value::from(*x),
            Scalar::Bool(b) => serde_json::Value::from(*b),
        }),
        options: (!f.options.is_empty()).then(|| f.options.clone()),
        range: f.range.map(|(lo, hi)| [lo, hi]),
        required: f.required,
        help: f.help.clone(),
        count: f.count,
        many: f.many,
        repeat: repeat(f.repeat),
    }
}

fn node(s: &Schema, n: &SchemaNode) -> api::SchemaNode {
    api::SchemaNode {
        name: n.name.clone(),
        parent: n.parent.clone(),
        repeat: repeat(n.repeat),
        help: n.help.clone(),
        doc: n.doc.clone(),
        args: n.args.iter().map(field).collect(),
        props: n.props.iter().map(field).collect(),
        values: n.values.iter().map(field).collect(),
        children: s.children_of(&n.path()).map(|c| c.name.clone()).collect(),
        example: n.example.clone(),
        required: n.required,
        open: n.open,
    }
}

/// The wire form of a parsed schema.
pub fn to_api(kind: api::SchemaKind, s: &Schema) -> api::Schema {
    api::Schema {
        kind,
        version: s.version.clone(),
        nodes: s.nodes.iter().map(|n| node(s, n)).collect(),
    }
}

/// The resources of board `id`, found in `dirs` (the printer config's
/// board search, in order).
pub fn board_resources(dirs: &[PathBuf], id: &str) -> Result<api::BoardResources, ApiError> {
    if let Some(why) = kiseki_config::search::bad_board_id(id) {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("setup.board_resources: the board id `{id}` {why}"),
        ));
    }
    let (path, _) = kiseki_config::search::find_board(id, dirs).map_err(|looked| {
        ApiError::new(
            ErrorCode::NotFound,
            format!(
                "setup.board_resources: no board `{id}` in {}",
                kiseki_config::search::show_dirs(&looked)
            ),
        )
    })?;
    let b = Board::load_with_search_path(&path, dirs).map_err(|e| {
        ApiError::new(
            ErrorCode::Refused,
            format!("setup.board_resources: the board file does not load:\n{e}"),
        )
    })?;
    Ok(resources(&b, &path))
}

fn one(r: &Resource, connector: Option<&String>) -> api::BoardResource {
    api::BoardResource {
        name: r.name.clone(),
        kind: r.kind.node_type().to_string(),
        connector: connector.cloned(),
        pin: r.kind.pin().map(|p| p.as_str().to_string()),
    }
}

/// The wire form of a loaded board.
pub fn resources(b: &Board, path: &Path) -> api::BoardResources {
    let family = kiseki_board::build_target::ChipFamily::of_chip(&b.mcu.chip);
    let (bootloader, bootloader_offset) = match &b.mcu.bootloader {
        Bootloader::None => ("none".to_string(), 0),
        Bootloader::Kind { kind, offset } => (kind.clone(), *offset),
    };
    let mut out = api::BoardResources {
        id: b.id.clone(),
        path: path.display().to_string(),
        name: b.info.name.clone(),
        vendor: b.info.vendor.clone(),
        revision: b.info.revision.clone(),
        simulated: b.info.simulated,
        mcu: api::BoardMcu {
            chip: b.mcu.chip.clone(),
            target: family.map(|f| f.target().to_string()),
            family: family.map(|f| f.name().to_string()),
            bootloader,
            bootloader_offset,
            flash_kib: b.mcu.flash_kib,
        },
        links: b
            .links
            .iter()
            .map(|l| api::BoardLink {
                name: l.name.clone(),
                kind: match l.kind {
                    LinkKind::Usb { .. } => "usb",
                    LinkKind::Can { .. } => "can",
                    LinkKind::Uart(_) => "uart",
                }
                .to_string(),
                connector: l.connector.clone(),
            })
            .collect(),
        steppers: Vec::new(),
        heaters: Vec::new(),
        pwm_outputs: Vec::new(),
        thermistors: Vec::new(),
        rtds: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        leds: Vec::new(),
        neopixels: Vec::new(),
        accelerometers: Vec::new(),
        storage: Vec::new(),
        buses: b
            .buses
            .iter()
            .map(|x| api::BoardBus {
                name: x.name.clone(),
                kind: match x.kind {
                    BusKind::Uart { .. } => "uart-bus",
                    BusKind::Spi { .. } => "spi-bus",
                    BusKind::I2c { .. } => "i2c-bus",
                }
                .to_string(),
            })
            .collect(),
        eddy_probes: b
            .eddy_probes
            .iter()
            .map(|p| api::BoardResource {
                name: p.name.clone(),
                kind: "eddy-probe".into(),
                connector: None,
                pin: None,
            })
            .collect(),
        jumpers: b
            .jumpers
            .iter()
            .map(|j| api::BoardJoin {
                name: j.name.clone(),
                connects: j.connects.clone(),
                to: j.to.clone(),
            })
            .collect(),
        headers: Vec::new(),
    };
    for r in &b.resources {
        match &r.kind {
            ResourceKind::Stepper(s) => {
                let d = s.driver.as_ref();
                out.steppers.push(api::BoardStepper {
                    name: r.name.clone(),
                    connector: s.connector.clone(),
                    also_connectors: s.also_connectors.clone(),
                    driver: d.and_then(|d| match d.kind {
                        DriverKind::Tmc2209 => Some("tmc2209".to_string()),
                        DriverKind::Tmc5160 => Some("tmc5160".to_string()),
                        DriverKind::Socket => None,
                    }),
                    uart_bus: d.and_then(|d| d.uart.as_ref()).map(|u| u.bus.clone()),
                    address: d.and_then(|d| d.uart.as_ref()).map(|u| u.address),
                    spi_bus: d.and_then(|d| d.spi.as_ref()).map(|s| s.bus.clone()),
                    sense_ohm: d.and_then(|d| d.sense_ohm),
                    diag: d
                        .and_then(|d| d.diag.as_ref())
                        .map(|g| g.pin.as_str().to_string()),
                    diag_jumper: d
                        .and_then(|d| d.diag.as_ref())
                        .and_then(|g| g.jumper.clone()),
                });
            }
            ResourceKind::Heater(p) => out.heaters.push(one(r, p.connector.as_ref())),
            ResourceKind::PwmOutput(p) => out.pwm_outputs.push(one(r, p.connector.as_ref())),
            ResourceKind::Thermistor(t) => out.thermistors.push(api::BoardThermistor {
                name: r.name.clone(),
                pin: t.pin.as_str().to_string(),
                pullup_ohm: t.pullup_ohm,
            }),
            ResourceKind::Input(i) => out.inputs.push(api::BoardInput {
                name: r.name.clone(),
                connector: i.connector.clone(),
                pin: i.pin.as_str().to_string(),
                pull: i.pull.as_str().to_string(),
                external_pull: i.external_pull.as_str().to_string(),
            }),
            ResourceKind::Output(_) => out.outputs.push(one(r, None)),
            ResourceKind::Led(_) => out.leds.push(one(r, None)),
            ResourceKind::Neopixel { .. } => out.neopixels.push(one(r, None)),
            ResourceKind::Eeprom(d) | ResourceKind::SdCard(d) => {
                out.storage.push(one(r, d.connector.as_ref()));
            }
            ResourceKind::Accelerometer(d) => {
                out.accelerometers.push(one(r, d.connector.as_ref()));
            }
            ResourceKind::Rtd(d) => out.rtds.push(one(r, d.connector.as_ref())),
            // The setup schema offers no load cell yet: written by hand.
            ResourceKind::LoadCell(_) => {}
            ResourceKind::Header(h) => out.headers.push(api::BoardHeader {
                name: r.name.clone(),
                label: h.label.clone(),
                pins: h
                    .pins
                    .iter()
                    .map(|p| {
                        let (kind, pin, label) = match &p.kind {
                            HeaderPinKind::Signal { pin, label, .. } => {
                                ("signal", Some(pin.as_str().to_string()), label.clone())
                            }
                            HeaderPinKind::Power(rail) => ("power", None, Some(rail.clone())),
                            HeaderPinKind::Gnd => ("gnd", None, None),
                            HeaderPinKind::Reset => ("reset", None, None),
                        };
                        api::BoardHeaderPin {
                            number: p.number,
                            kind: kind.to_string(),
                            pin,
                            label,
                        }
                    })
                    .collect(),
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn both_schemas_convert() {
        let p = schema(api::SchemaKind::Printer).unwrap();
        assert_eq!(p.kind, api::SchemaKind::Printer);
        assert!(p.nodes.iter().any(|n| n.name == "format-version"));
        let b = schema(api::SchemaKind::Board).unwrap();
        assert_eq!(b.kind, api::SchemaKind::Board);
    }

    #[test]
    fn skr_mini_resources() {
        let dirs = [root().join("configs/boards")];
        let r = board_resources(&dirs, "btt-skr-mini-e3-v3.0").unwrap();
        assert_eq!(r.mcu.chip, "STM32G0B1RE");
        assert_eq!(r.mcu.family.as_deref(), Some("g0"));
        let names: Vec<&str> = r.steppers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["X", "Y", "Z", "E"]);
        assert!(
            r.steppers
                .iter()
                .all(|s| s.driver.as_deref() == Some("tmc2209"))
        );
        assert!(r.heaters.iter().any(|h| h.name == "HE0"));
        assert!(r.thermistors.iter().any(|t| t.name == "TH0"));
        assert!(r.inputs.iter().any(|i| i.name == "X-STOP"));
        assert!(r.links.iter().any(|l| l.kind == "usb"));
    }

    /// A client that can write board files cannot make the read recurse
    /// without bound: a long `based-on` chain is a refusal naming the limit.
    #[test]
    fn a_very_long_based_on_chain_is_refused() {
        let d = std::env::temp_dir().join(format!("kiseki-res-chain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::copy(
            root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
            d.join("c0.board.kdl"),
        )
        .unwrap();
        for i in 1..=1000 {
            std::fs::write(
                d.join(format!("c{i}.board.kdl")),
                format!("format-version 1\nbased-on \"c{}\"\n", i - 1),
            )
            .unwrap();
        }
        let e = board_resources(std::slice::from_ref(&d), "c1000").unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(e.message.contains("chain too long"), "{}", e.message);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn unknown_and_bad_board_ids() {
        let dirs = [root().join("configs/boards")];
        let e = board_resources(&dirs, "no-such-board").unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        let e = board_resources(&dirs, "../boards/x").unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest);
    }
}

#[cfg(test)]
mod dump {
    /// Not a check: writes the JSON of both schemas and of the SKR Mini's
    /// resources to `$KISEKI_SETUP_JSON_DIR` (sample data for the web
    /// front end).
    #[test]
    #[ignore = "a tool: writes sample JSON"]
    fn write_json() {
        use super::*;
        let Some(dir) = std::env::var_os("KISEKI_SETUP_JSON_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let w = |name: &str, v: serde_json::Value| {
            std::fs::write(
                dir.join(name),
                serde_json::to_string_pretty(&v).unwrap() + "\n",
            )
            .unwrap();
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let p = schema(api::SchemaKind::Printer).unwrap();
        w("schema-printer.json", serde_json::to_value(p).unwrap());
        let b = schema(api::SchemaKind::Board).unwrap();
        w("schema-board.json", serde_json::to_value(b).unwrap());
        let r = board_resources(&[root.join("configs/boards")], "btt-skr-mini-e3-v3.0").unwrap();
        w(
            "board-resources-skr-mini.json",
            serde_json::to_value(r).unwrap(),
        );
    }
}
