// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Polling a future in a loop in thread mode, without yielding to the
//! executor, until it is ready or a bound runs out.
//!
//! For a wait whose end must be acted on within interrupt latency, not
//! executor latency: the STM32F103 single-wire driver bus releases its pin
//! as soon as the USART's transmission is complete
//! (`kiseki-fw-stm32` `driver_bus.rs`). The future is woken by an
//! interrupt handler that sets a flag; the loop sees the flag on its next
//! poll, so only the interrupts that preempt the loop delay it. The waker
//! is a no-op: wake-ups are not needed when the loop polls anyway.

use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

/// Poll `fut` until it is ready (`Some(output)`), or until `expired`
/// returns true after a poll that found it pending (`None`; the future is
/// dropped). `expired` is the bound: a deadline on a running clock.
pub fn until_ready<F: Future>(fut: F, mut expired: impl FnMut() -> bool) -> Option<F::Output> {
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return Some(v);
        }
        if expired() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    /// Pending `n` polls, then ready with `n`; counts its polls.
    struct After<'a> {
        n: u32,
        polls: &'a Cell<u32>,
    }

    impl Future for After<'_> {
        type Output = u32;
        fn poll(self: core::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u32> {
            let p = self.polls.get();
            self.polls.set(p.saturating_add(1));
            if p >= self.n {
                Poll::Ready(self.n)
            } else {
                Poll::Pending
            }
        }
    }

    #[test]
    fn ready_at_once_never_asks_the_bound() {
        let polls = Cell::new(0);
        let r = until_ready(
            After {
                n: 0,
                polls: &polls,
            },
            || panic!("bound asked for a ready future"),
        );
        assert_eq!((r, polls.get()), (Some(0), 1));
    }

    #[test]
    fn returns_on_the_poll_that_finds_it_ready() {
        // The flag set by the "interrupt" is seen on the next poll: no
        // further poll, no other work in between.
        let polls = Cell::new(0);
        let asked = Cell::new(0u32);
        let r = until_ready(
            After {
                n: 5,
                polls: &polls,
            },
            || {
                asked.set(asked.get().saturating_add(1));
                false
            },
        );
        assert_eq!((r, polls.get(), asked.get()), (Some(5), 6, 5));
    }

    #[test]
    fn gives_up_when_the_bound_runs_out() {
        let polls = Cell::new(0);
        let mut clock = 0u32;
        let r = until_ready(
            After {
                n: u32::MAX,
                polls: &polls,
            },
            || {
                clock = clock.saturating_add(1);
                clock >= 100
            },
        );
        assert_eq!((r, polls.get()), (None, 100));
    }

    #[test]
    fn async_blocks_run_through_without_an_executor() {
        // An `async` block over a flag set from outside, as `write_all`
        // then `flush` on the USART: ready once the flag is set.
        let done = Cell::new(false);
        let polls = Cell::new(0u32);
        let fut = core::future::poll_fn(|_| {
            polls.set(polls.get().saturating_add(1));
            if done.get() {
                Poll::Ready(7u8)
            } else {
                Poll::Pending
            }
        });
        let r = until_ready(async { fut.await.saturating_add(1) }, || {
            if polls.get() == 3 {
                done.set(true);
            }
            polls.get() > 10
        });
        assert_eq!((r, polls.get()), (Some(8), 4));
    }
}
