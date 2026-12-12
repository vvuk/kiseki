// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The RP2040 ROM bootloader's PICOBOOT interface (flash slice 3): the
//! command encoding (`proto`), the client and the image write over a narrow
//! USB trait (`client`), a simulated ROM with NOR semantics and faults
//! (`sim`), and the real USB backend (`usb`, nusb over Linux usbfs) with
//! the sysfs scan for the boot device (`2e8a:0003`).
//!
//! What is written: the pages of `kiseki_uf2::rp2040_pages`, the same
//! pages the UF2 file of `kiseki-uf2` carries, so both ways leave the same
//! bytes over those pages (tested here). Not over the rest of the last
//! sector: PICOBOOT erases the sector and leaves the pages the image does
//! not hold at 0xFF; the ROM's UF2 path leaves them "erased but undefined"
//! (datasheet 2.8.4.2 p. 143, erratum RP2040-E14 p. 603), and the
//! simulator models them as a pattern so that nothing leans on them.
//! Nothing executes there.

pub mod client;
pub mod proto;
pub mod sim;
pub mod usb;

pub use client::{PError, Picoboot, PicobootUsb, Stage, UsbError, WriteError, write_image};

#[cfg(test)]
mod tests {
    use super::client::*;
    use super::proto::{self, FLASH_BASE, PAGE, SECTOR};
    use super::sim::SimRom;
    use kiseki_uf2::Page;

    const MIB2: usize = 2 * 1024 * 1024;
    const END: u32 = FLASH_BASE + MIB2 as u32;

    fn elf_pages(segs: &[(u32, Vec<u8>)]) -> Vec<Page> {
        let refs: Vec<(u32, &[u8])> = segs.iter().map(|(a, d)| (*a, d.as_slice())).collect();
        let elf = crate::image::tests::elf(&refs);
        kiseki_uf2::rp2040_pages(&elf).unwrap()
    }

    fn image(len: usize, seed: u8) -> Vec<Page> {
        let d: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(7) ^ seed).collect();
        elf_pages(&[(FLASH_BASE, d)])
    }

    #[allow(clippy::result_large_err)]
    fn flashed(rom: SimRom, pages: &[Page]) -> Result<SimRom, (SimRom, WriteError)> {
        let mut c = Picoboot::new(rom);
        let r = write_image(&mut c, pages, END, &mut || false, &mut |_, _, _| {});
        let rom = c.into_inner();
        match r {
            Ok(()) => Ok(rom),
            Err(e) => Err((rom, e)),
        }
    }

    fn holds(rom: &SimRom, pages: &[Page]) -> bool {
        pages.iter().all(|(a, d)| rom.bytes(*a, 256) == d)
    }

    /// The whole write over an old, longer image: only the image's sectors
    /// are erased, the old tail past them stays, every page reads back.
    #[test]
    fn writes_over_an_old_image_and_keeps_the_tail() {
        let old: Vec<u8> = vec![0x00; 40_000];
        let pages = image(9000, 3);
        let rom = flashed(SimRom::new(MIB2, &old), &pages).unwrap();
        assert!(holds(&rom, &pages));
        assert_eq!(
            rom.erased.iter().copied().collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        // the rest of the last sector is erased; the next sector is old
        assert!(
            rom.bytes(FLASH_BASE + 9216, 12288 - 9216)
                .iter()
                .all(|&b| b == 0xFF)
        );
        assert!(rom.bytes(FLASH_BASE + 12288, 100).iter().all(|&b| b == 0));
        assert!(rom.exclusive && rom.xip_exited && !rom.rebooted);
        let ids: Vec<u8> = rom.commands.iter().map(|c| c.0).collect();
        assert_eq!(&ids[..2], &[proto::EXCLUSIVE_ACCESS, proto::EXIT_XIP]);
        assert!(ids.iter().all(|&i| i != proto::REBOOT));
    }

    /// The simulated flash fails like NOR: a write without an erase ANDs
    /// (so a tool that skipped the erase would be caught by the read-back).
    #[test]
    fn programming_without_erase_ands_the_bits() {
        let mut c = Picoboot::new(SimRom::new(MIB2, &[0x0F; 256]));
        c.write(FLASH_BASE, &[0xF0; 256]).unwrap();
        assert_eq!(c.read(FLASH_BASE, 4).unwrap(), vec![0; 4]);
        c.erase_sector(FLASH_BASE).unwrap();
        c.write(FLASH_BASE, &[0xF0; 256]).unwrap();
        assert_eq!(c.read(FLASH_BASE, 4).unwrap(), vec![0xF0; 4]);
    }

    /// Misaligned and out-of-range commands are refused by the ROM with
    /// the status of table 187, and the client recovers the pipe
    /// (INTERFACE_RESET) for the next command.
    #[test]
    fn misaligned_commands_are_refused_and_the_pipe_recovers() {
        let mut c = Picoboot::new(SimRom::new(MIB2, &[]));
        let e = c.erase_sector(FLASH_BASE + 256).unwrap_err();
        assert_eq!(
            e,
            PError::Refused {
                cmd: proto::FLASH_ERASE,
                status: Some(proto::Status::BadAlignment)
            }
        );
        let e = c.write(FLASH_BASE + 4, &[0; 256]).unwrap_err();
        assert!(matches!(
            e,
            PError::Refused {
                status: Some(proto::Status::BadAlignment),
                ..
            }
        ));
        let e = c.read(END, 4).unwrap_err();
        assert!(matches!(
            e,
            PError::Refused {
                status: Some(proto::Status::InvalidAddress),
                ..
            }
        ));
        c.erase_sector(FLASH_BASE).unwrap();
    }

    /// The client refuses a misaligned, unordered or out-of-flash image
    /// before sending anything.
    #[test]
    fn layout_is_checked_before_any_command() {
        let p = |a: u32| (a, [0u8; 256]);
        for bad in [
            vec![p(FLASH_BASE + 4)],
            vec![p(FLASH_BASE + 512), p(FLASH_BASE)],
            vec![p(END - 256), p(END)],
            vec![p(0x2000_0000)],
            vec![],
        ] {
            let (rom, e) = flashed(SimRom::new(MIB2, &[]), &bad).unwrap_err();
            assert!(matches!(e, WriteError::Layout(_)), "{e:?}");
            assert!(rom.commands.is_empty());
        }
    }

    /// Property: random sparse images. Every erase and write the client
    /// sends is aligned (the ROM would refuse otherwise), only sectors
    /// holding a page are erased, every address lies in the image's
    /// sectors, and the flash holds the image.
    #[test]
    fn random_images_are_aligned_and_bounded() {
        let mut seed: u64 = 0x0123_4567_89ab_cdef;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for case in 0..40 {
            let mut segs = vec![(FLASH_BASE, vec![rnd(256) as u8; 1 + rnd(5000) as usize])];
            let mut at = FLASH_BASE + segs[0].1.len() as u32;
            for _ in 0..rnd(4) {
                at += rnd(9000) as u32;
                let len = 1 + rnd(3000) as usize;
                segs.push((at, vec![rnd(256) as u8; len]));
                at += len as u32;
            }
            let pages = elf_pages(&segs);
            assert!(kiseki_uf2::check_e14(&pages.iter().map(|p| p.0).collect::<Vec<_>>()).is_ok());
            let rom = flashed(SimRom::new(MIB2, &[0x33; 64 * 1024]), &pages)
                .unwrap_or_else(|(_, e)| panic!("case {case}: {e:?}"));
            assert!(holds(&rom, &pages), "case {case}");
            let sectors: std::collections::BTreeSet<u32> =
                pages.iter().map(|p| (p.0 - FLASH_BASE) / SECTOR).collect();
            assert_eq!(rom.erased, sectors, "case {case}");
            for (id, args) in &rom.commands {
                let a = proto::word(args, 0).unwrap_or(0);
                match *id {
                    proto::FLASH_ERASE => assert!(a.is_multiple_of(SECTOR), "case {case}"),
                    proto::WRITE | proto::READ => {
                        assert!(a.is_multiple_of(PAGE), "case {case}");
                        assert!(
                            sectors.contains(&((a - FLASH_BASE) / SECTOR)),
                            "case {case}"
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    /// The UF2 file and PICOBOOT leave the same bytes over the image's
    /// pages, for a contiguous and for a sparse image, from the same old
    /// contents, and erase the same sectors. The rest of the last sector
    /// is NOT compared as equal: PICOBOOT leaves it at 0xFF, the UF2 path
    /// leaves it undefined (datasheet 2.8.4.2 p. 143; the simulator
    /// models that as a pattern): both are asserted as what they are.
    #[test]
    fn uf2_and_picoboot_write_the_same_image_pages() {
        let sparse = vec![
            (
                FLASH_BASE,
                (0..700u32).map(|i| i as u8).collect::<Vec<u8>>(),
            ),
            (FLASH_BASE + 0x1800, vec![0xA5; 300]),
            (FLASH_BASE + 0x7100, vec![0x5A; 20]),
        ];
        let contiguous = vec![(FLASH_BASE, vec![0x42u8; 10_000])];
        for segs in [sparse, contiguous] {
            let refs: Vec<(u32, &[u8])> = segs.iter().map(|(a, d)| (*a, d.as_slice())).collect();
            let elf = crate::image::tests::elf(&refs);
            let (uf2, _) = kiseki_uf2::rp2040_uf2(&elf).unwrap();
            let old = vec![0x11u8; 64 * 1024];
            let mut a = SimRom::new(MIB2, &old);
            a.write_uf2(&uf2).unwrap();
            let pages = kiseki_uf2::rp2040_pages(&elf).unwrap();
            let b = flashed(SimRom::new(MIB2, &old), &pages).unwrap();
            assert!(holds(&a, &pages) && holds(&b, &pages), "image pages");
            assert_eq!(a.erased, b.erased);
            // outside the image's pages: PICOBOOT 0xFF, UF2 undefined
            let have: std::collections::BTreeSet<u32> = pages.iter().map(|p| p.0).collect();
            let mut differs = false;
            for s in &b.erased {
                for k in 0..(SECTOR / PAGE) {
                    let at = FLASH_BASE + s * SECTOR + k * PAGE;
                    if have.contains(&at) {
                        continue;
                    }
                    assert!(b.bytes(at, 256).iter().all(|x| *x == 0xFF));
                    assert!(a.bytes(at, 256).iter().all(|x| *x == super::sim::UNDEFINED));
                    differs = true;
                }
            }
            // the last sector of these images is partly filled
            assert!(differs);
            // beyond the erased sectors both leave the old contents
            assert_eq!(
                a.bytes(FLASH_BASE + 0xA000, 256),
                b.bytes(FLASH_BASE + 0xA000, 256)
            );
        }
    }

    /// Faults: a stall mid-write, a short read, the device vanishing, a
    /// timeout and a wrong read-back each fail loudly at the right stage.
    #[test]
    fn faults_fail_loudly_at_their_stage() {
        let pages = image(20_000, 9);
        let mut rom = SimRom::new(MIB2, &[]);
        rom.stall_on = Some((proto::WRITE, 3));
        let (_, e) = flashed(rom, &pages).unwrap_err();
        assert!(
            matches!(
                e,
                WriteError::Command(Stage::Writing { .. }, PError::Refused { .. })
            ),
            "{e:?}"
        );

        let mut rom = SimRom::new(MIB2, &[]);
        rom.short_read = 4;
        let (_, e) = flashed(rom, &pages).unwrap_err();
        assert!(
            matches!(
                e,
                WriteError::Command(Stage::Verifying, PError::Short { .. })
                    | WriteError::Command(Stage::Verifying, PError::TimedOut { .. })
            ),
            "{e:?}"
        );

        let mut rom = SimRom::new(MIB2, &[]);
        rom.vanish_after = Some(5);
        let (_, e) = flashed(rom, &pages).unwrap_err();
        assert!(
            matches!(
                e,
                WriteError::Command(
                    _,
                    PError::Usb {
                        err: UsbError::Gone,
                        ..
                    }
                )
            ),
            "{e:?}"
        );

        let mut rom = SimRom::new(MIB2, &[]);
        rom.timeout_on = Some((proto::FLASH_ERASE, 2));
        let (rom, e) = flashed(rom, &pages).unwrap_err();
        assert!(
            matches!(
                e,
                WriteError::Command(Stage::Writing { done: 2, .. }, PError::TimedOut { .. })
            ),
            "{e:?}"
        );
        // after a timeout the interface was reset (the ROM may be
        // mid-command), once, and the message says so
        assert_eq!(rom.resets, 1);
        let WriteError::Command(_, pe) = &e else {
            unreachable!()
        };
        assert!(pe.to_string().contains("INTERFACE_RESET"), "{pe}");

        let mut rom = SimRom::new(MIB2, &[]);
        rom.wrong_read_at = Some(FLASH_BASE + 0x1234);
        let (_, e) = flashed(rom, &pages).unwrap_err();
        assert_eq!(
            e,
            WriteError::Mismatch {
                addr: FLASH_BASE + 0x1200
            }
        );

        let mut rom = SimRom::new(MIB2, &[]);
        rom.stall_on = Some((proto::EXCLUSIVE_ACCESS, 0));
        let (rom, e) = flashed(rom, &pages).unwrap_err();
        assert!(matches!(e, WriteError::Command(Stage::Before, _)), "{e:?}");
        assert!(rom.erased.is_empty());
    }

    /// Progress: every sector written, then every sector read back, in order.
    #[test]
    fn progress_writes_then_verifies() {
        use crate::env::Phase;
        let pages = image(20_000, 1);
        let mut seen = Vec::new();
        let mut c = Picoboot::new(SimRom::new(MIB2, &[]));
        write_image(&mut c, &pages, END, &mut || false, &mut |p, d, t| {
            seen.push((p, d, t))
        })
        .unwrap();
        let want: Vec<_> = [Phase::Writing, Phase::Verifying]
            .iter()
            .flat_map(|&p| (1..=5).map(move |d| (p, d, 5)))
            .collect();
        assert_eq!(seen, want);
    }

    /// An interrupt stops between sectors; before the first one nothing is
    /// erased.
    #[test]
    fn interrupts_stop_between_sectors() {
        let pages = image(20_000, 1);
        for (after, want) in [
            (0usize, Stage::Before),
            (2, Stage::Writing { done: 2, total: 5 }),
        ] {
            let mut n = 0;
            let mut c = Picoboot::new(SimRom::new(MIB2, &[]));
            let e = write_image(
                &mut c,
                &pages,
                END,
                &mut || {
                    n += 1;
                    n > after
                },
                &mut |_, _, _| {},
            )
            .unwrap_err();
            assert_eq!(e, WriteError::Interrupted(want));
            assert_eq!(c.into_inner().erased.len(), after);
        }
    }
}
