// SPDX-License-Identifier: MIT OR Apache-2.0

//! Between the interrupt handler and the tasks: received frames, and who
//! waits for which frame to be sent.

use crate::{Block, BusError, Config, Encoded, EnqueueError, Frame, Node, Report, TxToken};
use core::task::{Context, Poll, Waker};
use embassy_sync::waitqueue::{MultiWakerRegistration, WakerRegistration};
use heapless::Deque;

/// Tasks that can sleep while they wait for a place in the transmit queue.
const SENDERS: usize = 4;

/// A place in the transmit queue. It is taken for as long as the node has
/// the frame or its sender has not seen the result, so the node always has
/// room for a frame that has a ticket.
enum Ticket {
    Free,
    /// The node has the frame. Without a waker nobody waits for it.
    Sending(TxToken, Option<Waker>),
    Sent,
}

#[repr(C)] // The node first, as in the node the decoder.
pub(crate) struct Queues<const TX: usize, const RX: usize> {
    pub(crate) node: Node<TX>,
    received: Deque<Frame, RX>,
    receiver: WakerRegistration,
    tickets: [Ticket; TX],
    /// Wait for a free ticket. More than these wake each other in turns.
    senders: MultiWakerRegistration<SENDERS>,
    /// The last error on the bus, until somebody takes it.
    pub(crate) last_error: Option<BusError>,
}

impl<const TX: usize, const RX: usize> Queues<TX, RX> {
    pub(crate) const fn new(config: Config) -> Self {
        Self {
            node: Node::new(config),
            received: Deque::new(),
            receiver: WakerRegistration::new(),
            tickets: [const { Ticket::Free }; TX],
            senders: MultiWakerRegistration::new(),
            last_error: None,
        }
    }

    pub(crate) fn start(&mut self, b: &mut impl Block) {
        self.node.start(b);
    }

    /// The interrupt handler's work.
    pub(crate) fn on_interrupt(&mut self, b: &mut impl Block) {
        // Only the handler adds frames, so what is free now is still free
        // when a later report brings the frame.
        let room = RX - self.received.len();
        let Some(report) = self.node.poll(b, room) else {
            return;
        };
        // The frame by reference: taken out of the option it is copied byte
        // by byte.
        let &Report {
            ref frame,
            done,
            error,
        } = report;
        if let Some(frame) = frame {
            let _ = self.received.push_back(*frame);
            self.receiver.wake();
        }
        if let Some((token, _)) = done {
            self.done(token);
        }
        if error.is_some() {
            self.last_error = error;
        }
    }

    fn done(&mut self, token: TxToken) {
        let ticket = self
            .tickets
            .iter_mut()
            .find(|t| matches!(t, Ticket::Sending(of, _) if *of == token));
        let Some(ticket) = ticket else { return };
        match core::mem::replace(ticket, Ticket::Free) {
            Ticket::Sending(_, Some(waker)) => {
                *ticket = Ticket::Sent;
                waker.wake();
            }
            _ => self.senders.wake(),
        }
    }

    /// Queue a frame, with the waker of the task that waits for it to be
    /// sent, if one does. The result is its ticket.
    pub(crate) fn enqueue(
        &mut self,
        b: &mut impl Block,
        frame: &Encoded,
        waker: Option<&Waker>,
    ) -> Result<usize, EnqueueError> {
        let free = self
            .tickets
            .iter_mut()
            .enumerate()
            .find(|(_, t)| matches!(t, Ticket::Free));
        let (i, ticket) = free.ok_or(EnqueueError::Full)?;
        let token = self.node.enqueue(b, *frame)?;
        *ticket = Ticket::Sending(token, waker.cloned());
        Ok(i)
    }

    /// The same, waiting for a free ticket.
    pub(crate) fn poll_enqueue(
        &mut self,
        b: &mut impl Block,
        frame: &Encoded,
        cx: &mut Context<'_>,
    ) -> Poll<Result<usize, EnqueueError>> {
        match self.enqueue(b, frame, Some(cx.waker())) {
            Err(EnqueueError::Full) => {
                self.senders.register(cx.waker());
                Poll::Pending
            }
            r => Poll::Ready(r),
        }
    }

    /// Wait for the frame of a ticket to be sent, and give the ticket back.
    pub(crate) fn poll_sent(&mut self, i: usize, cx: &mut Context<'_>) -> Poll<()> {
        match self.tickets.get_mut(i) {
            Some(Ticket::Sending(_, waker)) => {
                if waker.as_ref().is_none_or(|w| !w.will_wake(cx.waker())) {
                    *waker = Some(cx.waker().clone());
                }
                return Poll::Pending;
            }
            Some(ticket) => *ticket = Ticket::Free,
            None => {}
        }
        self.senders.wake();
        Poll::Ready(())
    }

    /// Nobody waits for the frame of a ticket any more: take it back, or let
    /// it go when it is on its way already.
    pub(crate) fn abandon(&mut self, b: &mut impl Block, i: usize) {
        let Some(ticket) = self.tickets.get_mut(i) else {
            return;
        };
        if let Ticket::Sending(token, waker) = ticket {
            *waker = None;
            if !self.node.cancel(b, *token) {
                return;
            }
        }
        *ticket = Ticket::Free;
        self.senders.wake();
    }

    pub(crate) fn try_receive(&mut self) -> Option<Frame> {
        self.received.pop_front()
    }

    pub(crate) fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Frame> {
        match self.received.pop_front() {
            Some(frame) => Poll::Ready(frame),
            None => {
                self.receiver.register(cx.waker());
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StandardId;
    use crate::common::world::{Controller, Place, US, World};
    use std::ops::Range;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Wake;

    struct Task(AtomicUsize);

    impl Wake for Task {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The queues on a simulated block, node 0, and a conventional
    /// controller, node 1.
    struct Bench {
        w: World,
        q: Queues<2, 3>,
        task: Arc<Task>,
    }

    fn frame(id: u16) -> Frame {
        let id = StandardId::new(id).unwrap();
        Frame::new_data(id, &[1, 2, 3]).unwrap()
    }

    fn short(id: u16) -> Frame {
        Frame::new_data(StandardId::new(id).unwrap(), &[]).unwrap()
    }

    impl Bench {
        fn new() -> Self {
            let mut c = Controller::new(Config::default());
            c.manual = true;
            let mut b = Self {
                w: World::new(),
                q: Queues::new(Config::default()),
                task: Arc::new(Task(AtomicUsize::new(0))),
            };
            b.w.add_controller(Place::default(), c);
            b.w.add_reference(Place::default());
            b.w.with(0, |_, regs| b.q.start(regs));
            b.run(30);
            b
        }

        fn run(&mut self, us: i64) {
            self.run_held_up(us, 0..0);
        }

        /// The interrupt is not served in the time `held`.
        fn run_held_up(&mut self, us: i64, held: Range<i64>) {
            let start = self.w.now;
            while self.w.now < start + us * US {
                self.w.run(US);
                let held = held.contains(&((self.w.now - start) / US));
                if !held && self.w.pio(0).pio.received() > 0 {
                    self.w.with(0, |_, regs| self.q.on_interrupt(regs));
                }
            }
        }

        fn enqueue(&mut self, id: u16) -> Poll<Result<usize, EnqueueError>> {
            let waker = self.task.clone().into();
            let f = Encoded::new(&frame(id));
            self.w.with(0, |_, regs| {
                self.q
                    .poll_enqueue(regs, &f, &mut Context::from_waker(&waker))
            })
        }

        fn sent(&mut self, ticket: usize) -> Poll<()> {
            let waker = self.task.clone().into();
            self.q.poll_sent(ticket, &mut Context::from_waker(&waker))
        }

        fn abandon(&mut self, ticket: usize) {
            self.w.with(0, |_, regs| self.q.abandon(regs, ticket));
        }

        fn wakes(&self) -> usize {
            self.task.0.swap(0, Ordering::Relaxed)
        }

        fn arrived(&self) -> Vec<Frame> {
            self.w.received(1).to_vec()
        }
    }

    /// Two that wait for a place do not wake each other.
    #[test]
    fn two_senders_wait() {
        let mut b = Bench::new();
        b.w.reference(1).acknowledges = false;
        assert!(b.enqueue(1).is_ready() && b.enqueue(2).is_ready());
        let first = b.task.clone();
        b.task = Arc::new(Task(AtomicUsize::new(0)));
        for _ in 0..3 {
            assert_eq!(b.enqueue(4), Poll::Pending);
            let waiting = std::mem::replace(&mut b.task, first.clone());
            assert_eq!(b.enqueue(3), Poll::Pending);
            b.task = waiting;
        }
        assert_eq!((b.wakes(), first.0.load(Ordering::Relaxed)), (0, 0));
    }

    #[test]
    fn a_sender_is_woken_when_its_frame_is_sent() {
        let mut b = Bench::new();
        assert_eq!(b.enqueue(5), Poll::Ready(Ok(0)));
        assert_eq!(b.sent(0), Poll::Pending);
        assert_eq!(b.wakes(), 0);
        b.run(200);
        assert_eq!(b.wakes(), 1);
        assert_eq!(b.sent(0), Poll::Ready(()));
        assert_eq!(b.arrived(), [frame(5)]);
    }

    /// A ticket is free again only when its result has been seen.
    #[test]
    fn a_sender_waits_for_a_ticket() {
        let mut b = Bench::new();
        assert_eq!(b.enqueue(5), Poll::Ready(Ok(0)));
        assert_eq!(b.enqueue(6), Poll::Ready(Ok(1)));
        assert_eq!(b.enqueue(7), Poll::Pending);
        b.run(400);
        assert_eq!(b.arrived().len(), 2);
        assert_eq!(b.wakes(), 2);
        assert_eq!(b.enqueue(7), Poll::Pending);
        assert_eq!(b.sent(1), Poll::Ready(()));
        assert_eq!(b.wakes(), 1);
        assert_eq!(b.enqueue(7), Poll::Ready(Ok(1)));
        b.run(200);
        assert_eq!(b.arrived(), [5, 6, 7].map(frame));
    }

    /// Frames nobody waits for give their tickets back by themselves.
    #[test]
    fn frames_without_a_sender() {
        let mut b = Bench::new();
        for id in 0..10 {
            let f = Encoded::new(&frame(id));
            let r = b.w.with(0, |_, regs| b.q.enqueue(regs, &f, None));
            assert!(r.is_ok());
            b.run(200);
        }
        assert_eq!(b.arrived().len(), 10);
        assert_eq!(b.wakes(), 0);
    }

    #[test]
    fn an_abandoned_frame() {
        let mut b = Bench::new();
        // The second is not on its way yet: it is gone, its ticket at once.
        assert_eq!(b.enqueue(5), Poll::Ready(Ok(0)));
        assert_eq!(b.enqueue(6), Poll::Ready(Ok(1)));
        b.run(40);
        assert_eq!(b.enqueue(7), Poll::Pending);
        b.abandon(1);
        assert_eq!(b.wakes(), 1);
        assert_eq!(b.enqueue(8), Poll::Ready(Ok(1)));
        // The first is on its way: it arrives, and then its ticket is free.
        b.abandon(0);
        assert_eq!(b.enqueue(7), Poll::Pending);
        assert_eq!(b.wakes(), 0);
        b.run(400);
        assert_eq!(b.enqueue(7), Poll::Ready(Ok(0)));
        b.run(200);
        assert_eq!(b.arrived(), [5, 8, 7].map(frame));
        // Sent, but nobody looks at the result.
        b.abandon(0);
        b.abandon(1);
        assert!(b.enqueue(1).is_ready() && b.enqueue(2).is_ready());
    }

    /// One interrupt that comes late can see the end of a frame and the
    /// checksum of the next, with one place left: only one of the two gets
    /// it.
    #[test]
    fn a_backlog_and_one_place_left() {
        let mut both = 0;
        for from in 20..90 {
            for hold in [22, 26, 30] {
                let mut b = Bench::new();
                (1..3).for_each(|id| b.w.send(1, short(id)));
                b.run(300);
                (3..5).for_each(|id| b.w.send(1, short(id)));
                b.run_held_up(400, from..from + hold);
                let mut got = Vec::new();
                for _ in 0..5 {
                    got.extend(std::iter::from_fn(|| b.q.try_receive()));
                    b.run(300);
                }
                if b.q.node.counters().overruns == 0 {
                    assert_eq!(got, [1, 2, 3, 4].map(short), "{from} {hold}");
                    both += 1;
                }
            }
        }
        assert!(both > 100, "{both}");
    }

    /// With the queue full a frame is not acknowledged. Its sender repeats
    /// it until there is room, and nothing is lost.
    #[test]
    fn a_full_receive_queue() {
        let mut b = Bench::new();
        (0..5).for_each(|id| b.w.send(1, frame(id)));
        b.run(2_000);
        assert_eq!(b.w.reference(1).outbox.len(), 2);
        assert!(b.q.node.counters().refused > 0);
        for id in 0..5 {
            assert_eq!(b.q.try_receive(), Some(frame(id)));
            b.run(500);
        }
        assert!(b.w.reference(1).outbox.is_empty());

        let waker = b.task.clone().into();
        let cx = &mut Context::from_waker(&waker);
        assert_eq!(b.q.poll_receive(cx), Poll::Pending);
        assert_eq!(b.wakes(), 0);
        b.w.send(1, frame(9));
        b.run(300);
        assert_eq!(b.wakes(), 1);
        assert_eq!(b.q.poll_receive(cx), Poll::Ready(frame(9)));
    }
}
