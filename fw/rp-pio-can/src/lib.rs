// SPDX-License-Identifier: MIT OR Apache-2.0

#![doc = include_str!("../README.md")]
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]
#![warn(missing_docs)]

mod codec;
#[cfg(feature = "rp2040")]
mod driver;
mod frame;
mod node;
pub mod programs;
#[cfg(any(feature = "rp2040", test))]
mod queues;

pub use codec::Encoded;
#[cfg(feature = "rp2040")]
pub use driver::{Can, Instance, InterruptHandler, NewError, RX_QUEUE, TX_QUEUE};
pub use embedded_can::{ExtendedId, Id, StandardId};
pub use frame::Frame;
pub use node::{
    Block, BusError, BusState, Config, Counters, EnqueueError, Filter, Node, Outcome, RING, Report,
    Sm, TxToken,
};

// The test bench of `tests/common`, for the tests that need private parts.
#[cfg(test)]
extern crate self as rp_pio_can;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
