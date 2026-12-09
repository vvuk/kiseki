---
# ksk-6xhh
title: 'Sovol Zero main board: declare the X/Y TMC5160 (bit-banged SPI PB4/PB5/PB6, CS PE0/PD4, 0.05 ohm) and the Z TMC2209 (bit-banged UART PA6, address 3, 0.150 ohm)'
status: scrapped
type: task
priority: normal
created_at: 2026-12-09T01:01:18Z
updated_at: 2026-12-09T03:46:16Z
blocked_by:
    - ksk-4oze
---

The real board file configs/boards/sovol-zero-main.board.kdl does not yet declare its stepper drivers: X and Y are soldered TMC5160s on a bit-banged SPI bus (on PB4/PB5/PB6, which pin is which to be taken from the schematic; chip selects PE0 and PD4; sense resistors 0.05 ohm), Z is a soldered TMC2209 on its own bit-banged single-wire UART on PA6 (address 3, 0.150 ohm). Declaring them needs soldered SPI drivers beside a UART driver bus in one image (ksk-4oze) and the dedicated single-wire line (ksk-on50). Then: board file nodes, a printer config with the spi-bus declaration and driver bus=, build-fw check line, hwtest bean. Not started; replaces the earlier pointer to ksk-4jik in the status docs.

## Reasons for Scrapping

Done on main by ksk-on50 before this branch landed: configs/boards/sovol-zero-main.board.kdl declares the X/Y TMC5160s on spi-bus DRV-SPI and the Z TMC2209 on its line (hwtests 339 to 341), and the firmware block builds the image with DRV-SPI. No real Sovol Zero printer config exists yet.
