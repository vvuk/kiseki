// SPDX-License-Identifier: MIT OR Apache-2.0

//! Puts `rp-pio-can.x` where the linker finds it.

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=rp-pio-can.x");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    fs::copy("rp-pio-can.x", out.join("rp-pio-can.x")).expect("OUT_DIR is writable");
    println!("cargo:rustc-link-search={}", out.display());
}
