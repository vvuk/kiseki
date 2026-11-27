// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Dump the Kiseki schema to `<dir>/kiseki-schema-<hash>.json` (default dir: `schema-out`).
#![forbid(unsafe_code)]
use kiseki_proto::{SCHEMA_HASH, schema_file::SchemaFile};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "schema-out".into());
    std::fs::create_dir_all(&dir)?;
    let path = std::path::Path::new(&dir).join(SchemaFile::file_name(SCHEMA_HASH));
    std::fs::write(&path, SchemaFile::current().to_json()?)?;
    println!("{}", path.display());
    Ok(())
}
