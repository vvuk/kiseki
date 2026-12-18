// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Compiles the screens (`ui/*.slint`). The fonts are embedded as files
//! and rasterised at run time, so any scale draws sharp text.
#![allow(missing_docs)]

fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        println!("cargo:warning=ui/app.slint: {e}");
        std::process::exit(1);
    }
}
