// SPDX-License-Identifier: MIT OR Apache-2.0

//! The three PIO programs and how the state machines are set up for them.
//! The source is `can.pio`, which also explains them.

use crate::Sm;

/// PIO cycles in one bit.
pub const CYCLES_PER_BIT: u32 = 40;

/// Bits in a word that the receiver pushes. Few, because an acknowledge can
/// only be prepared when the word with the last bit before the CRC is there.
pub const WORD_BITS: u32 = 4;

/// The instruction memory, from address 0.
pub const PROGRAM: [u16; 32] = [
    // receive
    0x0044, 0xC004, 0x4041, 0xE131, 0x00C0, 0x00C0, 0xB842, 0x00C1, 0xC004, 0x4C61,
    // transmit
    0x00CC, 0xA046, 0x008A, 0xE041, 0x00D4, 0x6021, 0xBF01, 0x00CD, 0x052F, 0x20C5, 0x008E, 0x000F,
    // acknowledge
    0x20C4, 0x4001, 0x0059, 0x00B6, 0xA046, 0x6020, 0x00BE, 0xFF00, 0x6720, 0xE001,
];

/// How one state machine is set up. All of them shift left (`IN_SHIFTDIR`
/// and `OUT_SHIFTDIR` 0), have no side-set, and map IN pin 0 and the JMP pin
/// to CAN RX, OUT pin 0 and SET pin 0 to CAN TX, one pin each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    /// `EXECCTRL_WRAP_BOTTOM`.
    pub wrap_bottom: u8,
    /// `EXECCTRL_WRAP_TOP`.
    pub wrap_top: u8,
    /// Autopush with this threshold; `None` for no autopush.
    pub autopush: Option<u8>,
    /// Autopull, always at 32 bits (a register value of 0).
    pub autopull: bool,
    /// `SHIFTCTRL_FJOIN_RX`.
    pub join_rx: bool,
    /// `SHIFTCTRL_FJOIN_TX`.
    pub join_tx: bool,
}

/// The setup of a state machine.
pub const fn setup(sm: Sm) -> Setup {
    match sm {
        Sm::Receive => Setup {
            wrap_bottom: 6,
            wrap_top: 9,
            autopush: Some(WORD_BITS as u8),
            autopull: false,
            join_rx: true,
            join_tx: false,
        },
        Sm::Transmit => Setup {
            wrap_bottom: TX_PARK,
            wrap_top: TX_STOP,
            autopush: None,
            autopull: true,
            join_rx: false,
            join_tx: true,
        },
        Sm::Acknowledge => Setup {
            wrap_bottom: ACK_TOP,
            wrap_top: 31,
            autopush: None,
            autopull: true,
            join_rx: false,
            join_tx: false,
        },
    }
}

pub(crate) const RX_POLL: u8 = 4;
pub(crate) const TX_COUNT: u8 = 10;
pub(crate) const TX_BIT: u8 = 15;
pub(crate) const TX_PARK: u8 = 19;
/// Sets the pin recessive and goes on to [`TX_PARK`].
pub(crate) const TX_STOP: u8 = 31;
pub(crate) const ACK_TOP: u8 = 22;

/// Whether the transmitter waits for a free bus: at `count` or one of the
/// two instructions after it.
pub(crate) fn is_counting(pc: u8) -> bool {
    (TX_COUNT..TX_COUNT + 3).contains(&pc)
}

/// Turns of the transmitter's two-cycle count that make a bit.
pub(crate) const COUNTS_PER_BIT: u32 = CYCLES_PER_BIT / 2;
/// The count for a free bus, 11 bits after the last dominant one, less the
/// time to the start of frame's edge and from the bus to the pin.
pub(crate) const IDLE_COUNT: u32 = 11 * COUNTS_PER_BIT - 8;

/// Instructions the CPU forces.
pub(crate) mod exec {
    pub const fn jmp(to: u8) -> u16 {
        to as u16
    }
    pub const WAIT_LOW: u16 = 0x2020; // wait 0 pin 0
    /// Also ends a forced instruction that stalls (RP2040 datasheet 3.5.7).
    pub const NOP: u16 = 0xA042; // mov y, y
    pub const X_ONES: u16 = 0xA02B; // mov x, !null
    pub const Y_ONES: u16 = 0xA04B; // mov y, !null
    pub const Y_ZERO: u16 = 0xA043; // mov y, null
    pub const PIN_HIGH: u16 = 0xA00B; // mov pins, !null
    pub const PIN_OUTPUT: u16 = 0xE081; // set pindirs, 1
    pub const Y_FROM_FIFO: u16 = 0x6040; // out y, 32
    pub const ISR_FROM_FIFO: u16 = 0x60C0; // out isr, 32
    pub const Y_FROM_ISR: u16 = 0xA046; // mov y, isr
}

/// Why there is no clock divider for a bit rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DividerError {
    /// The system clock is below 40 times the bit rate, or the bit rate is 0.
    ClockTooSlow,
    /// The divider would be above 65535.
    RateTooLow,
    /// The nearest divider is more than 0.1 % off.
    Inexact,
}

/// `CLKDIV` for a bit rate: the integer part and the 256ths.
///
/// ```
/// use rp_pio_can::programs::divider;
/// assert_eq!(divider(125_000_000, 1_000_000), Ok((3, 32)));
/// assert_eq!(divider(150_000_000, 1_000_000), Ok((3, 192)));
/// ```
pub const fn divider(sys_clock_hz: u32, bit_rate: u32) -> Result<(u16, u8), DividerError> {
    let pio_hz = bit_rate as u64 * CYCLES_PER_BIT as u64;
    if pio_hz == 0 || pio_hz > sys_clock_hz as u64 {
        return Err(DividerError::ClockTooSlow);
    }
    let clock = sys_clock_hz as u64 * 256;
    let d = (clock + pio_hz / 2) / pio_hz;
    if d >> 24 != 0 {
        return Err(DividerError::RateTooLow);
    }
    if (d * pio_hz).abs_diff(clock) * 1000 > clock {
        return Err(DividerError::Inexact);
    }
    Ok(((d >> 8) as u16, d as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dividers() {
        assert_eq!(divider(200_000_000, 1_000_000), Ok((5, 0)));
        assert_eq!(divider(125_000_000, 500_000), Ok((6, 64)));
        assert_eq!(divider(125_000_000, 125_000), Ok((25, 0)));
        assert_eq!(divider(133_000_000, 1_000_000), Ok((3, 83)));
        assert_eq!(divider(40_000_000, 1_000_000), Ok((1, 0)));
        assert_eq!(
            divider(39_999_999, 1_000_000),
            Err(DividerError::ClockTooSlow)
        );
        assert_eq!(divider(125_000_000, 0), Err(DividerError::ClockTooSlow));
        assert_eq!(divider(u32::MAX, 1_000), Err(DividerError::RateTooLow));
        // 1.0011 needed, 1.0 is the nearest.
        assert_eq!(divider(40_045_000, 1_000_000), Err(DividerError::Inexact));
    }
}
