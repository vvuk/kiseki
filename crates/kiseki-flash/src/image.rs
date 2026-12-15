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

/// The name of the firmware's build-identity static (`IMAGE_BUILD_HASH` in
/// `kiseki-fw-stm32` and `kiseki-fw-rp` `main.rs`): an 8-byte little-endian
/// `u64` in flash, the build hash the image reports in Identify.
pub const BUILD_HASH_SYMBOL: &str = "IMAGE_BUILD_HASH";

/// The firmware crates that define the build-identity static.
const BUILD_HASH_CRATES: &[&str] = &["kiseki_fw_stm32", "kiseki_fw_rp"];

/// Whether a symbol table name is the root static `symbol` of a firmware
/// crate: unmangled, or rustc's mangled name of `symbol` at the root of one
/// of the firmware crates ([`BUILD_HASH_CRATES`]): v0
/// `_R..._<n><crate><len><symbol>` (the crate's disambiguator ends in
/// `_`), legacy `_ZN<n><crate><len><symbol>17h<hash>E`.
fn is_root_static(name: &[u8], symbol: &str) -> bool {
    if name == symbol.as_bytes() {
        return true;
    }
    BUILD_HASH_CRATES.iter().any(|c| {
        let path = format!("{}{c}{}{symbol}", c.len(), symbol.len());
        let v0 = format!("_{path}");
        let legacy = format!("_ZN{path}17h");
        (name.starts_with(b"_R") && name.ends_with(v0.as_bytes()))
            || (name.starts_with(legacy.as_bytes()) && name.ends_with(b"E"))
    })
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(o..o.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(o..o.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The load (physical) address of a firmware ELF's [`BUILD_HASH_SYMBOL`]
/// static: the one defined 8-byte data symbol of that name in the symbol
/// table, its (virtual) address mapped through the `PT_LOAD` segment whose
/// file bytes hold it to where those bytes are written. `Err` says why there
/// is none (not a 32-bit little-endian ELF, no symbol table, no such symbol
/// or more than one, wrong size, not in exactly one loadable segment).
pub fn build_hash_address(elf: &[u8]) -> Result<u32, String> {
    static_location(elf, BUILD_HASH_SYMBOL, 8)?
        .map(|(at, _)| at)
        .ok_or_else(|| format!("the ELF has no `{BUILD_HASH_SYMBOL}` symbol"))
}

/// Where a firmware crate's root static `symbol` of `size` bytes is: its
/// load address and the offset of its bytes in the ELF file. `Ok(None)`:
/// the symbol table has no such symbol; `Err` as for
/// [`build_hash_address`].
fn static_location(elf: &[u8], symbol: &str, size: u32) -> Result<Option<(u32, usize)>, String> {
    let bad = || "not a 32-bit little-endian ELF (truncated or another format)".to_string();
    if elf.get(0..4) != Some(b"\x7fELF".as_slice())
        || elf.get(4) != Some(&1)
        || elf.get(5) != Some(&1)
    {
        return Err(bad());
    }
    let shoff = u32_at(elf, 0x20).ok_or_else(bad)? as usize;
    let shentsize = usize::from(u16_at(elf, 0x2E).ok_or_else(bad)?);
    let shnum = usize::from(u16_at(elf, 0x30).ok_or_else(bad)?);
    let section = |i: usize| -> Option<(u32, usize, usize, usize)> {
        let h = shoff.checked_add(i.checked_mul(shentsize)?)?;
        let field = |k: usize| u32_at(elf, h.checked_add(k)?);
        Some((
            field(4)?,
            field(16)? as usize,
            field(20)? as usize,
            field(24)? as usize,
        ))
    };
    let mut found: Vec<(u32, u32)> = Vec::new();
    let mut symtab = false;
    for i in 0..shnum {
        let (kind, off, size, link) = section(i).ok_or_else(bad)?;
        if kind != 2 {
            continue; // SHT_SYMTAB only
        }
        symtab = true;
        let (_, str_off, str_size, _) = section(link).ok_or_else(bad)?;
        let strtab = elf
            .get(str_off..str_off.saturating_add(str_size))
            .ok_or_else(bad)?;
        let syms = elf.get(off..off.saturating_add(size)).ok_or_else(bad)?;
        for s in syms.as_chunks::<16>().0 {
            let (Some(name), Some(value), Some(sz), Some(shndx)) =
                (u32_at(s, 0), u32_at(s, 4), u32_at(s, 8), u16_at(s, 14))
            else {
                continue;
            };
            // A defined data object (STT_OBJECT), not an undefined
            // reference, a section or a file symbol of that name.
            if s[12] & 0xF != 1 || shndx == 0 {
                continue;
            }
            let Some(rest) = strtab.get(name as usize..) else {
                continue;
            };
            let name = &rest[..rest.iter().position(|&c| c == 0).unwrap_or(rest.len())];
            if is_root_static(name, symbol) {
                found.push((value, sz));
            }
        }
    }
    if !symtab {
        return Err("the ELF has no symbol table (stripped?)".into());
    }
    let (addr, sz) = match found.as_slice() {
        [] => return Ok(None),
        [one] => *one,
        _ => {
            return Err(format!("the ELF has {} `{symbol}` symbols", found.len()));
        }
    };
    if sz != size {
        return Err(format!("`{symbol}` is {sz} bytes, not {size}"));
    }
    // The program headers: the PT_LOAD segment whose file bytes hold it.
    let phoff = u32_at(elf, 0x1C).ok_or_else(bad)? as usize;
    let phentsize = usize::from(u16_at(elf, 0x2A).ok_or_else(bad)?);
    let phnum = usize::from(u16_at(elf, 0x2C).ok_or_else(bad)?);
    let mut lma = Vec::new();
    for i in 0..phnum {
        let h = i
            .checked_mul(phentsize)
            .and_then(|o| o.checked_add(phoff))
            .ok_or_else(bad)?;
        let field = |k: usize| h.checked_add(k).and_then(|o| u32_at(elf, o));
        let (Some(kind), Some(offset), Some(vaddr), Some(paddr), Some(filesz)) =
            (field(0), field(4), field(8), field(12), field(16))
        else {
            return Err(bad());
        };
        if kind != 1
            || addr < vaddr
            || u64::from(addr) + u64::from(size) > u64::from(vaddr) + u64::from(filesz)
        {
            continue;
        }
        let at = u64::from(paddr) + u64::from(addr - vaddr);
        let file =
            usize::try_from(u64::from(offset) + u64::from(addr - vaddr)).map_err(|_| bad())?;
        if file
            .checked_add(size as usize)
            .is_none_or(|e| e > elf.len())
        {
            return Err(bad());
        }
        lma.push((u32::try_from(at).map_err(|_| bad())?, file));
    }
    match lma.as_slice() {
        [one] => Ok(Some(*one)),
        [] => Err(format!(
            "`{symbol}` at {addr:#010x} is in no loadable segment"
        )),
        _ => Err(format!(
            "`{symbol}` at {addr:#010x} is in {} loadable segments",
            lma.len()
        )),
    }
}

/// The name of the firmware's image-id static (`IMAGE_ID` in
/// `kiseki-fw-stm32` and `kiseki-fw-rp` `main.rs`, K-475): 4 bytes in
/// flash, 0 as built, the image id ([`kiseki_proto::ImageId`]) once
/// [`stamp_image_id`] wrote it.
pub const IMAGE_ID_SYMBOL: &str = "IMAGE_ID";

/// The image id a firmware ELF carries in its [`IMAGE_ID_SYMBOL`] static
/// (the bytes that are written to flash there). `Ok(None)`: an image from
/// before the image id (no such static); `Ok(Some(ImageId::NONE))`: one
/// whose id was never written (not built by `ks-fw build`).
pub fn image_id(elf: &[u8]) -> Result<Option<kiseki_proto::ImageId>, String> {
    let Some((_, file)) = static_location(elf, IMAGE_ID_SYMBOL, 4)? else {
        return Ok(None);
    };
    elf.get(file..file + 4)
        .and_then(|b| b.try_into().ok())
        .map(|b| Some(kiseki_proto::ImageId(b)))
        .ok_or_else(|| format!("`{IMAGE_ID_SYMBOL}` lies outside the file"))
}

/// Compute a firmware ELF's image id over its loadable bytes
/// ([`kiseki_proto::identity::compute_image_id`], the static's own bytes
/// taken as zero) and write it into its [`IMAGE_ID_SYMBOL`] static, in the
/// file. Idempotent: stamping a stamped image writes the same id. `Err`
/// when the ELF has no such static (a firmware crate without it) or it is
/// not in the loadable bytes.
pub fn stamp_image_id(elf: &mut [u8]) -> Result<kiseki_proto::ImageId, String> {
    let (at, file) = static_location(elf, IMAGE_ID_SYMBOL, 4)?
        .ok_or_else(|| format!("the ELF has no `{IMAGE_ID_SYMBOL}` symbol"))?;
    let owned = kiseki_uf2::load_segments(elf)?;
    let mut segs: Vec<(u32, &[u8])> = owned.iter().map(|(a, b)| (*a, b.as_slice())).collect();
    let id = kiseki_proto::identity::compute_image_id(&mut segs, at);
    elf.get_mut(file..file + 4)
        .ok_or_else(|| format!("`{IMAGE_ID_SYMBOL}` lies outside the file"))?
        .copy_from_slice(&id.0);
    Ok(id)
}

/// The build hash in `flat`, the image as it will be written from
/// `app_start` ([`flat_binary`]): the 8 bytes at the static's load address
/// ([`build_hash_address`]), so the hash checked is in the bytes written.
pub fn build_hash_in(elf: &[u8], flat: &[u8], app_start: u32) -> Result<u64, String> {
    let at = build_hash_address(elf)?;
    at.checked_sub(app_start)
        .and_then(|o| flat.get(o as usize..(o as usize).checked_add(8)?))
        .and_then(|b| b.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| {
            format!("`{BUILD_HASH_SYMBOL}` loads at {at:#010x}, outside the image written")
        })
}

/// The build hash a firmware ELF carries: the 8 bytes at the static's load
/// address ([`build_hash_address`]), read from the one loadable segment
/// whose load range holds them (segments never overlap,
/// `kiseki_uf2::load_segments`), so they are the bytes the flat image puts
/// there ([`flat_binary`], what is written). Nothing is flattened, so a
/// segment far from the others costs nothing here (the bounded
/// [`flat_binary`] refuses it afterwards).
pub fn build_hash(elf: &[u8]) -> Result<u64, String> {
    let at = u64::from(build_hash_address(elf)?);
    kiseki_uf2::load_segments(elf)?
        .iter()
        .find_map(|(a, b)| {
            let o = at.checked_sub(u64::from(*a))?;
            let o = usize::try_from(o).ok()?;
            b.get(o..o.checked_add(8)?)?.try_into().ok()
        })
        .map(u64::from_le_bytes)
        .ok_or_else(|| {
            format!("`{BUILD_HASH_SYMBOL}` loads at {at:#010x}, outside the image written")
        })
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

    /// [`elf`] with a symbol table holding `name` at `addr` (8 bytes): the
    /// shape of a firmware ELF's build-identity static.
    pub(crate) fn elf_with_symbol(segs: &[(u32, &[u8])], name: &str, addr: u32) -> Vec<u8> {
        elf_with_symbols(segs, &[(name, addr, 8)])
    }

    /// [`elf`] with a symbol table holding `syms` (name, address, size),
    /// in order, after the null symbol.
    pub(crate) fn elf_with_symbols(segs: &[(u32, &[u8])], syms: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut e = elf(segs);
        let mut strtab = vec![0u8];
        let mut names = Vec::new();
        for (name, _, _) in syms {
            names.push(strtab.len() as u32);
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
        }
        let str_off = e.len();
        e.extend_from_slice(&strtab);
        while !e.len().is_multiple_of(4) {
            e.push(0);
        }
        let sym_off = e.len();
        e.extend_from_slice(&[0u8; 16]); // the null symbol
        for ((_, addr, size), name) in syms.iter().zip(names) {
            let mut sym = [0u8; 16];
            sym[0..4].copy_from_slice(&name.to_le_bytes());
            sym[4..8].copy_from_slice(&addr.to_le_bytes());
            sym[8..12].copy_from_slice(&size.to_le_bytes());
            sym[12] = 1; // STT_OBJECT, local
            sym[14..16].copy_from_slice(&1u16.to_le_bytes()); // defined (section 1)
            e.extend_from_slice(&sym);
        }
        let sh_off = e.len();
        let sh = |kind: u32, off: usize, size: usize, link: u32| {
            let mut h = [0u8; 40];
            h[4..8].copy_from_slice(&kind.to_le_bytes());
            h[16..20].copy_from_slice(&(off as u32).to_le_bytes());
            h[20..24].copy_from_slice(&(size as u32).to_le_bytes());
            h[24..28].copy_from_slice(&link.to_le_bytes());
            h
        };
        let null = sh(0, 0, 0, 0);
        let symtab = sh(2, sym_off, 16 * (syms.len() + 1), 2);
        let strs = sh(3, str_off, strtab.len(), 0);
        for h in [null, symtab, strs] {
            e.extend_from_slice(&h);
        }
        e[0x20..0x24].copy_from_slice(&(sh_off as u32).to_le_bytes());
        e[0x2E..0x30].copy_from_slice(&40u16.to_le_bytes());
        e[0x30..0x32].copy_from_slice(&3u16.to_le_bytes());
        e
    }

    /// A firmware-shaped ELF: `bytes` at `start` with `hash` written at
    /// offset 16 and the build-identity symbol (v0-mangled, as rustc names
    /// it) pointing there.
    pub(crate) fn firmware_elf(start: u32, bytes: &[u8], hash: u64) -> Vec<u8> {
        let mut b = bytes.to_vec();
        b[16..24].copy_from_slice(&hash.to_le_bytes());
        elf_with_symbol(
            &[(start, &b)],
            "_RNvCs646AefCybHB_15kiseki_fw_stm3216IMAGE_BUILD_HASH",
            start + 16,
        )
    }

    /// [`firmware_elf`] with the image-id static at offset 24 too
    /// (`bytes` at least 28 long), stamped as `ks-fw build` does: the
    /// shape of an image built since K-475.
    pub(crate) fn stamped_firmware_elf(start: u32, bytes: &[u8], hash: u64) -> Vec<u8> {
        let mut b = bytes.to_vec();
        b[16..24].copy_from_slice(&hash.to_le_bytes());
        let mut e = elf_with_symbols(
            &[(start, &b)],
            &[
                (
                    "_RNvCs646AefCybHB_15kiseki_fw_stm3216IMAGE_BUILD_HASH",
                    start + 16,
                    8,
                ),
                (
                    "_RNvCs646AefCybHB_15kiseki_fw_stm328IMAGE_ID",
                    start + 24,
                    4,
                ),
            ],
        );
        stamp_image_id(&mut e).unwrap();
        e
    }

    /// `stamp_image_id` writes the id of the loadable bytes into the
    /// static, in the file, where the flat image (what is written) has it;
    /// `image_id` reads it back; stamping again changes nothing; an image
    /// from before the static has none and cannot be stamped.
    #[test]
    fn image_id_is_stamped_and_read_back() {
        let start = 0x0800_2000;
        let bytes: Vec<u8> = (0..64u8).collect();
        let e = stamped_firmware_elf(start, &bytes, 0x55);
        let id = image_id(&e).unwrap().unwrap();
        assert_ne!(id, kiseki_proto::ImageId::NONE);
        // The flat image carries it at the static's load address.
        let flat = flat_binary(&e, start, start + 0x1000).unwrap();
        assert_eq!(&flat[24..28], &id.0);
        // It is the id of those bytes, its own 4 taken as zero.
        let mut segs = [(start, flat.as_slice())];
        assert_eq!(
            kiseki_proto::identity::compute_image_id(&mut segs, start + 24),
            id
        );
        // Idempotent.
        let mut again = e.clone();
        assert_eq!(stamp_image_id(&mut again).unwrap(), id);
        assert_eq!(again, e);
        // Another byte of code or another build hash: another id.
        let mut other = bytes.clone();
        other[40] ^= 1;
        assert_ne!(
            image_id(&stamped_firmware_elf(start, &other, 0x55))
                .unwrap()
                .unwrap(),
            id
        );
        assert_ne!(
            image_id(&stamped_firmware_elf(start, &bytes, 0x56))
                .unwrap()
                .unwrap(),
            id
        );
        // Unstamped: the static is there and says none.
        let mut b = bytes.clone();
        b[16..24].copy_from_slice(&0x55u64.to_le_bytes());
        let unstamped = elf_with_symbols(
            &[(start, &b)],
            &[
                ("IMAGE_BUILD_HASH", start + 16, 8),
                ("IMAGE_ID", start + 24, 4),
            ],
        );
        // (bytes 24..28 of `b` are 24..27, not zero: what is there is read.)
        assert_eq!(
            image_id(&unstamped).unwrap(),
            Some(kiseki_proto::ImageId([24, 25, 26, 27]))
        );
        // An image from before the static: none, and no stamp.
        let old = firmware_elf(start, &bytes, 0x55);
        assert_eq!(image_id(&old).unwrap(), None);
        let mut o = old.clone();
        assert!(
            stamp_image_id(&mut o)
                .unwrap_err()
                .contains("no `IMAGE_ID`")
        );
        assert_eq!(o, old);
        // The wrong size is refused, not read.
        let bad = elf_with_symbols(&[(start, &b)], &[("IMAGE_ID", start + 24, 8)]);
        assert!(image_id(&bad).unwrap_err().contains("not 4"));
        // Every truncation: an error or nothing, no panic.
        for n in 0..e.len() {
            let _ = image_id(&e[..n]);
            let mut t = e[..n].to_vec();
            let _ = stamp_image_id(&mut t);
        }
    }

    #[test]
    fn build_hash_from_the_symbol_table() {
        let e = firmware_elf(0x0800_2000, &[7u8; 64], 0x1122_3344_5566_7788);
        assert_eq!(build_hash(&e).unwrap(), 0x1122_3344_5566_7788);
        // Legacy mangling and the plain name are found too.
        for name in [
            "_ZN15kiseki_fw_stm3216IMAGE_BUILD_HASH17h0123456789abcdefE",
            "IMAGE_BUILD_HASH",
        ] {
            let mut b = [0u8; 32];
            b[8..16].copy_from_slice(&5u64.to_le_bytes());
            let e = elf_with_symbol(&[(0x1000_0000, &b)], name, 0x1000_0008);
            assert_eq!(build_hash(&e).unwrap(), 5, "{name}");
        }
        // The RP2040 crate's v0 name.
        let mut b = [0u8; 32];
        b[8..16].copy_from_slice(&6u64.to_le_bytes());
        let e = elf_with_symbol(
            &[(0x1000_0000, &b)],
            "_RNvCsk3F9a_12kiseki_fw_rp16IMAGE_BUILD_HASH",
            0x1000_0008,
        );
        assert_eq!(build_hash(&e).unwrap(), 6);
        // A longer identifier that merely starts or ends with the name, the
        // name in another crate, or under a module: not it (review of
        // ksk-uxyw, finding 7).
        for name in [
            "_RNvC1a18IMAGE_BUILD_HASH_X",
            "_RNvCs1_3foo20XX16IMAGE_BUILD_HASH",
            "_RNvCs1_3foo16IMAGE_BUILD_HASH",
            "_RNvNtCs1_15kiseki_fw_stm323mod16IMAGE_BUILD_HASH",
            "_ZN3foo16IMAGE_BUILD_HASH17h0123456789abcdefE",
            "XIMAGE_BUILD_HASH",
        ] {
            let e = elf_with_symbol(&[(0x0800_0000, &[0u8; 32])], name, 0x0800_0000);
            let m = build_hash(&e).unwrap_err();
            assert!(m.contains("no `IMAGE_BUILD_HASH` symbol"), "{name}: {m}");
        }
        // No symbol table at all (an image from before the identity).
        let m = build_hash(&elf(&[(0x0800_0000, &[0u8; 32])])).unwrap_err();
        assert!(m.contains("no symbol table"), "{m}");
        // The symbol outside every loadable segment.
        let e = elf_with_symbol(
            &[(0x0800_0000, &[0u8; 32])],
            "IMAGE_BUILD_HASH",
            0x0800_001C,
        );
        let m = build_hash(&e).unwrap_err();
        assert!(m.contains("no loadable segment"), "{m}");
        // Not an ELF, and every truncation of a good one: an error, no panic.
        assert!(build_hash(b"nope").is_err());
        let good = firmware_elf(0x0800_2000, &[7u8; 64], 9);
        for n in 0..good.len() {
            let _ = build_hash(&good[..n]);
        }
    }

    /// The symbol's `st_info`/`st_shndx` (the second entry of the table).
    fn patch_symbol(e: &mut [u8], info: u8, shndx: u16) {
        let shoff = u32::from_le_bytes(e[0x20..0x24].try_into().unwrap()) as usize;
        let symtab = shoff + 40;
        let sym = u32::from_le_bytes(e[symtab + 16..symtab + 20].try_into().unwrap()) as usize + 16;
        e[sym + 12] = info;
        e[sym + 14..sym + 16].copy_from_slice(&shndx.to_le_bytes());
    }

    /// An undefined reference, a section or a function symbol of the name
    /// is not the static (review of ksk-uxyw, finding 9).
    #[test]
    fn only_a_defined_data_symbol_counts() {
        let good = firmware_elf(0x0800_2000, &[7u8; 64], 5);
        for (info, shndx) in [(1u8, 0u16), (3, 1), (2, 1), (4, 1)] {
            let mut e = good.clone();
            patch_symbol(&mut e, info, shndx);
            let m = build_hash(&e).unwrap_err();
            assert!(m.contains("no `IMAGE_BUILD_HASH`"), "{info} {shndx}: {m}");
        }
        let mut e = good.clone();
        patch_symbol(&mut e, 0x11, 1); // global object
        assert_eq!(build_hash(&e).unwrap(), 5);
    }

    /// The hash is read where the image puts it: a segment whose load
    /// (physical) address differs from its virtual one is followed to its
    /// load address; two segments over the same bytes are refused, so the
    /// checked bytes are the written bytes (review of ksk-uxyw, finding 5).
    #[test]
    fn the_hash_is_read_from_the_bytes_written() {
        const START: u32 = 0x0800_2000;
        let mut b = vec![7u8; 64];
        b[16..24].copy_from_slice(&0x600du64.to_le_bytes());
        // Two segments over the same flash bytes, the second with another hash.
        let e = elf_with_symbol(
            &[(START, &b), (START + 16, &0xbadu64.to_le_bytes())],
            "IMAGE_BUILD_HASH",
            START + 16,
        );
        assert!(build_hash(&e).is_err());
        assert!(
            flat_binary(&e, START, 0x0808_0000)
                .unwrap_err()
                .contains("overlap")
        );
        // VMA (the symbol's address) != LMA: the bytes land 0x100 higher;
        // the hash is read there, in the flat image.
        let lead = vec![0xEEu8; 0x100];
        let mut e = elf_with_symbol(
            &[(START, &lead), (0x2000_0000, &b)],
            "IMAGE_BUILD_HASH",
            0x2000_0010,
        );
        let h = 52 + 32; // the second program header: paddr after `lead`
        e[h + 12..h + 16].copy_from_slice(&(START + 0x100).to_le_bytes());
        assert_eq!(build_hash_address(&e).unwrap(), START + 0x110);
        let flat = flat_binary(&e, START, 0x0808_0000).unwrap();
        assert_eq!(build_hash_in(&e, &flat, START).unwrap(), 0x600d);
        assert_eq!(build_hash(&e).unwrap(), 0x600d);
        // The flat image's bytes at that address are what is read: change
        // them and the hash changes.
        let mut other = flat.clone();
        other[0x110] ^= 1;
        assert_eq!(build_hash_in(&e, &other, START).unwrap(), 0x600c);
        // A symbol that loads outside the image given: refused.
        let m = build_hash_in(&e, &flat[..0x110], START).unwrap_err();
        assert!(m.contains("outside the image written"), "{m}");
        // Two segments whose file bytes hold the symbol's address: refused.
        let e = elf_with_symbol(
            &[(START, &b), (START + 0x1000, &b)],
            "IMAGE_BUILD_HASH",
            START + 16,
        );
        let mut e = e;
        let h = 52 + 32;
        e[h + 8..h + 12].copy_from_slice(&START.to_le_bytes()); // vaddr as the first
        let m = build_hash_address(&e).unwrap_err();
        assert!(m.contains("in 2 loadable segments"), "{m}");
    }

    /// A segment loaded far above the others (0xFFFF_0000) costs nothing:
    /// the hash is read from its own segment, and the bounded flat image is
    /// refused before it allocates (review of ksk-uxyw, delta finding 1).
    #[test]
    fn a_far_segment_is_refused_without_a_large_allocation() {
        const START: u32 = 0x0800_2000;
        let mut b = vec![7u8; 64];
        b[16..24].copy_from_slice(&0x600du64.to_le_bytes());
        let e = elf_with_symbol(
            &[(START, &b), (0xFFFF_0000, &[1u8; 16])],
            "IMAGE_BUILD_HASH",
            START + 16,
        );
        assert_eq!(build_hash(&e).unwrap(), 0x600d);
        let m = flat_binary(&e, START, 0x0808_0000).unwrap_err();
        assert!(m.contains("past the end of flash"), "{m}");
        // The symbol in the far segment: read from it, still no span.
        let mut far = [0u8; 16];
        far[0..8].copy_from_slice(&0xbeefu64.to_le_bytes());
        let e = elf_with_symbol(
            &[(START, &b), (0xFFFF_0000, &far)],
            "IMAGE_BUILD_HASH",
            0xFFFF_0000,
        );
        assert_eq!(build_hash(&e).unwrap(), 0xbeef);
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
