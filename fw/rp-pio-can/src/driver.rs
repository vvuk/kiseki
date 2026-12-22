// SPDX-License-Identifier: MIT OR Apache-2.0

//! The controller on embassy-rp.

use crate::programs::{self, DividerError, PROGRAM, Setup};
use crate::queues::Queues;
use crate::{
    Block, BusError, BusState, Config, Counters, Encoded, EnqueueError, Filter, Frame, Sm,
};
use core::cell::RefCell;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::Poll;
use critical_section::Mutex;
use embassy_rp::gpio::Bank;
use embassy_rp::interrupt::typelevel::{Binding, Handler, Interrupt};
use embassy_rp::pac;
use embassy_rp::pac::io::vals::Gpio0ctrlFuncsel as Function;
use embassy_rp::pio::PioPin;
use embassy_rp::{Peri, PeripheralType, clocks, interrupt, peripherals};

/// Frames that can wait to be sent.
pub const TX_QUEUE: usize = 4;
/// Received frames that can wait to be read. The next one is not
/// acknowledged, so that its sender repeats it.
pub const RX_QUEUE: usize = 64;

/// What a [`Can`] and the interrupt handler of its block share.
type Shared = Mutex<RefCell<Option<Inner>>>;

#[repr(C)]
struct Inner {
    queues: Queues<TX_QUEUE, RX_QUEUE>,
    registers: Registers,
}

trait SealedInstance {
    fn parts() -> Parts;
}

/// What differs between the PIO blocks.
struct Parts {
    pio: pac::pio::Pio,
    function: Function,
    shared: &'static Shared,
    reset: fn(&mut pac::resets::regs::Peripherals, bool),
    disable: fn(),
}

/// A PIO block that can be a CAN controller.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static {
    /// The block's second interrupt. embassy-rp's own PIO driver uses the
    /// first.
    type Interrupt: Interrupt;
}

macro_rules! instance {
    ($pio:ident, $function:ident, $irq:ident, $reset:ident) => {
        impl SealedInstance for peripherals::$pio {
            fn parts() -> Parts {
                static SHARED: Shared = Mutex::new(RefCell::new(None));
                Parts {
                    pio: pac::$pio,
                    function: Function::$function,
                    shared: &SHARED,
                    reset: |r, v| r.$reset(v),
                    disable: interrupt::typelevel::$irq::disable,
                }
            }
        }
        impl Instance for peripherals::$pio {
            type Interrupt = interrupt::typelevel::$irq;
        }
    };
}

instance!(PIO0, PIO0_0, PIO0_IRQ_1, set_pio0);
instance!(PIO1, PIO1_0, PIO1_IRQ_1, set_pio1);

/// The interrupt handler, for `bind_interrupts!`.
pub struct InterruptHandler<T: Instance> {
    _block: PhantomData<T>,
}

impl<T: Instance> Handler<T::Interrupt> for InterruptHandler<T> {
    #[allow(unsafe_code)]
    // The trait's method is unsafe.
    // Not inlined, so that its name puts it in RAM (`rp-pio-can.x`).
    #[inline(never)]
    unsafe fn on_interrupt() {
        with(T::parts().shared, |i| {
            i.queues.on_interrupt(&mut i.registers);
        });
    }
}

/// `None` before [`Can::new`] and after the drop: the interrupt is off then.
fn with<R>(shared: &Shared, f: impl FnOnce(&mut Inner) -> R) -> Option<R> {
    critical_section::with(|cs| Some(f(shared.borrow(cs).try_borrow_mut().ok()?.as_mut()?)))
}

/// Why there is no controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NewError {
    /// The system clock cannot be divided down to the bit rate.
    Divider(DividerError),
    /// RX and TX must be pins of bank 0.
    Pin,
}

/// A CAN controller on a PIO block.
///
/// All methods take `&self`, so one task can receive while others send. Let
/// only one wait in [`receive`](Self::receive). Create, use and drop it on
/// the same core: the interrupt is that core's.
///
/// Dropping it leaves the bus: a frame on its way is cut short.
pub struct Can<'d> {
    parts: Parts,
    pins: [usize; 2],
    _peripherals: PhantomData<&'d mut ()>,
}

impl<'d> Can<'d> {
    /// Take the block and the pins, and join the bus at its next free
    /// moment.
    ///
    /// Both pins get the chip's pull-up. It holds CAN TX recessive only from
    /// here on: until then the pin has its pull-down, so if the transceiver
    /// has no pull-up of its own the board needs one.
    pub fn new<T: Instance>(
        _pio: Peri<'d, T>,
        rx: Peri<'d, impl PioPin>,
        tx: Peri<'d, impl PioPin>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        bit_rate: u32,
        config: Config,
    ) -> Result<Self, NewError> {
        #[allow(irrefutable_let_patterns)]
        let (Bank::Bank0, Bank::Bank0) = (rx.bank(), tx.bank()) else {
            return Err(NewError::Pin);
        };
        let divider =
            programs::divider(clocks::clk_sys_freq(), bit_rate).map_err(NewError::Divider)?;
        let parts = T::parts();
        let (rx, tx) = (rx.pin(), tx.pin());
        let mut registers = Registers {
            pio: parts.pio,
            rx,
            latch: pac::IO_BANK0.intr(usize::from(rx / 8)),
            // Four bits for each pin, of which bit 2 is the falling edge.
            edge: 1 << (rx % 8 * 4 + 2),
            cycle: u32::from(divider.0) + 1,
        };
        let mut queues = Queues::new(config);

        critical_section::with(|cs| {
            for pin in [rx, tx] {
                pac::PADS_BANK0.gpio(usize::from(pin)).modify(|w| {
                    w.set_pue(true);
                    w.set_pde(false);
                    w.set_schmitt(true);
                    w.set_ie(true);
                    w.set_od(false);
                });
            }
            let reset = |v| pac::RESETS.reset().modify(|w| (parts.reset)(w, v));
            reset(true);
            reset(false);
            let mut released = pac::resets::regs::Peripherals(0);
            (parts.reset)(&mut released, true);
            while pac::RESETS.reset_done().read().0 & released.0 == 0 {}

            registers.set_up(tx, divider);
            queues.start(&mut registers);
            // The pin only now becomes the PIO's: `start` made it recessive.
            for pin in [rx, tx] {
                let ctrl = pac::IO_BANK0.gpio(usize::from(pin)).ctrl();
                ctrl.write(|w| w.set_funcsel(parts.function as _));
            }
            if let Ok(mut inner) = parts.shared.borrow(cs).try_borrow_mut() {
                *inner = Some(Inner { registers, queues });
            }
        });
        T::Interrupt::unpend();
        // SAFETY: enabling an interrupt can break a critical section made by
        // masking it. Nothing here makes one, and `_irq` shows that the
        // handler is ours.
        #[allow(unsafe_code)]
        unsafe {
            T::Interrupt::enable();
        }
        Ok(Self {
            parts,
            pins: [rx, tx].map(usize::from),
            _peripherals: PhantomData,
        })
    }

    /// Send a frame, and wait until another node has acknowledged it.
    ///
    /// It is repeated until then, however long that takes; also while the
    /// node is off the bus ([`BusState::Off`]). Dropping the future takes
    /// the frame back. One that is on its way at that moment still goes out.
    ///
    /// Of the waiting frames the one with the lowest identifier goes first.
    ///
    /// The only error is [`EnqueueError::ListenOnly`].
    pub async fn send(&self, frame: &Frame) -> Result<(), EnqueueError> {
        let encoded = Encoded::new(frame);
        let ticket =
            poll_fn(|cx| self.poll(|i| i.queues.poll_enqueue(&mut i.registers, &encoded, cx)))
                .await?;
        let abandon = Abandon { can: self, ticket };
        poll_fn(|cx| self.poll(|i| i.queues.poll_sent(ticket, cx))).await;
        core::mem::forget(abandon);
        Ok(())
    }

    /// Queue a frame, to be sent whenever the bus allows it.
    pub fn try_send(&self, frame: &Frame) -> Result<(), EnqueueError> {
        let encoded = Encoded::new(frame);
        self.with(|i| i.queues.enqueue(&mut i.registers, &encoded, None))
            .unwrap_or(Err(EnqueueError::Full))
            .map(|_| ())
    }

    /// The next frame received.
    pub async fn receive(&self) -> Frame {
        poll_fn(|cx| self.poll(|i| i.queues.poll_receive(cx))).await
    }

    /// The next frame received, if there is one.
    pub fn try_receive(&self) -> Option<Frame> {
        self.with(|i| i.queues.try_receive()).flatten()
    }

    /// Choose which frames to receive, from the next one on; all when every
    /// entry is `None`. Frames received already stay in the queue.
    pub fn set_filters(&self, filters: [Option<Filter>; 4]) {
        self.with(|i| i.queues.node.set_filters(filters));
    }

    /// The state of the node.
    pub fn state(&self) -> BusState {
        self.with(|i| i.queues.node.state())
            .unwrap_or(BusState::Off)
    }

    /// The transmit and the receive error counter.
    pub fn error_counters(&self) -> (u16, u16) {
        self.with(|i| i.queues.node.error_counters())
            .unwrap_or_default()
    }

    /// The counts since the start.
    pub fn counters(&self) -> Counters {
        self.with(|i| i.queues.node.counters()).unwrap_or_default()
    }

    /// The last error on the bus since the last call.
    pub fn take_last_error(&self) -> Option<BusError> {
        self.with(|i| i.queues.last_error.take()).flatten()
    }

    /// Leave the bus-off state: the node is active again when it has seen
    /// 128 times 11 recessive bits. Does nothing in another state.
    pub fn recover(&self) {
        self.with(|i| i.queues.node.recover(&mut i.registers));
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> Option<R> {
        with(self.parts.shared, f)
    }

    fn poll<R>(&self, f: impl FnOnce(&mut Inner) -> Poll<R>) -> Poll<R> {
        self.with(f).unwrap_or(Poll::Pending)
    }
}

impl Drop for Can<'_> {
    fn drop(&mut self) {
        (self.parts.disable)();
        critical_section::with(|cs| {
            // The pins first: the pull-up keeps the bus recessive.
            for pin in self.pins {
                let ctrl = pac::IO_BANK0.gpio(pin).ctrl();
                ctrl.write(|w| w.set_funcsel(Function::NULL as _));
            }
            self.parts.pio.ctrl().write(|w| w.set_sm_enable(0));
            self.parts.pio.irqs(1).inte().write(|w| w.0 = 0);
            if let Ok(mut inner) = self.parts.shared.borrow(cs).try_borrow_mut() {
                *inner = None;
            }
        });
    }
}

/// Takes a frame back when the future that waits for it is dropped.
struct Abandon<'a, 'd> {
    can: &'a Can<'d>,
    ticket: usize,
}

impl Drop for Abandon<'_, '_> {
    fn drop(&mut self) {
        self.can
            .with(|i| i.queues.abandon(&mut i.registers, self.ticket));
    }
}

/// The registers of the PIO block, and the edge latch of CAN RX. All
/// accesses are made in a critical section.
struct Registers {
    pio: pac::pio::Pio,
    rx: u8,
    /// The raw interrupt register that has the pin's edge latch, and its bit.
    latch: pac::common::Reg<pac::io::regs::Int, pac::common::RW>,
    edge: u32,
    /// A PIO cycle in system clocks, rounded up.
    cycle: u32,
}

impl Registers {
    /// Load the programs and set up the machines, which stay stopped.
    fn set_up(&mut self, tx: u8, (int, frac): (u16, u8)) {
        for (i, word) in PROGRAM.iter().enumerate() {
            self.pio.instr_mem(i).write(|w| w.set_instr_mem(*word));
        }
        for sm in [Sm::Receive, Sm::Transmit, Sm::Acknowledge] {
            let Setup {
                wrap_bottom,
                wrap_top,
                autopush,
                autopull,
                join_rx,
                join_tx,
            } = programs::setup(sm);
            let m = self.pio.sm(sm as usize);
            m.clkdiv().write(|w| {
                w.set_int(int);
                w.set_frac(frac);
            });
            m.execctrl().write(|w| {
                w.set_jmp_pin(self.rx);
                w.set_wrap_bottom(wrap_bottom);
                w.set_wrap_top(wrap_top);
            });
            m.shiftctrl().write(|w| {
                w.set_in_shiftdir(false);
                w.set_out_shiftdir(false);
                w.set_autopush(autopush.is_some());
                w.set_push_thresh(autopush.unwrap_or(0));
                w.set_autopull(autopull);
                w.set_pull_thresh(0);
                w.set_fjoin_rx(join_rx);
                w.set_fjoin_tx(join_tx);
            });
            m.pinctrl().write(|w| {
                w.set_in_base(self.rx);
                w.set_out_base(tx);
                w.set_out_count(1);
                w.set_set_base(tx);
                w.set_set_count(1);
            });
        }
        self.pio.irqs(1).inte().write(|w| w.set_sm0_rxnempty(true));
    }

    /// A load right after a store can still read the value from before it.
    fn let_stores_land() {
        cortex_m::asm::nop();
        cortex_m::asm::nop();
    }
}

impl Block for Registers {
    #[inline]
    fn received(&self) -> usize {
        usize::from(self.pio.flevel().read().rx0())
    }

    #[inline]
    fn receive(&mut self) -> u32 {
        self.pio.rxf(0).read()
    }

    #[inline]
    fn put(&mut self, sm: Sm, word: u32) {
        self.pio.txf(sm as usize).write_value(word);
    }

    #[inline]
    fn pending(&self, sm: Sm) -> usize {
        Self::let_stores_land();
        let level = self.pio.flevel().read();
        usize::from(match sm {
            Sm::Receive => level.tx0(),
            Sm::Transmit => level.tx1(),
            Sm::Acknowledge => level.tx2(),
        })
    }

    #[inline]
    fn exec(&mut self, sm: Sm, instruction: u16) {
        self.pio
            .sm(sm as usize)
            .instr()
            .write(|w| w.set_instr(instruction));
        cortex_m::asm::delay(self.cycle);
    }

    // Not inlined into a task, which can run from flash: under its own name
    // it is in RAM (`rp-pio-can.x`).
    #[inline(never)]
    fn exec_if_quiet(&mut self, sm: Sm, instruction: u16) -> bool {
        let instr = self.pio.sm(sm as usize).instr();
        if self.latch.read().0 & self.edge != 0 {
            return false;
        }
        instr.write(|w| w.set_instr(instruction));
        cortex_m::asm::delay(self.cycle);
        true
    }

    #[inline]
    fn address(&self, sm: Sm) -> u8 {
        self.pio.sm(sm as usize).addr().read().addr()
    }

    #[inline]
    fn clear(&mut self, sm: Sm) {
        // Each change of the bit empties the FIFOs.
        let shiftctrl = self.pio.sm(sm as usize).shiftctrl();
        let mut v = shiftctrl.read();
        for _ in 0..2 {
            v.set_fjoin_tx(!v.fjoin_tx());
            shiftctrl.write_value(v);
        }
        self.pio
            .ctrl()
            .modify(|w| w.set_sm_restart(1 << sm as usize));
        cortex_m::asm::delay(self.cycle);
    }

    fn enable(&mut self) {
        self.pio.ctrl().write(|w| {
            w.set_clkdiv_restart(0b111);
            w.set_sm_enable(0b111);
        });
    }

    #[inline]
    fn settle(&mut self) {
        cortex_m::asm::delay(4 * self.cycle);
    }

    #[inline]
    fn rx_is_high(&self) -> bool {
        pac::SIO.gpio_in(0).read() >> self.rx & 1 != 0
    }

    #[inline]
    fn rx_has_fallen(&self) -> bool {
        self.latch.read().0 & self.edge != 0
    }

    #[inline]
    fn take_rx_fall(&mut self) -> bool {
        let fallen = self.rx_has_fallen();
        if fallen {
            self.latch.write(|w| w.0 = self.edge);
        }
        fallen
    }
}
