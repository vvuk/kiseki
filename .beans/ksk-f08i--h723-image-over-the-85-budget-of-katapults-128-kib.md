---
# ksk-f08i
title: H723 image over the 85 % budget of Katapult's 128 KiB window (listed exception, 92 %)
status: scrapped
type: task
priority: normal
created_at: 2026-12-06T03:08:49Z
updated_at: 2026-12-06T03:44:30Z
---

ksk-b7tb made the writable window of the Octopus H723 behind Katapult 128 KiB. The Trident main image with logging off is 118 312 bytes (90.3 % of the window), over the 85 % budget. fw/kiseki-fw-stm32/build.rs SIZE_BUDGET_EXCEPTIONS lists btt-octopus-v1.1-h723 at 92 % (PROPOSED, not a user decision). Either shrink the image to 85 % (about 7 KiB), keep the exception, or build Katapult with a larger FLASH_SIZE.

## Reasons for Scrapping
User decision 2026-12-05: budgets and the writable window are measured against the chip's actual flash after the bootloader offset; Katapult's default `FLASH_SIZE` is not modelled. The H723 window is 384 KiB, the image is about 35 % of it, and the 92 % exception was removed (85 % on every board stands).
