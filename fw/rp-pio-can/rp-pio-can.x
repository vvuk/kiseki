/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/* Puts what the interrupt handler runs in RAM, for firmware that runs from
   flash: link it with `-Trp-pio-can.x`, before cortex-m-rt's `link.x`. An
   interrupt that waits for the flash comes too late to acknowledge a frame.

   cortex-m-rt copies what follows `.data` like `.data` itself. */
SECTIONS
{
  .rp_pio_can : ALIGN(4)
  {
    *(.text.PIO0_IRQ_1 .text.PIO1_IRQ_1);
    *(.text.*rp_pio_can* .rodata.*rp_pio_can*);
    *(.text.*memcpy* .text.*memmove* .text.*memset* .text.*memclr*);
    /* Inlined with LTO, functions without it. */
    *(.text.*critical_section* .text.*waker_registration*);
    *(.text.*WakerRegistration* .text.*aeabi_uidiv* .text.*u32_div_rem*);
    . = ALIGN(4);
  } > RAM AT>FLASH
} INSERT AFTER .data;
