// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `setup.firmware.status`: per device of the printer config on disk, the
//! firmware it needs, what the device ran at the last bring-up, whether
//! an image for that build is saved, and how it is flashed; whether the
//! daemon can run `ks-fw` and whether this computer can build firmware
//! (`docs/user/04a-building-on-another-machine.md`, "Through the daemon").

use crate::setup::{ConfigKind, OptionSummary};
use serde::{Deserialize, Serialize};

/// `setup.firmware.status`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FirmwareStatus {
    /// How the config file on disk stands now (it is loaded for this
    /// answer; `devices` is empty unless `ok`).
    pub config: ConfigKind,
    /// The config file (absolute): what `ks-fw --config` is given.
    pub config_path: String,
    /// Why there are no devices, when the config does not load (its
    /// first error), else `null`.
    pub problem: Option<String>,
    /// The daemon's `--board-dir`s and `--include-dir`s: a `ks-fw`
    /// command for this config needs the same.
    pub board_dirs: Vec<String>,
    /// See `board_dirs`.
    pub include_dirs: Vec<String>,
    /// The `ks-fw` the daemon runs for the request and import zips, if any.
    pub fw_tool: Option<String>,
    /// Where that `ks-fw` came from: `package` or `deploy` (beside the
    /// daemon in a release package or a deploy tree) or `option`
    /// (`--fw-tool`). A deploy's makes no build request and imports no
    /// images: it has no firmware source.
    pub fw_tool_from: Option<String>,
    /// The daemon runs from a release package (the commands are
    /// `ks-fw ...`; in a checkout `cargo fw ...` with the same arguments).
    pub package: bool,
    /// The deploy tree (`scripts/deploy.sh`) the daemon runs from
    /// (absolute), else `null` (also with `--fw-tool`): the commands are its `bin/ks-fw` with
    /// `--elf` and the device's `deployed_image`.
    #[serde(default)]
    pub deploy: Option<String>,
    /// The release whose saved images `ks-fw flash` uses
    /// (`firmware-builds/<release>/`); `null` in a checkout.
    pub release: Option<String>,
    /// The directory saved images are looked for in
    /// (`<data>/firmware-builds/<release>/`); `null` in a checkout.
    pub saved_dir: Option<String>,
    /// The daemon's data directory (`<data>` above, absolute), which it
    /// gives `ks-fw` as `KISEKI_DATA`: a `ks-fw flash` run by hand needs
    /// the same to find the saved images; `null` when not known.
    pub data_dir: Option<String>,
    /// Whether this computer looks able to build firmware (`cargo` on the
    /// daemon's `PATH` and the firmware sources present).
    pub toolchain: bool,
    /// What `toolchain` was decided on, one sentence.
    pub toolchain_note: String,
    /// The daemon simulates its devices (`--sim`).
    pub sim: bool,
    /// A device session is up (the `running` hashes are from it).
    pub session: bool,
    /// The devices of the config, in its order.
    pub devices: Vec<FwDevice>,
    /// The flash job running now, or the last one since the daemon
    /// started (`setup.flash.job` has its log).
    #[serde(default)]
    pub flash_job: Option<crate::setup_flash::FlashJob>,
}

/// One device's firmware.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FwDevice {
    /// The config's device name.
    pub name: String,
    /// Board id.
    pub board: String,
    /// The board file (absolute).
    pub board_file: String,
    /// The board's chip (`STM32G0B1RE`, `RP2040`).
    pub chip: String,
    /// The resolved bootloader: `none`, `katapult`, `sd-card`, ...
    pub bootloader: String,
    /// The board link the config uses (`usb`, `can`, `uart`).
    pub link: String,
    /// How the host reaches it, as text (`USB device \`main\``).
    pub transport: String,
    /// A CAN device's interface (`can0`), from the config; else `null`.
    pub can_interface: Option<String>,
    /// A CAN device's bus bit rate in bit/s, from the config; else `null`.
    pub can_bitrate: Option<u32>,
    /// Nothing to build: a simulated board or a `sim` link (`ks-fw`
    /// skips it).
    pub simulated: bool,
    /// The flash methods for this device, the one `ks-fw` chooses first;
    /// empty when there is none.
    pub methods: Vec<FlashMethod>,
    /// Why `ks-fw` has no method of its own for this board, when it has
    /// none (the alternatives, if any, are still in `methods`).
    pub no_method: Option<String>,
    /// The build hash the config implies (16 hex digits).
    pub expected: String,
    /// The firmware options the config derives, with where each came
    /// from.
    pub options: Vec<OptionSummary>,
    /// Why the config cannot be built as firmware for this device, if it
    /// cannot.
    pub unbuildable: Option<String>,
    /// The build hash the device reported at the last bring-up (16 hex
    /// digits); `null` when not known (no bring-up reached it).
    pub running: Option<String>,
    /// The image id it reported (eight hex digits), if any.
    pub image_id: Option<String>,
    /// `running` equals `expected`; `null` when `running` is not known.
    pub matches: Option<bool>,
    /// The running session came up although the device reported another
    /// build than the config applied then needed (`serve
    /// --allow-firmware-mismatch`): applying the config changes nothing,
    /// only a flash does.
    pub mismatch_allowed: bool,
    /// What differs, when the bring-up said (a refused bring-up's
    /// reason), else `null`.
    pub why: Option<String>,
    /// An image for this build is saved (`<saved_dir>/<board>-<device>-
    /// <hash>.elf`). `ks-fw flash` still compares its full key before
    /// using it.
    pub saved_image: bool,
    /// The saved image as `firmware-builds/<release>/<file>`, if saved.
    pub saved_path: Option<String>,
    /// When it was imported (its key's `info imported`), if it was.
    pub imported: Option<String>,
    /// The device's image in the deploy tree's `fw/` (absolute), when
    /// there is one by name (`<deployed config>-<device>.elf`). Whether it
    /// is this build is compared by `ks-fw` when it is flashed.
    #[serde(default)]
    pub deployed_image: Option<String>,
    /// Why the daemon cannot flash this device itself
    /// (`setup.flash.start`); `null`: it can, as far as the config, the
    /// method and the image tell (the printer's state is checked at the
    /// start).
    #[serde(default)]
    pub flash_refusal: Option<String>,
}

/// A way to flash one device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlashMethod {
    /// `katapult-usb`, `katapult-can`, `katapult-uart`, `rp2040-rom`,
    /// `uf2-copy`, `probe-rs`.
    pub id: String,
    /// `ks-fw`'s own choice for this board and link (else an
    /// alternative, named with `--flash-method` or a flag).
    pub auto: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_round_trips() {
        let s = FirmwareStatus {
            config: ConfigKind::Ok,
            config_path: "/p.kdl".into(),
            problem: None,
            board_dirs: vec![],
            include_dirs: vec![],
            fw_tool: Some("/bin/ks-fw".into()),
            fw_tool_from: Some("option".into()),
            package: false,
            deploy: None,
            release: None,
            saved_dir: None,
            data_dir: None,
            toolchain: false,
            toolchain_note: "no cargo".into(),
            sim: true,
            session: true,
            flash_job: None,
            devices: vec![FwDevice {
                name: "main".into(),
                board: "b".into(),
                board_file: "/b.board.kdl".into(),
                chip: "STM32G0B1RE".into(),
                bootloader: "katapult".into(),
                link: "usb".into(),
                transport: "USB device `main`".into(),
                can_interface: None,
                can_bitrate: None,
                simulated: false,
                methods: vec![FlashMethod {
                    id: "katapult-usb".into(),
                    auto: true,
                }],
                no_method: None,
                expected: "0123456789abcdef".into(),
                options: vec![],
                unbuildable: None,
                running: None,
                image_id: None,
                matches: None,
                mismatch_allowed: false,
                why: None,
                saved_image: false,
                saved_path: None,
                imported: None,
                deployed_image: None,
                flash_refusal: None,
            }],
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["config"], "ok");
        assert_eq!(v["devices"][0]["methods"][0]["id"], "katapult-usb");
        assert_eq!(serde_json::from_value::<FirmwareStatus>(v).unwrap(), s);
    }
}
