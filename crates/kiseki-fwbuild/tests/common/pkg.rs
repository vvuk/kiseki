// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fake trees for the saved-image tests: a deployed tree, a release
//! package with a fake firmware source, a fake firmware ELF, a cargo
//! stand-in, and `ks-fw` run with the flash step's system paths private.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// The checkout this test binary was built in.
pub fn repo() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A deployed tree: `configs/boards` and the printer configs copied, no
/// `fw/`, no `Cargo.toml`.
pub fn deployed(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-fwbuild-elf-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for sub in ["configs/boards", "configs/printers"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
        for e in std::fs::read_dir(repo().join(sub)).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            // Not the local, untracked saved data.
            if name.ends_with(".kdl") && !name.ends_with(".saved-data.kdl") {
                std::fs::copy(e.path(), d.join(sub).join(e.file_name())).unwrap();
            }
        }
    }
    std::fs::canonicalize(d).unwrap()
}

/// A 32-bit ARM ELF: `bytes` at `start` (one `PT_LOAD`), `hash` written at
/// offset 16 and named by the build-identity symbol, as rustc's v0 mangling
/// names the firmware's `IMAGE_BUILD_HASH` static (`None`: no symbol table,
/// an image from before the identity), and the `IMAGE_ID` static (K-475)
/// at offset 24, unstamped (0).
pub fn firmware_elf(start: u32, len: usize, hash: Option<u64>) -> Vec<u8> {
    let mut bytes = vec![0x5Au8; len];
    if let Some(h) = hash {
        bytes[16..24].copy_from_slice(&h.to_le_bytes());
        bytes[24..28].fill(0);
    }
    let mut e = vec![0u8; 84];
    e[0..4].copy_from_slice(b"\x7fELF");
    e[4] = 1;
    e[5] = 1;
    e[6] = 1;
    e[16..18].copy_from_slice(&2u16.to_le_bytes());
    e[18..20].copy_from_slice(&40u16.to_le_bytes());
    e[20..24].copy_from_slice(&1u32.to_le_bytes());
    e[28..32].copy_from_slice(&52u32.to_le_bytes());
    e[40..42].copy_from_slice(&52u16.to_le_bytes());
    e[42..44].copy_from_slice(&32u16.to_le_bytes());
    e[44..46].copy_from_slice(&1u16.to_le_bytes());
    let w = |e: &mut Vec<u8>, o: usize, v: u32| e[o..o + 4].copy_from_slice(&v.to_le_bytes());
    w(&mut e, 52, 1);
    w(&mut e, 56, 84);
    w(&mut e, 60, start);
    w(&mut e, 64, start);
    w(&mut e, 68, len as u32);
    w(&mut e, 72, len as u32);
    e.extend_from_slice(&bytes);
    if hash.is_none() {
        return e;
    }
    let name = b"_RNvCs646AefCybHB_15kiseki_fw_stm3216IMAGE_BUILD_HASH";
    let id_name = b"_RNvCs646AefCybHB_15kiseki_fw_stm328IMAGE_ID";
    let str_off = e.len();
    e.push(0);
    e.extend_from_slice(name);
    e.push(0);
    let id_name_off = e.len() - str_off;
    e.extend_from_slice(id_name);
    e.push(0);
    let str_len = e.len() - str_off;
    while !e.len().is_multiple_of(4) {
        e.push(0);
    }
    let sym_off = e.len();
    e.extend_from_slice(&[0u8; 16]);
    let mut sym = [0u8; 16];
    sym[0..4].copy_from_slice(&1u32.to_le_bytes());
    sym[4..8].copy_from_slice(&(start + 16).to_le_bytes());
    sym[8..12].copy_from_slice(&8u32.to_le_bytes());
    sym[12] = 1; // STT_OBJECT
    sym[14..16].copy_from_slice(&1u16.to_le_bytes()); // defined
    e.extend_from_slice(&sym);
    sym[0..4].copy_from_slice(&(id_name_off as u32).to_le_bytes());
    sym[4..8].copy_from_slice(&(start + 24).to_le_bytes());
    sym[8..12].copy_from_slice(&4u32.to_le_bytes());
    e.extend_from_slice(&sym);
    let sh_off = e.len();
    for (kind, off, size, link) in [
        (0u32, 0usize, 0usize, 0u32),
        (2, sym_off, 48, 2),
        (3, str_off, str_len, 0),
    ] {
        let mut h = [0u8; 40];
        h[4..8].copy_from_slice(&kind.to_le_bytes());
        h[16..20].copy_from_slice(&(off as u32).to_le_bytes());
        h[20..24].copy_from_slice(&(size as u32).to_le_bytes());
        h[24..28].copy_from_slice(&link.to_le_bytes());
        e.extend_from_slice(&h);
    }
    w(&mut e, 0x20, sh_off as u32);
    e[0x2E..0x30].copy_from_slice(&40u16.to_le_bytes());
    e[0x30..0x32].copy_from_slice(&3u16.to_le_bytes());
    e
}

pub const RELEASE: &str = "id       abcd1234-ef567890\ntarget   aarch64-unknown-linux-gnu\nbuilt    2026-12-14T10:00:00Z\nvendored no\n";

/// A source file of the fake firmware source.
pub const FW_SRC: &str = "// firmware\n";

/// The files the firmware source id is computed over, in a fake tree:
/// the root `Cargo.toml`, `fw/Cargo.toml`, `fw/Cargo.lock` (no path
/// package) and one source file.
pub fn fake_source(d: &Path) {
    std::fs::create_dir_all(d.join("fw")).unwrap();
    std::fs::write(d.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::write(d.join("fw/Cargo.toml"), "").unwrap();
    std::fs::write(d.join("fw/Cargo.lock"), "version = 4\n").unwrap();
    std::fs::write(d.join("fw/src.rs"), FW_SRC).unwrap();
}

/// A release package (bin/ks-fw beside fw/Cargo.toml and configs/, the
/// configs as `deployed`), with `RELEASE` when given.
pub fn release_package(name: &str, release: Option<&str>) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let src = deployed(name);
    std::fs::create_dir_all(&d).unwrap();
    for sub in ["configs/boards", "configs/printers"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
        for e in std::fs::read_dir(src.join(sub)).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), d.join(sub).join(e.file_name())).unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&src);
    fake_source(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    let exe = d.join("bin/ks-fw");
    std::fs::hard_link(env!("CARGO_BIN_EXE_ks-fw"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_ks-fw"), &exe).map(|_| ()))
        .unwrap();
    if let Some(r) = release {
        std::fs::write(d.join("RELEASE"), r).unwrap();
    }
    std::fs::canonicalize(&d).unwrap()
}

/// The data directory (`KISEKI_DATA`) a test gives the `ks-fw` at `exe`:
/// for a release package's (`<package>/bin/ks-fw`) the package itself, so
/// its saved images are in `<package>/firmware-builds/` and nothing of
/// this machine's data directory is read or written; else a path that is
/// never made (a checkout's `ks-fw` saves nothing).
pub fn data_dir_for(exe: &Path) -> PathBuf {
    exe.parent()
        .and_then(Path::parent)
        .filter(|d| d.join("fw/Cargo.toml").is_file())
        .map_or_else(
            || PathBuf::from("/nonexistent/kiseki-data"),
            Path::to_path_buf,
        )
}

/// A cargo stand-in in `dir`: `metadata` names `dir/target`; every run
/// logs its `CARGO_TARGET_DIR` to `dir/target-log`; `clippy` is
/// logged and passes; `build` copies `dir/<options file name>.elf` (put
/// there by the test for each device) to the path in
/// `dir/<options file name>.dest`, so each device's build leaves its own
/// image at the shared target path, as cargo does. Returns the script.
pub fn fake_cargo(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir).unwrap();
    let script = dir.join("cargo");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
D='{d}'
echo "$1 $KISEKI_FW_BUILD_OPTIONS" >> "$D/log"
echo "$1 $CARGO_TARGET_DIR" >> "$D/target-log"
case "$1" in
metadata) printf '{{"packages":[],"target_directory":"%s"}}\n' "$D/target" ;;
clippy) exit 0 ;;
build)
    b=$(basename "$KISEKI_FW_BUILD_OPTIONS")
    [ -f "$D/$b.elf" ] || {{ echo "fake cargo: no image for $b" >&2; exit 7; }}
    dest=$(cat "$D/$b.dest")
    [ -f "$D/$b.nocopy" ] && exit 0
    mkdir -p "$(dirname "$dest")"
    cp "$D/$b.elf" "$dest" ;;
*) exit 9 ;;
esac
"#,
            d = dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// `ks-fw` with the flash step's system paths in `fake` (empty: no Kiseki
/// USB device, no sysfs, a private lock directory), so nothing of this
/// machine is found or touched.
pub fn ks_fw_hermetic(
    exe: &Path,
    cwd: &Path,
    cargo: &Path,
    fake: &Path,
    v: &[&str],
) -> (Option<i32>, String, String) {
    use std::os::unix::fs::PermissionsExt as _;
    for d in ["by-id", "sys", "locks"] {
        std::fs::create_dir_all(fake.join(d)).unwrap();
    }
    std::fs::set_permissions(fake.join("locks"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let out = Command::new(exe)
        .current_dir(cwd)
        .env("CARGO", cargo)
        .env("KISEKI_DATA", data_dir_for(exe))
        .env("NO_COLOR", "1")
        // the developer's own default printer config must not reach a line
        // that names no input (K-775)
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", cwd.join("no-xdg-config"))
        .env("KISEKI_LOCK_DIR", fake.join("locks"))
        .env("KISEKI_TEST_BY_ID_DIR", fake.join("by-id"))
        .env("KISEKI_TEST_SYS_DIR", fake.join("sys"))
        .stdin(std::process::Stdio::null())
        .args(super::modern_strs(v))
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}
