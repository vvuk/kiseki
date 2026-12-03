---
# ksk-ajdm
title: "hwtest 106: H723: chip, crystal and supply configuration (no Kiseki yet)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 106 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 106" or "#106" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the board file's UNVERIFIED crystal (12 MHz), the chip
  marking, VDD33USB (`chip/h7.rs` `after_init`), the LDO sanity check.
- **Equipment:** magnifier, multimeter.
- **Do:** read the MCU marking (must say STM32H723ZET6; anything else:
  stop, wrong variant file) and the marking on Y1 (12.000 MHz expected).
  With the board running its shipped firmware (or Katapult), measure
  against GND: the VCAP pins, and the MCU's VDD33USB pin (LQFP144; find it
  from the datasheet pinout, or on the decoupling capacitor next to it).
  Read the option bytes (STM32CubeProgrammer or `probe-rs` over SWD,
  FLASH_OPTSR_CUR): IWDG1_SW must be 1 (software watchdog: the IWDG is
  off after reset until the image starts it; tests 110 and 111 depend on
  it). The LDO choice itself is settled by the part (ST's CMSIS header has no
  SMPS bits for the H723, `docs/decisions.md`); VCAP only confirms the
  core supply regulates.
- **Expected:** STM32H723ZET6, a 12 MHz crystal, VCAP about 1.0 to 1.4 V,
  VDD33USB 3.0 to 3.6 V, IWDG1_SW = 1 (0 = hardware watchdog, always
  on: record it, the Katapult wait would be reset too). If VDD33USB is absent: the image runs
  locked out without a link (`boot check failed: USB: VDD33USB not
  present`, `BootCheck`, LED five flashes, never enumerates): record it,
  bean (the internal USB regulator from VDD50USB, PWR_CR3.USBREGEN, would
  be the change). A crystal other than 12 MHz: change `hse-hz` first (the
  image would run locked out from the HSI, test 108).
