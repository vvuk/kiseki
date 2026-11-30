/* QEMU `-M microbit` (nRF51, Cortex-M0): flash at 0, 16 KiB RAM. */
MEMORY { FLASH : ORIGIN = 0x00000000, LENGTH = 256K  RAM : ORIGIN = 0x20000000, LENGTH = 16K }
ENTRY(reset);
SECTIONS {
  .vectors ORIGIN(FLASH) : { KEEP(*(.vectors)) } > FLASH
  .text : { *(.text .text.*) } > FLASH
  .rodata : { *(.rodata .rodata.*) } > FLASH
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .data .data.* .bss .bss.*) }
}
