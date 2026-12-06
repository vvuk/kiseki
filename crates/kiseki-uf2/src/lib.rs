// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ELF to UF2 conversion for the RP2040's ROM bootloader (BOOTSEL mode,
//! a USB mass-storage drive that flashes a copied UF2 file).
//!
//! UF2 (the format the RP2040 ROM accepts; RP2040 datasheet section
//! 2.8.4.2, "UF2 Format Details"): 512-byte blocks, each with two start
//! magics, flags, a target flash address, a payload size, its block
//! number, the block count, the family id (flag 0x2000) and an end
//! magic; the RP2040 ROM wants 256-byte payloads at 256-byte aligned flash
//! addresses and the RP2040 family id `0xe48bff56`.
//!
//! The input is the firmware ELF (32-bit little-endian, ARM). Every
//! `PT_LOAD` program header with file bytes contributes its bytes at its
//! physical (load) address, so initialised data is written where the
//! startup code copies it from. Bytes of a 256-byte page that no segment
//! covers are zero; every sector touched but the last is completed with
//! zero pages (erratum RP2040-E14, [`flash_pages`]). Segments outside
//! flash are refused. Written from the
//! ELF specification and the datasheet; no other tool's code.

use std::collections::BTreeMap;

/// UF2 block size.
pub const BLOCK: usize = 512;
/// Payload bytes per block (the RP2040 ROM's page size).
pub const PAYLOAD: usize = 256;
/// First start magic ("UF2\n").
pub const MAGIC_START0: u32 = 0x0A32_4655;
/// Second start magic.
pub const MAGIC_START1: u32 = 0x9E5D_5157;
/// End magic.
pub const MAGIC_END: u32 = 0x0AB1_6F30;
/// Flag: the family id field is present.
pub const FLAG_FAMILY: u32 = 0x0000_2000;
/// RP2040 family id.
pub const FAMILY_RP2040: u32 = 0xE48B_FF56;
/// RP2040 flash (XIP) window: start and largest size (16 MiB).
pub const RP2040_FLASH: (u32, u32) = (0x1000_0000, 16 * 1024 * 1024);

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    b.get(o..o.saturating_add(2))
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("ELF truncated at {o}"))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o.saturating_add(4))
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("ELF truncated at {o}"))
}

/// A loadable segment: (physical address, file bytes).
pub type Segment = (u32, Vec<u8>);

/// The `PT_LOAD` segments with file bytes of a 32-bit little-endian ELF.
/// The OS/ABI byte is not looked at (rustc's ARM ELFs say GNU).
pub fn load_segments(elf: &[u8]) -> Result<Vec<Segment>, String> {
    if elf.get(0..4) != Some(b"\x7fELF".as_slice()) {
        return Err("not an ELF file".into());
    }
    if elf.get(4) != Some(&1) || elf.get(5) != Some(&1) {
        return Err("not a 32-bit little-endian ELF".into());
    }
    if u16_at(elf, 18)? != 40 {
        return Err("not an ARM ELF (e_machine != 40)".into());
    }
    let phoff = u32_at(elf, 28)? as usize;
    let phentsize = usize::from(u16_at(elf, 42)?);
    let phnum = usize::from(u16_at(elf, 44)?);
    if phentsize < 32 {
        return Err("program header entries too small".into());
    }
    let mut out = Vec::new();
    for i in 0..phnum {
        let h = i
            .checked_mul(phentsize)
            .and_then(|o| o.checked_add(phoff))
            .ok_or_else(|| format!("program header {i} is outside the file"))?;
        let field = |k: usize| u32_at(elf, h.saturating_add(k));
        let (ty, off, paddr, filesz) = (
            field(0)?,
            field(4)? as usize,
            field(12)?,
            field(16)? as usize,
        );
        if ty != 1 || filesz == 0 {
            continue;
        }
        let bytes = elf
            .get(off..off.saturating_add(filesz))
            .ok_or_else(|| format!("segment {i} runs past the end of the file"))?;
        out.push((paddr, bytes.to_vec()));
    }
    if out.is_empty() {
        return Err("no loadable segment".into());
    }
    // Two segments that would write the same flash bytes: which one wins
    // would decide what is written, so neither is.
    let mut spans: Vec<(u64, u64)> = out
        .iter()
        .map(|(a, b)| (u64::from(*a), u64::from(*a) + b.len() as u64))
        .collect();
    spans.sort_unstable();
    if let Some(w) = spans.windows(2).find(|w| w[1].0 < w[0].1) {
        return Err(format!(
            "loadable segments overlap at physical address {:#010x} (bytes {:#x}..{:#x} and {:#x}..{:#x})",
            w[1].0, w[0].0, w[0].1, w[1].0, w[1].1
        ));
    }
    Ok(out)
}

/// The RP2040's flash erase unit (4 KiB sectors; RP2040 datasheet build
/// 4c5ccacb2c2f, section 2.8.4.2 p. 143).
pub const SECTOR: u32 = 4096;

/// One 256-byte flash page: (address, bytes).
pub type Page = (u32, [u8; PAYLOAD]);

/// The 256-byte pages that `segments` occupy, every byte inside `flash`
/// (start, size), ascending; bytes of a page no segment covers are zero.
/// Then, for erratum RP2040-E14 (datasheet appendix B.1.2 p. 603: a UF2
/// with a partially filled sector other than the last may be written
/// wrongly), every sector that holds a page, except the last such sector,
/// is completed with zero-filled pages. A contiguous image from a sector
/// boundary has no such gap, so this adds pages only to sparse images.
/// These pages are what is written to flash, by UF2 ([`to_uf2`]) and by
/// PICOBOOT alike.
pub fn flash_pages(segments: &[Segment], flash: (u32, u32)) -> Result<Vec<Page>, String> {
    let (start, size) = flash;
    let end = u64::from(start) + u64::from(size);
    let mut pages: BTreeMap<u32, [u8; PAYLOAD]> = BTreeMap::new();
    for (addr, bytes) in segments {
        let last = u64::from(*addr) + bytes.len() as u64;
        if *addr < start || last > end {
            return Err(format!(
                "segment at {addr:#010x}..{last:#010x} is outside flash {start:#010x}..{end:#010x}"
            ));
        }
        for (k, b) in bytes.iter().enumerate() {
            let a = addr + k as u32;
            let page = a & !(PAYLOAD as u32 - 1);
            pages.entry(page).or_insert([0; PAYLOAD])[(a - page) as usize] = *b;
        }
    }
    let sectors: Vec<u32> = pages.keys().map(|a| a & !(SECTOR - 1)).collect();
    if let Some(&last) = sectors.last() {
        for s in sectors {
            if s != last {
                for a in (s..s + SECTOR).step_by(PAYLOAD) {
                    pages.entry(a).or_insert([0; PAYLOAD]);
                }
            }
        }
    }
    Ok(pages.into_iter().collect())
}

/// Erratum RP2040-E14's rule for a UF2's pages (ascending): every sector
/// that holds a page, other than the last, holds all 16. `Err` names the
/// first sector that does not.
pub fn check_e14(addrs: &[u32]) -> Result<(), String> {
    let mut count: BTreeMap<u32, usize> = BTreeMap::new();
    for a in addrs {
        *count.entry(a & !(SECTOR - 1)).or_default() += 1;
    }
    let last = count.keys().next_back().copied();
    for (s, n) in &count {
        if Some(*s) != last && *n != (SECTOR as usize / PAYLOAD) {
            return Err(format!(
                "sector {s:#010x} holds {n} of 16 pages and is not the last: erratum RP2040-E14"
            ));
        }
    }
    Ok(())
}

/// UF2 blocks for `segments`, every byte inside `flash` (start, size): the
/// pages of [`flash_pages`], one block each.
pub fn to_uf2(segments: &[Segment], flash: (u32, u32), family: u32) -> Result<Vec<u8>, String> {
    let pages = flash_pages(segments, flash)?;
    let n = pages.len() as u32;
    let mut out = Vec::with_capacity(pages.len() * BLOCK);
    for (i, (addr, data)) in pages.iter().enumerate() {
        let mut blk = [0u8; BLOCK];
        let words = [
            MAGIC_START0,
            MAGIC_START1,
            FLAG_FAMILY,
            *addr,
            PAYLOAD as u32,
            i as u32,
            n,
            family,
        ];
        for (j, w) in words.iter().enumerate() {
            blk[j * 4..j * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        blk[32..32 + PAYLOAD].copy_from_slice(data);
        blk[BLOCK - 4..].copy_from_slice(&MAGIC_END.to_le_bytes());
        out.extend_from_slice(&blk);
    }
    Ok(out)
}

/// The pages a checked UF2 file carries (address, payload), in file order.
pub fn uf2_pages(uf2: &[u8], family: u32) -> Result<Vec<Page>, String> {
    let blocks = check(uf2, family)?;
    Ok(blocks
        .iter()
        .zip(uf2.chunks(BLOCK))
        .map(|((a, ..), b)| {
            let mut p = [0u8; PAYLOAD];
            p.copy_from_slice(&b[32..32 + PAYLOAD]);
            (*a, p)
        })
        .collect())
}

/// The flash pages of an RP2040 firmware ELF ([`flash_pages`] in the
/// RP2040's flash window), refused unless they start at the flash base
/// (the second-stage bootloader).
pub fn rp2040_pages(elf: &[u8]) -> Result<Vec<Page>, String> {
    let segs = load_segments(elf)?;
    let pages = flash_pages(&segs, RP2040_FLASH)?;
    if pages.first().map(|p| p.0) != Some(RP2040_FLASH.0) {
        return Err("the image does not start at 0x10000000 (no second-stage bootloader)".into());
    }
    Ok(pages)
}

/// One parsed block: (target address, block number, block count, family).
pub type BlockInfo = (u32, u32, u32, u32);

/// Checks a UF2 file's structure (magics, flags, payload size, numbering,
/// family, ascending 256-byte aligned addresses) and returns its blocks.
/// For a file of the RP2040 family (`FAMILY_RP2040`) also erratum
/// RP2040-E14 (no partially filled sector but the last, in the flash
/// window); other families are not subject to that bootrom erratum.
pub fn check(uf2: &[u8], family: u32) -> Result<Vec<BlockInfo>, String> {
    if uf2.is_empty() || !uf2.len().is_multiple_of(BLOCK) {
        return Err(format!("{} bytes: not whole 512-byte blocks", uf2.len()));
    }
    let n = uf2.len() / BLOCK;
    let mut out = Vec::with_capacity(n);
    let mut prev: Option<u32> = None;
    for (i, b) in uf2.chunks(BLOCK).enumerate() {
        let w = |k: usize| u32_at(b, k * 4);
        let fail = |what: &str| Err(format!("block {i}: {what}"));
        if w(0)? != MAGIC_START0 || w(1)? != MAGIC_START1 || u32_at(b, BLOCK - 4)? != MAGIC_END {
            return fail("bad magic");
        }
        if w(2)? & FLAG_FAMILY == 0 || w(7)? != family {
            return fail("family id missing or wrong");
        }
        let (addr, size, no, count) = (w(3)?, w(4)?, w(5)?, w(6)?);
        if size as usize != PAYLOAD || addr % PAYLOAD as u32 != 0 {
            return fail("payload not 256 bytes at a 256-byte boundary");
        }
        if no as usize != i || count as usize != n {
            return fail("block number or count wrong");
        }
        if prev.is_some_and(|p| addr <= p) {
            return fail("addresses not ascending");
        }
        prev = Some(addr);
        out.push((addr, no, count, w(7)?));
    }
    // Erratum RP2040-E14 is the RP2040 bootrom's: it constrains only files
    // of the RP2040 family, and only addresses in its flash window.
    if family == FAMILY_RP2040 {
        let addrs: Vec<u32> = out
            .iter()
            .map(|b| b.0)
            .filter(|a| (RP2040_FLASH.0..RP2040_FLASH.0.saturating_add(RP2040_FLASH.1)).contains(a))
            .collect();
        check_e14(&addrs)?;
    }
    Ok(out)
}

/// The UF2 file of an RP2040 firmware ELF, checked (block family, start at
/// the flash base): the bytes and a one-line summary (`blocks`, range).
pub fn rp2040_uf2(elf: &[u8]) -> Result<(Vec<u8>, String), String> {
    let segs = load_segments(elf)?;
    let uf2 = to_uf2(&segs, RP2040_FLASH, FAMILY_RP2040)?;
    let blocks = check(&uf2, FAMILY_RP2040)?;
    if blocks.first().map(|b| b.0) != Some(RP2040_FLASH.0) {
        return Err("the image does not start at 0x10000000 (no second-stage bootloader)".into());
    }
    let last = blocks.last().map_or(0, |b| b.0);
    let summary = format!(
        "{} blocks, {:#010x}..{:#010x}, family {:#010x} (RP2040)",
        blocks.len(),
        RP2040_FLASH.0,
        last + PAYLOAD as u32,
        FAMILY_RP2040
    );
    Ok((uf2, summary))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A minimal ARM ELF32 with the given (paddr, bytes) PT_LOAD segments
    /// plus one PT_LOAD with no file bytes (bss) and OS/ABI GNU.
    fn elf(segs: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let phnum = segs.len() + 1;
        let mut e = vec![0u8; 52 + 32 * phnum];
        e[0..4].copy_from_slice(b"\x7fELF");
        e[4] = 1;
        e[5] = 1;
        e[6] = 1;
        e[7] = 3; // OS/ABI GNU, as rustc writes it
        e[18..20].copy_from_slice(&40u16.to_le_bytes());
        e[28..32].copy_from_slice(&52u32.to_le_bytes());
        e[42..44].copy_from_slice(&32u16.to_le_bytes());
        e[44..46].copy_from_slice(&(phnum as u16).to_le_bytes());
        let mut data = Vec::new();
        let base = e.len();
        for (i, (addr, b)) in segs.iter().enumerate() {
            let h = 52 + 32 * i;
            e[h..h + 4].copy_from_slice(&1u32.to_le_bytes());
            e[h + 4..h + 8].copy_from_slice(&((base + data.len()) as u32).to_le_bytes());
            e[h + 8..h + 12].copy_from_slice(&0x2000_0000u32.to_le_bytes());
            e[h + 12..h + 16].copy_from_slice(&addr.to_le_bytes());
            e[h + 16..h + 20].copy_from_slice(&(b.len() as u32).to_le_bytes());
            data.extend_from_slice(b);
        }
        let h = 52 + 32 * segs.len();
        e[h..h + 4].copy_from_slice(&1u32.to_le_bytes());
        e[h + 12..h + 16].copy_from_slice(&0x2000_0000u32.to_le_bytes());
        e.extend_from_slice(&data);
        e
    }

    /// Two segments over the same flash bytes are refused (which one wins
    /// would decide what is written; review of ksk-uxyw, finding 5);
    /// adjacent ones are fine; a header table past the end is an error.
    #[test]
    fn overlapping_segments_are_refused() {
        let e = elf(&[(0x1000_0000, vec![1; 32]), (0x1000_0010, vec![2; 8])]);
        let m = load_segments(&e).unwrap_err();
        assert!(m.contains("overlap at physical address 0x10000010"), "{m}");
        // Listed in the other order: the same.
        let e = elf(&[(0x1000_0010, vec![2; 8]), (0x1000_0000, vec![1; 32])]);
        assert!(load_segments(&e).unwrap_err().contains("overlap"));
        let e = elf(&[(0x1000_0000, vec![1; 16]), (0x1000_0010, vec![2; 8])]);
        assert_eq!(load_segments(&e).unwrap().len(), 2);
        let mut e = elf(&[(0x1000_0000, vec![1; 16])]);
        e[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(load_segments(&e).is_err());
    }

    #[test]
    fn boot2_text_and_data_become_rp2040_blocks() {
        // boot2 (256 B at the start of flash), text right after it, and
        // initialised data loaded at an unaligned flash address.
        let boot2: Vec<u8> = (0..=255u8).collect();
        let text = vec![0xAA; 600];
        let data = vec![0x55; 10];
        let segs = vec![
            (0x1000_0000, boot2.clone()),
            (0x1000_0100, text),
            (0x1000_0100 + 600, data),
        ];
        let s = load_segments(&elf(&segs)).unwrap();
        assert_eq!(s.len(), 3, "the bss segment has no file bytes");
        let u = to_uf2(&s, RP2040_FLASH, FAMILY_RP2040).unwrap();
        let blocks = check(&u, FAMILY_RP2040).unwrap();
        // 256 + 600 + 10 = 866 bytes: pages 0x000, 0x100, 0x200, 0x300.
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0], (0x1000_0000, 0, 4, FAMILY_RP2040));
        assert_eq!(blocks[3].0, 0x1000_0300);
        assert_eq!(&u[32..32 + 256], boot2.as_slice(), "block 0 is boot2");
        // Data follows text within page 0x300 (offset 856 - 768 = 88).
        let b3 = &u[3 * BLOCK + 32..3 * BLOCK + 32 + PAYLOAD];
        assert_eq!(b3[87], 0xAA);
        assert_eq!(&b3[88..98], &[0x55; 10]);
        assert!(b3[98..].iter().all(|&b| b == 0));
    }

    /// Erratum RP2040-E14 (datasheet B.1.2 p. 603): a sparse image gets
    /// every page of each sector it touches but the last; a contiguous one
    /// is unchanged (no page added).
    #[test]
    fn sparse_sectors_are_completed_for_e14() {
        let base = RP2040_FLASH.0;
        // contiguous 5000 bytes: sectors 0 (full) and 1 (partial, last)
        let p = flash_pages(&[(base, vec![1; 5000])], RP2040_FLASH).unwrap();
        assert_eq!(p.len(), 5000usize.div_ceil(PAYLOAD));
        // a gap inside sector 0, a page in sector 2, the last in sector 5
        let segs = vec![
            (base, vec![1; 300]),
            (base + 0x2100, vec![2; 10]),
            (base + 0x5000, vec![3; 4]),
        ];
        let p = flash_pages(&segs, RP2040_FLASH).unwrap();
        let addrs: Vec<u32> = p.iter().map(|x| x.0).collect();
        assert_eq!(p.len(), 16 + 16 + 1);
        assert!(check_e14(&addrs).is_ok());
        assert!(
            p.iter()
                .filter(|x| x.0 == base + 0x2000)
                .all(|x| x.1 == [0; PAYLOAD])
        );
        let u = to_uf2(&segs, RP2040_FLASH, FAMILY_RP2040).unwrap();
        assert_eq!(uf2_pages(&u, FAMILY_RP2040).unwrap(), p);
        // the rule itself
        assert!(check_e14(&[base, base + 0x1000]).is_err());
        assert!(check_e14(&[base + 0x1000]).is_ok());
    }

    /// The E14 rule is the RP2040 bootrom's: a sparse file of another
    /// family passes `check`, the same file of the RP2040 family does not.
    #[test]
    fn e14_applies_to_the_rp2040_family_only() {
        let sparse = |family: u32| {
            let mut out = Vec::new();
            for (i, addr) in [0x1000_0000u32, 0x1000_2000, 0x1000_5000]
                .into_iter()
                .enumerate()
            {
                let mut blk = [0u8; BLOCK];
                let words = [
                    MAGIC_START0,
                    MAGIC_START1,
                    FLAG_FAMILY,
                    addr,
                    PAYLOAD as u32,
                    i as u32,
                    3,
                    family,
                ];
                for (j, w) in words.iter().enumerate() {
                    blk[j * 4..j * 4 + 4].copy_from_slice(&w.to_le_bytes());
                }
                blk[BLOCK - 4..].copy_from_slice(&MAGIC_END.to_le_bytes());
                out.extend_from_slice(&blk);
            }
            out
        };
        let e = check(&sparse(FAMILY_RP2040), FAMILY_RP2040).unwrap_err();
        assert!(e.contains("E14"), "{e}");
        assert_eq!(check(&sparse(0x1234_5678), 0x1234_5678).unwrap().len(), 3);
    }

    #[test]
    fn refuses_bad_input() {
        assert!(load_segments(b"not an elf").is_err());
        let s = load_segments(&elf(&[(0x2000_0000, vec![1; 4])])).unwrap();
        assert!(
            to_uf2(&s, RP2040_FLASH, FAMILY_RP2040).is_err(),
            "RAM address"
        );
        let u = to_uf2(&[(0x1000_0000, vec![1; 4])], RP2040_FLASH, FAMILY_RP2040).unwrap();
        assert!(check(&u, 0x1234).is_err(), "wrong family");
        let mut bad = u.clone();
        bad[0] ^= 1;
        assert!(check(&bad, FAMILY_RP2040).is_err(), "bad magic");
        assert!(check(&u[..500], FAMILY_RP2040).is_err(), "short");
    }
}
