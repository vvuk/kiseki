// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bullet-sim --can <ifname> [--tx-id 0x101 --rx-id 0x100]`: run a simulated
//! device on a SocketCAN interface (requires the `socketcan` feature).
#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "socketcan")]
    {
        use bullet_link::{canlink::CanLink, socketcan_io::SocketCanIo};
        let args: Vec<String> = std::env::args().collect();
        let get = |flag: &str, def: &str| -> String {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
                .unwrap_or_else(|| def.into())
        };
        let parse = |s: String| u32::from_str_radix(s.trim_start_matches("0x"), 16);
        let ifname = get("--can", "vcan0");
        let link = CanLink::new(
            SocketCanIo::open(&ifname)?,
            parse(get("--tx-id", "0x101"))?,
            parse(get("--rx-id", "0x100"))?,
        );
        let stop = std::sync::atomic::AtomicBool::new(false);
        eprintln!("bullet-sim on {ifname}");
        bullet_sim::run(
            link,
            bullet_sim::SimConfig::default(),
            Default::default(),
            &stop,
        )?;
        Ok(())
    }
    #[cfg(not(feature = "socketcan"))]
    {
        Err("bullet-sim binary needs --features socketcan".into())
    }
}
