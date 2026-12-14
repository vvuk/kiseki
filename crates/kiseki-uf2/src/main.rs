// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-uf2 IN.elf OUT.uf2`: writes the RP2040 UF2 file of a firmware
//! ELF (`fw/README.md`, "RP2040"), checks what it wrote and prints the
//! block count and address range. No network, no other tool.

use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;

const LONG_ABOUT: &str = "\
Write the UF2 file of an RP2040 firmware ELF: its loadable segments as 256-byte UF2 blocks for \
the RP2040 ROM bootloader (BOOTSEL mode, a USB drive), the file `cargo fw` also writes \
for the Eddy USB. The file is read back and checked; the block count and the address range are \
printed on stdout. Exit 0 on success, 1 on a failure (an unreadable file, not an RP2040 image), 2 on a usage error.

Copy the result to the RPI-RP2 drive, or flash the image directly with `cargo fw flash ...` \
(PICOBOOT; `ks-fw flash` in a release package).";

const AFTER_HELP: &str = "\
Example:
  ks-uf2 target/thumbv6m-none-eabi/release/kiseki-fw-rp eddy-usb.uf2";

/// The command line of `ks-uf2`.
#[derive(Parser, Debug)]
#[command(
    name = "ks-uf2",
    version,
    about = "Write the UF2 file of an RP2040 firmware ELF",
    long_about = LONG_ABOUT,
    after_help = AFTER_HELP,
    max_term_width = 100
)]
struct Cli {
    /// The firmware ELF to read.
    #[arg(value_name = "IN.elf")]
    input: PathBuf,
    /// The UF2 file to write (overwritten).
    #[arg(value_name = "OUT.uf2")]
    output: PathBuf,
}

fn main() -> ExitCode {
    let Cli { input, output } = Cli::parse();
    let run = || -> Result<String, String> {
        let show = |p: &PathBuf| p.display().to_string();
        let elf = std::fs::read(&input).map_err(|e| format!("{}: {e}", show(&input)))?;
        let (uf2, summary) = kiseki_uf2::rp2040_uf2(&elf)?;
        std::fs::write(&output, &uf2).map_err(|e| format!("{}: {e}", show(&output)))?;
        Ok(format!("{}: {summary}", show(&output)))
    };
    match run() {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ks-uf2: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn two_files_are_required() {
        assert!(Cli::try_parse_from(["ks-uf2", "a.elf", "b.uf2"]).is_ok());
        assert!(Cli::try_parse_from(["ks-uf2", "a.elf"]).is_err());
        assert!(Cli::try_parse_from(["ks-uf2", "a", "b", "c"]).is_err());
    }
}
