// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-uf2 IN.elf OUT.uf2`: writes the RP2040 UF2 file of a firmware
//! ELF (`fw/README.md`, "RP2040"), checks what it wrote and prints the
//! block count and address range. No network, no other tool.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        eprintln!("usage: kiseki-uf2 IN.elf OUT.uf2");
        return ExitCode::from(2);
    };
    let run = || -> Result<String, String> {
        let elf = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
        let segs = kiseki_uf2::load_segments(&elf)?;
        let uf2 = kiseki_uf2::to_uf2(&segs, kiseki_uf2::RP2040_FLASH, kiseki_uf2::FAMILY_RP2040)?;
        let blocks = kiseki_uf2::check(&uf2, kiseki_uf2::FAMILY_RP2040)?;
        if blocks.first().map(|b| b.0) != Some(kiseki_uf2::RP2040_FLASH.0) {
            return Err(
                "the image does not start at 0x10000000 (no second-stage bootloader)".into(),
            );
        }
        std::fs::write(output, &uf2).map_err(|e| format!("{output}: {e}"))?;
        let last = blocks.last().map_or(0, |b| b.0);
        Ok(format!(
            "{output}: {} blocks, {:#010x}..{:#010x}, family {:#010x} (RP2040)",
            blocks.len(),
            kiseki_uf2::RP2040_FLASH.0,
            last + kiseki_uf2::PAYLOAD as u32,
            kiseki_uf2::FAMILY_RP2040
        ))
    };
    match run() {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kiseki-uf2: {e}");
            ExitCode::FAILURE
        }
    }
}
