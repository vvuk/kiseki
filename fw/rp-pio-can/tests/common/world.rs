// SPDX-License-Identifier: MIT OR Apache-2.0

//! The bus and the nodes on it, in picoseconds.

use super::Rng;
use super::pio::Pio;
use super::reference::Reference;
use rp_pio_can::programs::{CYCLES_PER_BIT, WORD_BITS};
use rp_pio_can::{
    Block, BusError, Config, Encoded, EnqueueError, Frame, Node, Outcome, RING, Sm, TxToken,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicU8;

pub const US: i64 = 1_000_000;
pub const BIT: i64 = US;
/// The system clock, 125 MHz, and its divider for 40 cycles per bit.
const SYS: f64 = 8_000.0;
const DIVIDER: (i64, i64) = (25, 8);

/// How a node is attached: its clock and its transceiver.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// How much faster than nominal its clock is.
    pub ppm: i64,
    /// From CAN TX over the transceiver back to CAN RX, for a dominant and
    /// for a recessive edge.
    pub loop_delay: (i64, i64),
}

impl Default for Place {
    fn default() -> Self {
        Self {
            ppm: 0,
            loop_delay: (150_000, 180_000),
        }
    }
}

/// This crate on a simulated RP2040.
pub struct Controller {
    pub pio: Pio,
    pub node: Node<8>,
    /// From the interrupt request to the start of the handler.
    pub latency: (i64, i64),
    /// The CPU's time for each access to the block.
    pub access: (i64, i64),
    /// From the look at the edge latch to the write that depends on it.
    pub look: i64,
    /// How many there were.
    pub accesses: usize,
    /// The CPU is held up before this access, for this long.
    pub hold_up: Option<(usize, i64)>,
    /// The CPU stops for good before this access.
    pub dies_at: Option<usize>,
    dead: bool,
    /// It runs a method of the node.
    busy: bool,
    /// Instead, one interrupt in 20 takes this long.
    pub stall: Option<i64>,
    pub outbox: VecDeque<Frame>,
    pub tokens: Vec<TxToken>,
    pub received: Vec<Frame>,
    pub done: Vec<(TxToken, Outcome)>,
    pub errors: Vec<BusError>,
    /// Whether the application has room for a frame.
    pub room: bool,
    /// The test runs a node of its own on this block.
    pub manual: bool,
    pub polls: usize,
    /// What the handler takes to decode a word that is not a regular part of
    /// a frame: nothing, unless a test sets it.
    pub decoding: i64,
    /// The longest interrupt, and when the present one began.
    pub longest: i64,
    began: Option<i64>,
    rng: Rng,
    interrupt: Option<i64>,
}

impl Controller {
    pub fn new(config: Config) -> Self {
        Self {
            pio: Pio::new(),
            node: Node::new(config),
            latency: (2 * US, 2 * US),
            access: (24_000, 80_000),
            look: 80_000,
            accesses: 0,
            hold_up: None,
            dies_at: None,
            dead: false,
            busy: false,
            stall: None,
            outbox: VecDeque::new(),
            tokens: Vec::new(),
            received: Vec::new(),
            done: Vec::new(),
            errors: Vec::new(),
            room: true,
            manual: false,
            polls: 0,
            decoding: 0,
            longest: 0,
            began: None,
            rng: Rng(1),
            interrupt: None,
        }
    }
}

pub enum Kind {
    Pio(Box<Controller>),
    Reference(Box<Reference>),
}

struct Member {
    kind: Kind,
    place: Place,
    steps: i64,
    t: i64,
    /// Levels this node drives, as they reach its own receiver.
    history: VecDeque<(i64, bool)>,
}

/// What a fault does to the level a node hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Inverted,
    Low,
    High,
}

/// A disturbance at one node's receiver, or at all.
#[derive(Clone, Copy, Debug)]
pub struct Fault {
    pub node: Option<usize>,
    pub from: i64,
    pub to: i64,
    pub wire: Wire,
}

pub struct World {
    members: Vec<Member>,
    /// From one node's transceiver to another's.
    pub cable: i64,
    pub faults: Vec<Fault>,
    pub now: i64,
}

impl World {
    pub fn new() -> Self {
        Self {
            members: Vec::new(),
            cable: 0,
            faults: Vec::new(),
            now: 0,
        }
    }

    fn add(&mut self, kind: Kind, place: Place) -> usize {
        self.members.push(Member {
            kind,
            place,
            steps: 0,
            t: 0,
            history: VecDeque::from([(i64::MIN, true)]),
        });
        self.members.len() - 1
    }

    pub fn add_pio(&mut self, place: Place) -> usize {
        self.add_controller(place, Controller::new(Config::default()))
    }

    pub fn add_controller(&mut self, place: Place, c: Controller) -> usize {
        let i = self.add(Kind::Pio(Box::new(c)), place);
        self.pio(i).rng = Rng(i as u64);
        self.start(i);
        i
    }

    fn start(&mut self, i: usize) {
        if self.pio(i).manual {
            return;
        }
        self.with(i, |node, b| node.start(b));
        self.pio(i).accesses = 0;
    }

    /// Reset the chip of node `i`.
    pub fn reset(&mut self, i: usize) {
        *self.pio(i) = Controller::new(Config::default());
        self.start(i);
    }

    pub fn add_reference(&mut self, place: Place) -> usize {
        self.add(Kind::Reference(Box::new(Reference::new())), place)
    }

    pub fn pio(&mut self, i: usize) -> &mut Controller {
        match &mut self.members[i].kind {
            Kind::Pio(c) => c,
            Kind::Reference(_) => panic!("node {i} is a reference"),
        }
    }

    pub fn reference(&mut self, i: usize) -> &mut Reference {
        match &mut self.members[i].kind {
            Kind::Reference(r) => r,
            Kind::Pio(_) => panic!("node {i} is a PIO controller"),
        }
    }

    pub fn send(&mut self, i: usize, f: Frame) {
        match &mut self.members[i].kind {
            Kind::Pio(c) => c.outbox.push_back(f),
            Kind::Reference(r) => r.outbox.push_back(f),
        }
    }

    pub fn received(&self, i: usize) -> &[Frame] {
        match &self.members[i].kind {
            Kind::Pio(c) => &c.received,
            Kind::Reference(r) => &r.received,
        }
    }

    /// What a node has seen, for a failed assertion.
    pub fn story(&self, i: usize) -> String {
        match &self.members[i].kind {
            Kind::Pio(c) => format!(
                "pio {i}: {:?} {:?} {:?}, {:?}, {} polls",
                c.node.counters(),
                c.node.state(),
                c.node.error_counters(),
                c.errors,
                c.polls
            ),
            Kind::Reference(r) => format!(
                "reference {i}: received {}, sent {}, lost {}, overloads {}, {:?}",
                r.received.len(),
                r.sent,
                r.lost,
                r.overloads,
                r.errors
            ),
        }
    }

    /// The bus at the receiver of node `i`.
    pub fn level(&self, i: usize, t: i64) -> bool {
        let mut v = self.members.iter().enumerate().all(|(j, m)| {
            let t = if i == j { t } else { t - self.cable };
            let last = m.history.iter().rev().find(|(at, _)| *at <= t);
            last.is_none_or(|(_, v)| *v)
        });
        for f in &self.faults {
            if f.node.is_none_or(|n| n == i) && (f.from..f.to).contains(&t) {
                v = match f.wire {
                    Wire::Inverted => !v,
                    Wire::Low => false,
                    Wire::High => true,
                };
            }
        }
        v
    }

    /// Run until `done`, looked at every 100 us, or fail at the time limit.
    pub fn run_to(&mut self, limit: i64, done: impl Fn(&mut Self) -> bool) {
        let end = self.now + limit;
        while !done(self) {
            assert!(
                self.now < end,
                "not done after {} us\n{}\n{}",
                limit / US,
                self.story(0),
                self.story(1)
            );
            self.run(100 * US);
        }
    }

    /// What the CPU of node `i` does, while the bus and all PIOs go on.
    pub fn with<T>(&mut self, i: usize, f: impl FnOnce(&mut Node<8>, &mut Access) -> T) -> T {
        let c = self.pio(i);
        let mut node = std::mem::replace(&mut c.node, Node::new(Config::default()));
        c.busy = true;
        let ring = c.pio.ring.clone();
        let world = RefCell::new(&mut *self);
        let r = f(&mut node, &mut Access { world, i, ring });
        let c = self.pio(i);
        c.node = node;
        c.busy = false;
        r
    }

    /// The interrupt of node `i`, or its application.
    fn attend(&mut self, i: usize) {
        let t = self.now;
        let c = self.pio(i);
        if c.busy || c.dead || c.manual {
            return;
        }
        if c.interrupt.is_none() && c.pio.interrupt() {
            let usual = c.rng.range(c.latency.0, c.latency.1);
            let stalled = c.stall.filter(|_| c.rng.range(1, 20) == 1);
            c.interrupt = Some(t + stalled.unwrap_or(usual));
        }
        if c.interrupt.is_some_and(|at| at <= t) {
            c.interrupt = None;
            c.pio.enter();
            c.polls += 1;
            c.began = Some(t);
            let room = if c.room { 8 } else { 0 };
            loop {
                let r = self.with(i, |node, b| *node.poll(b, room));
                let c = self.pio(i);
                c.received.extend(r.frame);
                c.done.extend(r.done);
                c.errors.extend(r.error);
                if !r.more {
                    break;
                }
            }
            let took = self.now - t;
            let c = self.pio(i);
            c.longest = c.longest.max(took);
            c.began = None;
        } else if let Some(f) = c.outbox.front() {
            let f = Encoded::new(f);
            match self.with(i, |node, b| node.enqueue(b, f)) {
                Ok(token) => {
                    let c = self.pio(i);
                    c.tokens.push(token);
                    c.outbox.pop_front();
                }
                Err(EnqueueError::Full) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
    }

    pub fn run(&mut self, time: i64) {
        let end = self.now + time;
        loop {
            let i = (0..self.members.len())
                .min_by_key(|i| self.members[*i].t)
                .unwrap();
            if self.members[i].t >= end {
                break;
            }
            // A handler that runs in here takes time itself.
            self.now = self.now.max(self.members[i].t);
            self.step(i);
            if matches!(self.members[i].kind, Kind::Pio(_)) {
                self.attend(i);
            }
        }
        self.now = self.now.max(end);
        self.faults.retain(|f| f.to > end - 10 * US);
    }

    fn step(&mut self, i: usize) {
        let m = &self.members[i];
        let slow = 1.0 - m.place.ppm as f64 * 1e-6;
        let t = m.t;
        let (level, next, cycle) = match m.kind {
            Kind::Pio(_) => {
                let cycle = (SYS * slow * DIVIDER.0 as f64 / DIVIDER.1 as f64) as i64;
                let clocks = (m.steps + 1) * DIVIDER.0 / DIVIDER.1;
                // Two flip-flops and the cycle that reads them.
                let level = self.level(i, t - 3 * (SYS * slow) as i64);
                (level, (clocks as f64 * SYS * slow) as i64, cycle)
            }
            Kind::Reference(_) => {
                let q = BIT as f64 * slow / Reference::QUANTA as f64;
                let level = self.level(i, t);
                (level, ((m.steps + 1) as f64 * q) as i64, 0)
            }
        };
        let m = &mut self.members[i];
        let out = match &mut m.kind {
            Kind::Pio(c) => {
                c.pio.cycle(level);
                c.pio.tx || !c.pio.tx_driven
            }
            Kind::Reference(r) => {
                r.quantum(level);
                r.out
            }
        };
        m.steps += 1;
        m.t = next;
        if m.history.back().is_some_and(|(_, v)| *v != out) {
            let d = m.place.loop_delay;
            let at = t + if out { d.1 } else { d.0 } + cycle.min(SYS as i64);
            // A pulse shorter than the difference of the delays disappears.
            while m.history.len() > 1 && m.history.back().is_some_and(|(b, _)| *b >= at) {
                m.history.pop_back();
            }
            if m.history.back().is_some_and(|(_, v)| *v != out) {
                m.history.push_back((at, out));
            }
            if m.history.len() > 64 {
                m.history.pop_front();
            }
        }
    }
}

/// Cancel a frame as an application would, between two interrupts.
pub fn cancel(w: &mut World, i: usize, token: TxToken) -> bool {
    w.with(i, |node, b| node.cancel(b, token))
}

/// Ask for recovery from bus-off, between two interrupts.
pub fn recover(w: &mut World, i: usize) {
    w.with(i, |node, b| node.recover(b));
}

/// The registers of node `i`'s PIO block, as its CPU gets at them: time
/// passes with every access.
pub struct Access<'a> {
    world: RefCell<&'a mut World>,
    i: usize,
    ring: Arc<[AtomicU8; RING]>,
}

impl Access<'_> {
    /// `dead` is what a CPU that has stopped reads, which nothing sees.
    fn access<T>(&self, dead: T, f: impl FnOnce(&mut World) -> T) -> T {
        let w = &mut **self.world.borrow_mut();
        let c = w.pio(self.i);
        c.dead |= c.dies_at == Some(c.accesses);
        if c.dead {
            return dead;
        }
        let mut time = c.rng.range(c.access.0, c.access.1);
        time += c
            .hold_up
            .map_or(0, |(at, t)| t * i64::from(at == c.accesses));
        c.accesses += 1;
        let began = c.began.unwrap_or(w.now);
        assert!(w.now - began < 50_000 * US, "the interrupt does not end");
        w.run(time);
        f(w)
    }

    fn request(&self, bits: Option<u32>, on_word: bool) {
        assert!(bits.is_none_or(|n| (1..=160).contains(&n)));
        let cycles = bits.map(|n| i64::from(n * CYCLES_PER_BIT));
        self.access((), |w| w.pio(self.i).pio.request(cycles, on_word));
    }

    /// Let the PIO go on for `n` cycles.
    fn cycles(w: &mut World, i: usize, n: i64) {
        let end = w.members[i].steps + n;
        while w.members[i].steps < end {
            w.run((w.members[i].t - w.now).max(0) + 1);
        }
    }
}

impl Block for Access<'_> {
    fn received(&self) -> u32 {
        self.access(0, |w| w.pio(self.i).pio.written.wrapping_mul(WORD_BITS))
    }
    /// From memory, which takes no time to speak of. What is done with a word
    /// does.
    fn ring(&self) -> &[AtomicU8; RING] {
        let w = &mut **self.world.borrow_mut();
        let time = w.pio(self.i).decoding;
        w.run(time);
        &self.ring
    }

    fn wake_after(&mut self, bits: u32) {
        self.request(Some(bits), false);
    }

    fn wake_on_word(&mut self) {
        self.request(None, true);
    }

    fn put(&mut self, sm: Sm, word: u32) {
        self.access((), |w| w.pio(self.i).pio.put(sm, word));
    }

    fn pending(&self, sm: Sm) -> usize {
        self.access(0, |w| w.pio(self.i).pio.pending(sm))
    }

    fn exec(&mut self, sm: Sm, instruction: u16) {
        self.access((), |w| {
            w.pio(self.i).pio.exec(sm, instruction);
            Self::cycles(w, self.i, 1);
        });
    }

    fn exec_if_quiet(&mut self, sm: Sm, instruction: u16) -> bool {
        self.access(true, |w| {
            if w.pio(self.i).pio.fallen {
                return false;
            }
            let look = w.pio(self.i).look;
            w.run(look);
            w.pio(self.i).pio.exec(sm, instruction);
            Self::cycles(w, self.i, 1);
            true
        })
    }

    fn address(&self, sm: Sm) -> u8 {
        self.access(0, |w| w.pio(self.i).pio.address(sm))
    }

    fn clear(&mut self, sm: Sm) {
        self.access((), |w| w.pio(self.i).pio.clear(sm));
    }

    fn enable(&mut self) {
        self.access((), |w| w.pio(self.i).pio.enable());
    }

    fn settle(&mut self) {
        self.access((), |w| Self::cycles(w, self.i, 4));
    }

    /// Past two flip-flops, which can be before the machines read it.
    fn rx_is_high(&self) -> bool {
        self.access(true, |w| w.level(self.i, w.now - 2 * SYS as i64))
    }

    fn rx_has_fallen(&self) -> bool {
        self.access(false, |w| w.pio(self.i).pio.fallen)
    }

    fn take_rx_fall(&mut self) -> bool {
        self.access(false, |w| std::mem::take(&mut w.pio(self.i).pio.fallen))
    }
}
