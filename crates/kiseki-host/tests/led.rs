// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chain, host client to simulated device over the CAN
//! framing in virtual time: chunked frames, the atomic latch, latest
//! wins, the reset gap, refusals. The simulated chain reads the waveform
//! the firmware's encoder produces against the datasheet windows.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::{Client, World};
use kiseki_link::canlink::CanLink;
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, spawn_virtual};
use std::time::Duration;

type Link = CanLink<VirtualCan>;

fn setup(neopixel: bool) -> (Client<Link>, SimHandle) {
    let clock = World::new(11);
    let (h, d) = can_pair(&clock, 3);
    for e in [&h, &d] {
        e.link().delay_handle().set(Duration::from_micros(100));
    }
    let cfg = SimConfig {
        neopixel,
        ..SimConfig::default()
    };
    let sim = spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), cfg);
    (
        Client::new(CanLink::with_clock(h, 0x100, 0x101, clock)),
        sim,
    )
}

fn settle(c: &mut Client<Link>) {
    c.pump(Duration::from_millis(20)).unwrap();
}

#[test]
fn a_long_frame_goes_in_chunks_and_shows_at_once() {
    let (mut c, sim) = setup(true);
    let info = c.led_info().unwrap();
    assert_eq!((info.chains, info.max_bytes), (1, 256));
    // 60 RGB LEDs: 180 bytes, six CAN-sized messages.
    let frame: Vec<u8> = (0..180u32).map(|i| (i * 7 + 3) as u8).collect();
    c.led_frame(0, &frame).unwrap();
    settle(&mut c);
    let leds = sim.outputs().leds;
    assert_eq!(leds.shown, frame);
    assert_eq!(leds.frames.len(), 1, "one frame on the wire, never a part");
    assert_eq!(leds.errors, 0);
    // 180 bytes at 1.25 us per bit = 1.8 ms on the wire.
    let (t0, t1, _) = &leds.frames[0];
    let ticks = t1.wrapping_sub(*t0);
    let want = (1.8e-3 * sim.clock().true_rate()) as u32;
    assert!(ticks.abs_diff(want) <= want / 50 + 2, "{ticks} vs {want}");
    let info = c.led_info().unwrap();
    assert_eq!((info.frames, info.refused), (1, 0));
}

#[test]
fn rapid_frames_never_tear_and_the_last_one_wins() {
    let (mut c, sim) = setup(true);
    // Every frame is one colour byte repeated, so a mix would show.
    for v in 1..=40u8 {
        c.led_frame(0, &[v; 96]).unwrap();
    }
    settle(&mut c);
    let leds = sim.outputs().leds;
    assert_eq!(leds.errors, 0, "busy line or reset gap violated");
    assert_eq!(leds.shown, vec![40u8; 96]);
    assert!(leds.frames.len() < 40, "frames were replaced while waiting");
    for (i, (_, _, f)) in leds.frames.iter().enumerate() {
        assert!(
            f.len() == 96 && f.iter().all(|b| *b == f[0]),
            "frame {i} torn: {f:?}"
        );
    }
    // Starts are ordered and at least a frame plus the reset time apart.
    for w in leds.frames.windows(2) {
        let gap = w[1].0.wrapping_sub(w[0].1);
        let min = (80e-6 * sim.clock().true_rate()) as u32;
        assert!((gap as i32) >= min as i32, "gap {gap} < {min}");
    }
    assert_eq!(c.led_info().unwrap().frames, 40);
}

#[test]
fn refused_writes_are_counted_and_show_nothing() {
    let (mut c, sim) = setup(true);
    c.led_frame(0, &[9, 9, 9]).unwrap();
    settle(&mut c);
    let w = LedWrite {
        chain: 0,
        offset: 250,
        len: 10,
        data: [1; LED_CHUNK_BYTES],
        show: Some(3),
    };
    c.led_write(&w).unwrap();
    c.led_write(&LedWrite { chain: 3, ..w }).unwrap();
    settle(&mut c);
    assert_eq!(c.led_info().unwrap().refused, 2);
    let leds = sim.outputs().leds;
    assert_eq!(
        (leds.frames.len(), leds.shown.as_slice()),
        (1, &[9u8, 9, 9][..])
    );
}

#[test]
fn a_device_without_a_chain_reports_none() {
    let (mut c, sim) = setup(false);
    assert_eq!(c.led_info().unwrap().chains, 0);
    c.led_frame(0, &[1, 2, 3]).unwrap();
    settle(&mut c);
    assert!(sim.outputs().leds.frames.is_empty());
    assert_eq!(c.led_info().unwrap().refused, 1);
}
