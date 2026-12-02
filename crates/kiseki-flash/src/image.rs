// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The raw image a bootloader writes: the firmware ELF's loadable bytes as
//! one flat binary from the application start (what `objcopy -O binary`
//! gives), from the same `PT_LOAD` reading as `kiseki-uf2`.

/// Flat binary of `elf` starting at `app_start`. Refused: an ELF without
/// loadable bytes, any byte below `app_start` (it would overwrite the
/// bootloader), or past `flash_end`. Gaps between segments are `0xFF`
/// (erased flash).
pub fn flat_binary(elf: &[u8], app_start: u32, flash_end: u32) -> Result<Vec<u8>, String> {
    let segs = kiseki_uf2::load_segments(elf)?;
    let segs: Vec<_> = segs.into_iter().filter(|(_, b)| !b.is_empty()).collect();
    let Some(lo) = segs.iter().map(|(a, _)| *a).min() else {
        return Err("the ELF has no loadable bytes".into());
    };
    if lo != app_start {
        return Err(format!(
            "the image starts at {lo:#010x}, not at the bootloader's application start {app_start:#010x} \
             (built for another bootloader offset?){}",
            if lo < app_start {
                ": it would overwrite the bootloader"
            } else {
                ""
            }
        ));
    }
    let mut end = app_start;
    for (a, b) in &segs {
        let e = u64::from(*a) + b.len() as u64;
        if e > u64::from(flash_end) {
            return Err(format!(
                "the image ends at {e:#x}, past the end of flash {flash_end:#010x}: it does not fit"
            ));
        }
        end = end.max(e as u32);
    }
    let mut out = vec![0xFF; (end - app_start) as usize];
    for (a, b) in &segs {
        let o = (a - app_start) as usize;
        out[o..o + b.len()].copy_from_slice(b);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal 32-bit little-endian ARM ELF with `segs` as `PT_LOAD`
    /// program headers (physical address, bytes).
    pub(crate) fn elf(segs: &[(u32, &[u8])]) -> Vec<u8> {
        let ph_off = 52usize;
        let data_off = ph_off + 32 * segs.len();
        let mut e = vec![0u8; data_off];
        e[0..4].copy_from_slice(b"\x7fELF");
        e[4] = 1; // 32-bit
        e[5] = 1; // little endian
        e[6] = 1;
        e[16..18].copy_from_slice(&2u16.to_le_bytes()); // EXEC
        e[18..20].copy_from_slice(&40u16.to_le_bytes()); // ARM
        e[20..24].copy_from_slice(&1u32.to_le_bytes());
        e[28..32].copy_from_slice(&(ph_off as u32).to_le_bytes());
        e[40..42].copy_from_slice(&52u16.to_le_bytes());
        e[42..44].copy_from_slice(&32u16.to_le_bytes());
        e[44..46].copy_from_slice(&(segs.len() as u16).to_le_bytes());
        let mut off = data_off;
        for (i, (addr, bytes)) in segs.iter().enumerate() {
            let h = ph_off + 32 * i;
            let w = |e: &mut Vec<u8>, o: usize, v: u32| {
                e[h + o..h + o + 4].copy_from_slice(&v.to_le_bytes())
            };
            w(&mut e, 0, 1); // PT_LOAD
            w(&mut e, 4, off as u32);
            w(&mut e, 8, *addr);
            w(&mut e, 12, *addr);
            w(&mut e, 16, bytes.len() as u32);
            w(&mut e, 20, bytes.len() as u32);
            off += bytes.len();
        }
        for (_, b) in segs {
            e.extend_from_slice(b);
        }
        e
    }

    #[test]
    fn flat_binary_with_a_gap_and_the_checks() {
        let e = elf(&[(0x0800_2000, &[1, 2, 3, 4]), (0x0800_2008, &[9, 9])]);
        assert_eq!(
            flat_binary(&e, 0x0800_2000, 0x0808_0000).unwrap(),
            vec![1, 2, 3, 4, 0xFF, 0xFF, 0xFF, 0xFF, 9, 9]
        );
        let low = elf(&[(0x0800_0000, &[1, 2, 3, 4])]);
        let m = flat_binary(&low, 0x0800_2000, 0x0808_0000).unwrap_err();
        assert!(m.contains("overwrite the bootloader"), "{m}");
        let high = elf(&[(0x0800_3000, &[1])]);
        assert!(flat_binary(&high, 0x0800_2000, 0x0808_0000).is_err());
        let big = elf(&[(0x0800_2000, &[0; 16])]);
        let m = flat_binary(&big, 0x0800_2000, 0x0800_2008).unwrap_err();
        assert!(m.contains("does not fit"), "{m}");
        assert!(flat_binary(b"nope", 0, 1).is_err());
    }
}
