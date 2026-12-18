//! The owner's machine configs (`configs/machines/`) load. Nothing else is
//! asserted: their values are tuned on the printers and change freely; the
//! representative configs they include are what the other tests pin.

use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn machine_configs_load() {
    let opts = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    };
    for name in [
        "bigfoot",
        "clawcar",
        "crankyfrank",
        "deadender",
        "skr-pico-bench",
    ] {
        let path = root().join(format!("configs/machines/{name}.kdl"));
        let r = PrinterConfig::load(&path, &opts);
        assert!(r.is_ok(), "{name}: {:?}", r.err());
    }
}
