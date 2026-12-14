// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Katapult over USB serial (flash slice 2) and CAN (slice 4): the frame
//! protocol ([`proto`], pure), the session with its retry rule and
//! read-back ([`client`]) over any byte [`client::Port`], the CAN admin
//! messages and the node byte stream ([`can`]), and simulated bootloaders
//! for tests ([`sim`]; on CAN [`cansim`]).

pub mod assumed;
pub mod can;
pub mod cansim;
pub mod client;
pub mod proto;
pub mod sim;

#[cfg(test)]
mod tests {
    use super::client::{Client, KError, Stage, transfer};
    use super::sim::{Fault, SimKatapult, SimPort};
    use kiseki_time::World;
    use std::time::Duration;

    const START: u32 = 0x0800_2000;
    const H7_START: u32 = 0x0802_0000;

    fn image(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    /// Run a whole transfer with `faults`; the client, the result.
    fn run(
        img: &[u8],
        faults: Vec<Fault>,
        tweak: impl FnOnce(&mut SimKatapult),
    ) -> (Client<SimPort>, Result<(), super::client::TransferError>) {
        let clock = World::new(7);
        let mut dev = SimKatapult::skr(&[0x11; 9000]);
        tweak(&mut dev);
        let mut port = SimPort::new(dev, clock.clone());
        port.faults = faults;
        let mut c = Client::new(port, clock);
        let info = c.connect().unwrap();
        assert_eq!(info.app_start, START);
        let r = transfer(
            &mut c,
            info.app_start,
            info.block_size as usize,
            img,
            &mut || false,
            &mut |_, _, _| {},
        );
        (c, r)
    }

    fn written(c: Client<SimPort>, len: usize) -> (Vec<u8>, SimKatapult) {
        let p = c.into_port();
        (p.dev.image(len).to_vec(), p.dev)
    }

    #[test]
    fn clean_transfer_writes_verifies_completes() {
        let img = image(5000);
        let (c, r) = run(&img, vec![], |_| {});
        r.unwrap();
        assert_eq!(c.stats.resends, 0);
        let (got, dev) = written(c, 5000);
        assert_eq!(got, img);
        assert!(dev.completed);
        // 5000 bytes -> 79 blocks, last padded 0xFF; three 2 KiB pages
        assert_eq!(dev.pages_written, 3);
        assert_eq!(&dev.flash[5000..5056], &[0xFF; 56]);
        // the old image behind the new one's last page is erased, not kept
        assert!(dev.flash[5000..6144].iter().all(|&b| b == 0xFF));
        // beyond the last written page the old bytes are untouched (no
        // whole-area erase)
        assert_eq!(dev.flash[6144], 0x11);
    }

    #[test]
    fn every_fault_is_recovered_by_resending() {
        use std::time::Duration;
        let img = image(1500);
        for f in [
            Fault::DropSend(3),
            Fault::CorruptSend(3),
            Fault::TruncateSend(3),
            Fault::DropReply(3),
            Fault::CorruptReply(3),
            Fault::DelayReply(3, Duration::from_millis(700)),
            Fault::LongLength(3),
            Fault::CorruptSend(30),
        ] {
            let (c, r) = run(&img, vec![f.clone()], |_| {});
            r.unwrap_or_else(|e| panic!("{f:?}: {e:?}"));
            assert!(c.stats.resends >= 1, "{f:?}");
            assert!(c.stats.resends <= 3, "{f:?}: {:?}", c.stats);
            let (got, dev) = written(c, img.len());
            assert_eq!(got, img, "{f:?}");
            assert!(dev.completed);
        }
    }

    #[test]
    fn one_nack_then_silence_until_a_valid_frame() {
        let mut d = SimKatapult::skr(&[]);
        let good = super::proto::encode(super::proto::CONNECT, &[]).unwrap();
        let mut bad = good.clone();
        bad[4] ^= 1;
        let r1 = d.feed(&bad);
        assert_eq!(r1, super::proto::encode(super::proto::NACK, &[]).unwrap());
        assert!(d.feed(&bad).is_empty(), "second bad frame: no reply");
        assert!(d.feed(&bad).is_empty());
        assert!(!d.feed(&good).is_empty());
        assert_eq!(
            d.feed(&bad),
            super::proto::encode(super::proto::NACK, &[]).unwrap(),
            "NACK again after a valid frame"
        );
    }

    #[test]
    fn a_swallowed_resend_is_accepted_on_a_later_one() {
        let img = image(600);
        // host frame 2 (CONNECT is 0, block 0 is 1) carries a long length:
        // it gets no reply, its first resend is swallowed as its tail
        let (c, r) = run(&img, vec![Fault::LongLength(2)], |_| {});
        r.unwrap();
        assert!(c.stats.timeouts >= 1);
        assert!(
            c.stats.resends >= 1 && c.stats.resends <= 2,
            "{:?}",
            c.stats
        );
        let (got, dev) = written(c, img.len());
        assert_eq!(got, img);
        assert!(dev.bad_frames >= 1);
    }

    #[test]
    fn busy_is_waited_out() {
        let clock = World::new(1);
        let mut dev = SimKatapult::skr(&[]);
        dev.busy = 2;
        let mut c = Client::new(SimPort::new(dev, clock.clone()), clock);
        c.connect().unwrap();
        assert_eq!(c.stats.resends, 2);
    }

    #[test]
    fn retries_are_bounded_and_a_cut_off_fails_loudly() {
        let img = image(4000);
        let (c, r) = run(&img, vec![Fault::CutOff(20)], |_| {});
        let e = r.unwrap_err();
        assert!(matches!(e.stage, Stage::Writing { done: 19, .. }), "{e:?}");
        assert!(
            e.why
                .contains("no reply from Katapult to SEND_BLOCK for 10.0 s"),
            "{}",
            e.why
        );
        assert!(
            matches!(e.error, Some(KError::Silent { sends: 7, .. })),
            "{e:?}"
        );
        // bounded: the resends are spaced 0.5, 1, 2, 2, 2, 2 s inside the
        // 10 s bound: 7 sends of the failing block
        assert_eq!(c.stats.sent, 20 + 7);
        let (got, dev) = written(c, img.len());
        assert_ne!(got, img, "partial image, reported as a failure");
        assert!(!dev.completed);
    }

    #[test]
    fn every_frame_lost_fails_at_the_stall_bound() {
        let clock = World::new(1);
        let mut port = SimPort::new(SimKatapult::skr(&[]), clock.clone());
        port.faults = vec![Fault::CutOff(0)];
        let mut c = Client::new(port, clock.clone());
        let t0 = clock.now();
        let e = c.connect().unwrap_err();
        assert!(e.to_string().contains("for 10.0 s"), "{e}");
        assert_eq!(clock.now() - t0, Duration::from_secs(10));
        assert_eq!(c.stats.sent, 7);
    }

    /// Replies that answer but refuse to serve (busy, as NACKs would) use
    /// up the attempts at once: a live bootloader that never takes the
    /// command fails without waiting for the stall bound.
    #[test]
    fn busy_replies_use_up_the_attempts() {
        let clock = World::new(1);
        let mut dev = SimKatapult::skr(&[]);
        dev.busy = 100;
        let mut c = Client::new(SimPort::new(dev, clock.clone()), clock.clone());
        let t0 = clock.now();
        let e = c.connect().unwrap_err();
        assert!(matches!(e, KError::NoReply { attempts: 8, .. }), "{e:?}");
        assert!(
            clock.now() - t0 < Duration::from_secs(5),
            "{:?}",
            clock.now() - t0
        );
    }

    /// Image across all three 128 KiB sectors of the Manta's application
    /// area (old image everywhere, so every sector is erased).
    fn h723_run(
        stall: Duration,
        blocking: bool,
        tweak: impl FnOnce(&mut SimPort),
    ) -> (
        Client<SimPort>,
        Vec<u8>,
        Result<(), super::client::TransferError>,
    ) {
        let clock = World::new(5);
        let dev = SimKatapult::h723(&vec![0x11; 384 * 1024], stall);
        let mut port = SimPort::new(dev, clock.clone());
        port.blocking_writes = blocking;
        tweak(&mut port);
        let mut c = Client::new(port, clock);
        let info = c.connect().unwrap();
        assert_eq!(info.app_start, H7_START);
        let img = image(2 * 128 * 1024 + 5000);
        let r = transfer(&mut c, H7_START, 64, &img, &mut || false, &mut |_, _, _| {});
        (c, img, r)
    }

    /// Progress: every block written, then every block read back, in order.
    #[test]
    fn progress_writes_then_verifies() {
        use crate::env::Phase;
        let clock = World::new(7);
        let dev = SimKatapult::skr(&[0x11; 9000]);
        let mut c = Client::new(SimPort::new(dev, clock.clone()), clock);
        let info = c.connect().unwrap();
        let img = image(1000);
        let block = info.block_size as usize;
        let n = img.len().div_ceil(block);
        let mut seen = Vec::new();
        transfer(
            &mut c,
            info.app_start,
            block,
            &img,
            &mut || false,
            &mut |p, d, t| seen.push((p, d, t)),
        )
        .unwrap();
        let want: Vec<_> = [Phase::Writing, Phase::Verifying]
            .iter()
            .flat_map(|&p| (1..=n).map(move |d| (p, d, n)))
            .collect();
        assert_eq!(seen, want);
    }

    /// hwtest 271: the first SEND_BLOCK of each H723 sector stalls the
    /// bootloader 4 s (the datasheet's maximum). With the bytes buffered
    /// (the host's write does not block) and with a write that blocks while
    /// the device erases, the image is written, verified and completed,
    /// every block in order, each resend for the block being waited on.
    #[test]
    fn erase_stalls_of_4_s_at_every_sector_are_waited_out() {
        for blocking in [false, true] {
            let (c, img, r) = h723_run(Duration::from_secs(4), blocking, |_| {});
            r.unwrap_or_else(|e| panic!("blocking {blocking}: {e:?}"));
            let st = c.stats;
            let dev = c.into_port().dev;
            assert_eq!(dev.stalls, 3, "blocking {blocking}");
            assert_eq!(dev.reerased, 0, "blocking {blocking}");
            assert!(dev.completed);
            assert_eq!(dev.image(img.len()), img.as_slice());
            assert!(st.resends >= 3, "blocking {blocking}: {st:?}");
            assert_eq!(st.blocked_sends, 0);
            // in order: each address appears first after its predecessor,
            // and a repeat is always of the block just sent
            let mut last = None;
            for a in &dev.block_addrs {
                match last {
                    Some(l) if *a == l => {}
                    Some(l) => assert_eq!(*a, l + 64, "blocking {blocking}"),
                    None => assert_eq!(*a, H7_START),
                }
                last = Some(*a);
            }
        }
    }

    /// The simulated Katapult's resend rules (`docs/katapult-interface.md`
    /// "Flash erase and resends"), on the H723 with an old image.
    #[test]
    fn the_sim_models_the_resend_rules() {
        let sock = |d: &mut SimKatapult, a: u32, fill: u8| {
            let mut p = a.to_le_bytes().to_vec();
            p.extend([fill; 64]);
            let out = d.feed(&super::proto::encode(super::proto::SEND_BLOCK, &p).unwrap());
            // the reply kind: ACK or ERROR
            out[2] == super::proto::ACK
        };
        let mut d = SimKatapult::h723(&vec![0x11; 384 * 1024], Duration::from_secs(4));
        let _ = d.take_stall();
        assert!(sock(&mut d, H7_START, 0x22));
        assert_eq!(d.stalls, 1);
        // identical resend: acked, no second erase
        assert!(sock(&mut d, H7_START, 0x22));
        assert_eq!(d.stalls, 1);
        assert!(sock(&mut d, H7_START + 64, 0x33));
        // identical resend of a later block: acked; different bytes: error
        assert!(sock(&mut d, H7_START + 64, 0x33));
        assert!(!sock(&mut d, H7_START + 64, 0x44));
        assert_eq!(d.image(128)[64..], [0x33; 64]);
        // the sector start again after a later block: erased again, the
        // later block is gone
        assert!(sock(&mut d, H7_START, 0x22));
        assert_eq!((d.stalls, d.reerased), (2, 1));
        assert_eq!(d.image(128)[64..], [0xFF; 64]);
    }

    /// A bootloader that stays busy past the 10 s bound fails, with the
    /// time and the stage, and without COMPLETE.
    #[test]
    fn a_stall_past_the_bound_fails_with_the_message() {
        for blocking in [false, true] {
            let (c, _, r) = h723_run(Duration::from_secs(12), blocking, |_| {});
            let e = r.unwrap_err();
            assert_eq!(
                e.stage,
                Stage::Writing {
                    done: 0,
                    total: 4175
                },
                "{blocking}"
            );
            assert!(
                e.why
                    .starts_with("no reply from Katapult to SEND_BLOCK for 10.0 s"),
                "{blocking}: {}",
                e.why
            );
            if blocking {
                assert!(e.why.contains("send blocked"), "{}", e.why);
                assert_eq!(c.stats.blocked_sends, 1);
            }
            assert!(!c.into_port().dev.completed);
        }
    }

    #[test]
    fn wrong_read_back_fails_before_complete() {
        let img = image(1000);
        let (c, r) = run(&img, vec![], |d| d.wrong_read_back = Some(START + 640));
        let e = r.unwrap_err();
        assert_eq!(e.stage, Stage::Mismatch { addr: START + 640 });
        assert!(!written(c, 0).1.completed);
    }

    #[test]
    fn interrupt_between_blocks_leaves_the_bootloader_waiting() {
        let img = image(2000);
        let clock = World::new(1);
        let mut c = Client::new(SimPort::new(SimKatapult::skr(&[]), clock.clone()), clock);
        c.connect().unwrap();
        let mut n = 0;
        let e = transfer(
            &mut c,
            START,
            64,
            &img,
            &mut || {
                n += 1;
                n > 5
            },
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert_eq!(e.stage, Stage::Writing { done: 5, total: 32 });
        let dev = c.into_port().dev;
        assert!(!dev.completed);
        assert_eq!(dev.commands.iter().filter(|&&k| k == 0x12).count(), 5);
    }

    #[test]
    fn first_block_elsewhere_is_refused() {
        let clock = World::new(1);
        let mut c = Client::new(SimPort::new(SimKatapult::skr(&[]), clock.clone()), clock);
        c.connect().unwrap();
        let e = c.send_block(START + 64, &[0; 64]).unwrap_err();
        assert!(matches!(e, super::client::KError::Refused { .. }));
    }

    /// A reply delayed past the timeout makes the client resend; a
    /// bootloader that refuses the rewritten block answers the resend with
    /// its error reply, which arrives while the client waits for the next
    /// block. It must not be taken as a refusal of that block (review
    /// finding 3).
    #[test]
    fn a_late_error_reply_is_not_a_refusal_of_the_next_block() {
        use std::time::Duration;
        let img = image(2000);
        for k in [1, 2, 5, 20] {
            let (c, r) = run(
                &img,
                vec![Fault::DelayReply(k, Duration::from_millis(700))],
                |d| d.refuse_rewrite = true,
            );
            r.unwrap_or_else(|e| panic!("block frame {k}: {e:?}"));
            assert!(c.stats.errors >= 1, "{k}: {:?}", c.stats);
            let (got, dev) = written(c, img.len());
            assert_eq!(got, img, "{k}");
            assert!(dev.completed);
        }
    }

    /// Replies that arrive twice (and late copies of earlier ones) are
    /// matched on their command and address: a stale acknowledgement is
    /// never taken for another block's (finding 3).
    #[test]
    fn duplicated_replies_are_matched_by_address() {
        use std::time::Duration;
        let img = image(2000);
        let faults = vec![
            Fault::DuplicateReply(1),
            Fault::DuplicateReply(2),
            Fault::DelayReply(3, Duration::from_millis(520)),
            Fault::DuplicateReply(7),
            Fault::DelayReply(9, Duration::from_millis(1200)),
            Fault::DuplicateReply(40),
        ];
        let (c, r) = run(&img, faults, |_| {});
        r.unwrap();
        assert!(c.stats.skipped >= 3, "{:?}", c.stats);
        let (got, dev) = written(c, img.len());
        assert_eq!(got, img);
        // every block was sent at least once, in order of first sending
        let mut first: Vec<u32> = Vec::new();
        for a in &dev.block_addrs {
            if !first.contains(a) {
                first.push(*a);
            }
        }
        let want: Vec<u32> = (0..32).map(|i| START + 64 * i).collect();
        assert_eq!(first, want);
    }

    /// A genuine error reply, repeated after the resend, is a refusal.
    #[test]
    fn an_error_reply_twice_is_a_refusal() {
        let clock = World::new(1);
        let mut c = Client::new(SimPort::new(SimKatapult::skr(&[]), clock.clone()), clock);
        c.connect().unwrap();
        let e = c.send_block(START + 64, &[0; 64]).unwrap_err();
        assert!(matches!(e, super::client::KError::Refused { .. }), "{e:?}");
        assert_eq!(c.stats.errors, 2);
        assert_eq!(c.stats.sent, 3, "CONNECT, the block, one resend");
    }

    /// A corrupted length byte while the bootloader discards (rather than
    /// rescans) the bytes it swallowed: a block whose data holds a frame
    /// start with the longest length would capture every identical resend;
    /// the filler before each resend after a timeout prevents that (review
    /// finding 4).
    #[test]
    fn a_resend_after_a_corrupted_length_is_not_swallowed_again() {
        // the pattern 01 88 xx 1e (a start with 30 words) in every block at
        // every offset that matters
        let mut img = Vec::new();
        for off in [16usize, 24, 36, 48, 56, 60] {
            let mut b = vec![0x33u8; 64];
            b[off - 4..off].copy_from_slice(&[0x01, 0x88, 0x12, 0x1E]);
            img.extend_from_slice(&b);
        }
        for model in ["rescan", "discard"] {
            for k in 1..=6 {
                let (c, r) = run(&img, vec![Fault::LongLength(k)], |d| {
                    if model == "discard" {
                        d.discard_swallowed();
                    }
                });
                r.unwrap_or_else(|e| panic!("{model}, frame {k}: {e:?}"));
                assert!(c.stats.resends <= 3, "{model} {k}: {:?}", c.stats);
                assert!(c.stats.fillers >= 1, "{model} {k}");
                let (got, _) = written(c, img.len());
                assert_eq!(got, img, "{model} {k}");
            }
        }
    }

    /// Property: for images of random segments and every block size, every
    /// SEND_BLOCK and REQUEST_BLOCK address lies in [application start,
    /// flash end) and the bootloader's area is never addressed (review
    /// note 12).
    #[test]
    fn every_address_lies_in_the_application_area() {
        let flash_end: u32 = START + 504 * 1024;
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for case in 0..60 {
            let mut segs: Vec<(u32, Vec<u8>)> = Vec::new();
            let mut at = START;
            for _ in 0..1 + rnd(4) {
                let len = 1 + rnd(3000) as usize;
                segs.push((at, vec![rnd(256) as u8; len]));
                at += len as u32 + rnd(700) as u32;
            }
            let refs: Vec<(u32, &[u8])> = segs.iter().map(|(a, d)| (*a, d.as_slice())).collect();
            let elf = crate::image::tests::elf(&refs);
            let img = crate::image::flat_binary(&elf, START, flash_end).unwrap();
            // block sizes that divide the simulated 2 KiB page
            let bs = [4u32, 8, 16, 32, 64][rnd(5) as usize];
            let clock = World::new(case);
            let mut dev = SimKatapult::skr(&[]);
            dev.info.block_size = bs;
            let mut c = Client::new(SimPort::new(dev, clock.clone()), clock);
            let info = c.connect().unwrap();
            transfer(
                &mut c,
                info.app_start,
                bs as usize,
                &img,
                &mut || false,
                &mut |_, _, _| {},
            )
            .unwrap_or_else(|e| panic!("case {case}: {e:?}"));
            let dev = c.into_port().dev;
            assert!(dev.completed);
            assert!(!dev.block_addrs.is_empty());
            for a in &dev.block_addrs {
                assert!(
                    (START..flash_end).contains(a) && (a - START).is_multiple_of(bs),
                    "case {case}: {a:#x}"
                );
                assert!(a + bs <= flash_end, "case {case}: {a:#x}");
            }
            assert_eq!(dev.image(img.len()), img.as_slice(), "case {case}");
        }
    }

    /// Property, odd block sizes (delta review finding 1): with block sizes
    /// that do not divide the page or the application area and images that
    /// reach up to the flash end, either the extent check refuses or every
    /// address sent, block-padded tail included, lies below the flash end.
    #[test]
    fn odd_block_sizes_never_address_past_the_flash_end() {
        let flash_end: u32 = START + 504 * 1024;
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut refused, mut sent) = (0, 0);
        for case in 0..12 {
            let bs = [12u32, 60, 112, 20, 44][case as usize % 5];
            // every other image ends exactly at the flash end
            let tail = if case % 2 == 0 { 0 } else { rnd(200) as u32 };
            let segs: Vec<(u32, Vec<u8>)> = vec![
                (START, vec![rnd(256) as u8; 1 + rnd(300) as usize]),
                (flash_end - 64 - tail, vec![rnd(256) as u8; 64]),
            ];
            let refs: Vec<(u32, &[u8])> = segs.iter().map(|(a, d)| (*a, d.as_slice())).collect();
            let elf = crate::image::tests::elf(&refs);
            let img = crate::image::flat_binary(&elf, START, flash_end).unwrap();
            let fits = crate::katflow::check_extent(START, bs, img.len(), flash_end);
            let padded =
                u64::from(START) + (img.len() as u64).div_ceil(u64::from(bs)) * u64::from(bs);
            assert_eq!(fits.is_ok(), padded <= u64::from(flash_end), "case {case}");
            if fits.is_err() {
                refused += 1;
                continue;
            }
            sent += 1;
            let clock = World::new(case);
            let mut dev = SimKatapult::skr(&[]);
            dev.info.block_size = bs;
            // pages of one block: the simulation buffers whole pages
            dev.page = bs as usize;
            let mut c = Client::new(SimPort::new(dev, clock.clone()), clock);
            let info = c.connect().unwrap();
            transfer(
                &mut c,
                info.app_start,
                bs as usize,
                &img,
                &mut || false,
                &mut |_, _, _| {},
            )
            .unwrap_or_else(|e| panic!("case {case} bs {bs}: {e:?}"));
            let dev = c.into_port().dev;
            for a in &dev.block_addrs {
                assert!(a + bs <= flash_end, "case {case}: {a:#x}");
            }
            assert_eq!(dev.image(img.len()), img.as_slice(), "case {case}");
        }
        assert!(refused > 0 && sent > 0, "refused {refused} sent {sent}");
    }

    /// The simulated bootloader answers an address past its flash with the
    /// error reply instead of panicking.
    #[test]
    fn the_simulation_refuses_a_block_past_its_flash() {
        let clock = World::new(3);
        let mut dev = SimKatapult::skr(&[]);
        dev.info.block_size = 60;
        let mut c = Client::new(SimPort::new(dev, clock.clone()), clock);
        c.connect().unwrap();
        assert!(c.preflight(START, 0x0807_ffdc, 60).is_err());
    }

    /// The largest block accepted can be read back: its REQUEST_BLOCK reply
    /// (echo, address, block) fits a frame; one word more would not.
    #[test]
    fn the_largest_block_can_be_read_back() {
        use super::proto::{ACK, encode};
        let m = crate::katflow::MAX_BLOCK as usize;
        assert!(encode(ACK, &vec![0; 8 + m]).is_some());
        assert!(encode(ACK, &vec![0; 8 + m + 4]).is_none());
    }

    /// The pre-flight reads two blocks and writes nothing.
    #[test]
    fn preflight_reads_and_writes_nothing() {
        let clock = World::new(1);
        let mut c = Client::new(
            SimPort::new(SimKatapult::skr(&[0x42; 4096]), clock.clone()),
            clock,
        );
        c.connect().unwrap();
        let (a, b) = c.preflight(START, START + 64 * 40, 64).unwrap();
        assert_eq!(a, vec![0x42; 64]);
        assert_eq!(b, vec![0x42; 64]);
        let dev = c.into_port().dev;
        assert!(dev.block_addrs.is_empty() && dev.erased.is_empty());
    }

    /// The first block's description.
    #[test]
    fn first_block_description() {
        use crate::katflow::describe_first_block as d;
        let end = START + 504 * 1024;
        assert!(d(&[0xFF; 64], START, end).starts_with("erased"));
        let mut v = vec![0u8; 64];
        v[0..4].copy_from_slice(&0x2002_4000u32.to_le_bytes());
        v[4..8].copy_from_slice(&0x0800_31c5u32.to_le_bytes());
        assert!(d(&v, START, end).starts_with("application firmware"));
        v[4..8].copy_from_slice(&0x0800_31c4u32.to_le_bytes());
        assert!(d(&v, START, end).starts_with("neither"));
        assert!(d(&[0; 64], START, end).starts_with("neither"));
    }
}
