// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-testable pieces of the Kiseki firmware.
//!
//! * [`step`] (no_std): step-pulse timing arithmetic shared by every chip
//!   family's step output: pulse widths from the driver datasheet, the
//!   per-tick step limit, burst planning.
//! * [`step_interval`] (no_std): precisely timed steps by per-motor step
//!   intervals: one entry per motor sample (first step time, interval,
//!   count) from the chord and the incremental reciprocal, per-motor
//!   queues, and the event interrupt without the hardware (pulse, DIR and
//!   spacing rules, lateness, statistics, the advertised limit).
//! * [`step_event_ring`] (no_std): precise-ring step output (G0): the
//!   interval entries of every motor merged in the motion tick into one
//!   time-ordered ring of BSRR writes (grouping, DIR as its own event,
//!   coarsening above the event budget), the compare interrupt's player
//!   against `StepIo`, the cost model and the advertised limit.
//! * [`motor_group`] (no_std): motor groups on the precise-ring output:
//!   the schedule table, `GroupMerger` beside the unchanged `Merger` (live
//!   tracks, DIR per port of a group, join and split with the track
//!   handover), the limit of every grouping.
//! * [`burst_group`] (no_std): motor groups in the burst output: the
//!   leader's count fanned out to the members at the flush, join and
//!   split, the limit of every grouping.
//! * [`step_ring`] (no_std): precise step output by DMA playback: the
//!   interval entries rendered into per-port rings of BSRR words with the
//!   slot clamps, clearing, the exact unplayed-step count at a stop, the
//!   pin decoder the tests and the simulator play, the fill cost model
//!   and the advertised limit.
//! * [`boot`] (no_std): reboot-to-bootloader rules: the 1200-baud touch
//!   detector and the Katapult request value and RAM slot.
//! * [`status_led`] (no_std): the status LED patterns.
//! * [`adc_latest`] (no_std): the thermistor ADC task's hand-over to the
//!   motion interrupt (sequence-numbered words; a failed conversion is
//!   missing, never the last value again).
//! * [`stall`] (no_std): liveness cross-checks between the motion
//!   interrupt and the supervisor task (heater safe state without the IWDG).
//! * [`can_timing`] (no_std): classic CAN bit timing for the FDCAN from the
//!   kernel clock (exact rates only), sample point and tolerance.
//! * [`gs_usb`] (no_std): the CAN bridge's gs_usb device side without
//!   the hardware: control requests, bit-timing checks, the host-frame
//!   codec (20/24 bytes by the MODE flags), echo slots (each accepted
//!   frame echoed exactly once), error frames, the overflow flag.
//! * [`adc_seq`] (no_std): one bounded ADC conversion at a time with
//!   every failure discarded (H723 ADC3: no channel shift after a timeout).
//! * [`clock`] (no_std): H723 PLL1 settings, the crystal plausibility
//!   check, ADC resolution scaling to the wire's 12 bits.
//! * [`chip`] (feature `build`): chip families (target, RAM, ports, USB
//!   peripheral, ADC channel code generation) for `build.rs`.
//! * [`sw_uart`] (no_std): software single-wire UART for a driver socket's
//!   dedicated line (masked byte timing, echo check, reply sampling).
//! * [`tick_guard`] (no_std): the motion interrupt's overrun guard (trip
//!   after consecutive over-budget ticks) and tick-cost statistics.
//! * [`irq_prio`] (no_std): the interrupt priority scheme (logical levels
//!   per context, register encoding per chip, the boot readback check).
//! * [`irq_cell`] (no_std): a value owned by one interrupt handler,
//!   installed once (the motion interrupt's `MotionCtx`); single core.
//! * [`mailbox`] (no_std): statistics from the motion interrupt to
//!   thread mode by request and acknowledgement (no lock).
//! * [`entropy`] (no_std): the mixer for the CAN twin-check nonce.
//! * [`log_ring`] (no_std): the defmt logger without the hardware:
//!   frame-atomic RTT ring writes, the busy gate, drop accounting.
//! * [`i2c`] (no_std): generic I2C bus logic: timing and timeouts, built-bus
//!   matching, bus health, bus recovery (9 clocks + STOP), register frames.
//! * [`ldc1612`] (no_std): eddy probe chip registers, STATUS decisions.
//! * [`neopixel`] (no_std): addressable LED (WS2812B/SK6812) bit timing
//!   for a timer clock, the compare-word encoder, a datasheet-window decoder.
//! * [`pio_gate`] (no_std): when that step output may run: its state
//!   machine (boot, arm, halt, forces) and the force note shared by the
//!   two cores.
//! * [`pio_line`] (no_std): a TMC2209's single-wire UART on any RP2040
//!   GPIO: the PIO program, frame words, echo check and receive buffer.
//! * [`pio_run`] (no_std): the RP2040's run-word step output: its PIO
//!   program, word format and encoder.
//! * [`polled_tx`] (no_std): sending a few bytes through a USART by
//!   polling TXE and TC from thread mode (the F103 single-wire driver
//!   bus), with the last byte's TC told from a stale one.
//! * [`driver_bus_probe`] (no_std): the F103 single-wire driver bus's
//!   bench diagnostic (feature `driver-bus-probe`): register numbers,
//!   line probe states and the last transaction's capture.
//! * [`spsc`] (no_std): single-producer single-consumer rings between
//!   execution contexts (load/store atomics only, O(1) consumer discard);
//!   one of the two `unsafe` modules (with [`irq_cell`]).
//! * `tx_room` (feature `tx-room`, no_std): waiting for a free transmit
//!   slot, ended by the host session's end (wakers, no polling).
//! * [`uart_link`] (no_std): the UART host link's USART and DMA per chip,
//!   the baud rate check, the receive ring size.
//! * [`uart_rx`] (no_std): the UART host link's receiver without the
//!   hardware: where a circular receive DMA is (NDTR and the half-ring
//!   count), the reader (no byte twice, overrun and restart), line errors
//!   counted once.
//! * [`usb_session`] (no_std): when a USB CDC-ACM link ends the host
//!   session (configuration, DTR change, suspend, failed read).
//! * [`tables`] (feature `build`, std): maps a resolved board file to the
//!   firmware's resource tables (motors, exposed output pins) and renders them
//!   as Rust source for `build.rs`.
//!
//! Tests run on the host:
//! `cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu`
//! (from `fw/`; the workspace default target is the MCU).
#![cfg_attr(not(feature = "build"), no_std)]
// `unsafe` only where allowed on the item (the SPSC ring's slots, `spsc`; the interrupt-owned cell, `irq_cell`).
#![deny(unsafe_code)]
#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

pub mod accel_chip;
// Also with `ldc1612-task` (the same dependencies): the STM32 firmware
// enables only that one, so adding the task changed no feature set and no
// image without the accelerometer (their symbol hashes, and so their
// function order, follow the crate's features).
// With `accel-loop` alone: no embassy-time (the Linux-process device).
#[cfg(any(
    feature = "accel-loop",
    feature = "accel-task",
    feature = "ldc1612-task",
    test
))]
pub mod accel_task;
pub mod adc_latest;
pub mod adc_seq;
pub mod adxl345;
#[cfg(any(feature = "accel-task", feature = "ldc1612-task", test))]
pub mod adxl345_task;
pub mod boot;
pub mod boot_check;
pub mod burst_group;
pub mod can_rx;
pub mod can_timing;
#[cfg(feature = "build")]
pub mod chip;
pub mod clock;
pub mod dma_group;
pub mod driven_uart;
pub mod driver_bus_probe;
pub mod driver_route;
pub mod dual_core;
pub mod entropy;
pub mod f4_clock;
pub mod fdcan_bridge;
pub mod gs_usb;
pub mod hx711;
pub mod i2c;
pub mod irq_cell;
pub mod irq_prio;
pub mod ldc1612;
#[cfg(any(feature = "ldc1612-task", test))]
pub mod ldc1612_task;
pub mod lis2dw12;
// The LIS2DW12 task's tests: the shared task against a register-level
// LIS2DW12 (the firmware runs `accel_task::run::<lis2dw12::Lis2dw12, ..>`).
#[cfg(test)]
mod lis2dw12_task_tests;
// Built with the firmware's existing feature set (`ldc1612-task` brings
// `embedded-hal`): a new feature in the firmware's dependency would change
// every image's symbol hashes and with them the function order.
pub mod log_ring;
pub mod mailbox;
pub mod motor_group;
pub mod neopixel;
pub mod otg_in_abort;
pub mod pio_gate;
pub mod pio_group;
pub mod pio_line;
pub mod pio_run;
pub mod polled_tx;
pub mod pwm;
pub mod rcc_reset;
pub mod sensor_dma;
#[cfg(any(feature = "ldc1612-task", test))]
pub mod soft_spi;
pub mod spsc;
pub mod stall;
pub mod status_led;
pub mod step;
pub mod step_event_ring;
pub mod step_interval;
pub mod step_ring;
pub mod sw_uart;
pub mod tick_grid;
pub mod tick_guard;
pub mod tick_stats;
#[cfg(any(feature = "tx-room", test))]
pub mod tx_room;
pub mod uart_link;
pub mod uart_rx;
pub mod usb_session;

#[cfg(feature = "build")]
pub mod tables;

/// embassy-time's mock driver is global: every host test that moves it
/// (the LDC1612 and ADXL345 task tests) holds this lock.
#[cfg(test)]
extern crate std;
#[cfg(test)]
pub(crate) static MOCK_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
