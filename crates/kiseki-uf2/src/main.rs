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
        let (uf2, summary) = kiseki_uf2::rp2040_uf2(&elf)?;
        std::fs::write(output, &uf2).map_err(|e| format!("{output}: {e}"))?;
        Ok(format!("{output}: {summary}"))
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
