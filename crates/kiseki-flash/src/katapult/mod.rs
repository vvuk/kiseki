// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Katapult over USB serial (flash slice 2): the frame protocol
//! ([`proto`], pure), the session with its retry rule and read-back
//! ([`client`]), and a simulated bootloader for tests ([`sim`]).

pub mod client;
pub mod proto;
pub mod sim;

#[cfg(test)]
mod tests {
    use super::client::{Client, Stage, transfer};
    use super::sim::{Fault, SimKatapult, SimPort};
    use kiseki_time::World;

    const START: u32 = 0x0800_2000;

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
            &mut |_, _| {},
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
        assert!(e.why.contains("after 8 attempts"), "{}", e.why);
        // bounded: the failing command was sent exactly `attempts` times
        assert_eq!(c.stats.sent, 20 + 8);
        let (got, dev) = written(c, img.len());
        assert_ne!(got, img, "partial image, reported as a failure");
        assert!(!dev.completed);
    }

    #[test]
    fn every_frame_lost_fails_with_the_budget() {
        let clock = World::new(1);
        let mut port = SimPort::new(SimKatapult::skr(&[]), clock.clone());
        port.faults = vec![Fault::CutOff(0)];
        let mut c = Client::new(port, clock.clone());
        let t0 = clock.now();
        let e = c.connect().unwrap_err();
        assert!(e.to_string().contains("8 attempts"));
        // 8 attempts of 500 ms
        assert_eq!(clock.now() - t0, std::time::Duration::from_millis(4000));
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
            &mut |_, _| {},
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
}
