---
# ksk-vcxh
title: 'USB OTG: an OUT packet held across a bus reset reaches the next session; its first packet is dropped'
status: todo
type: bug
priority: normal
created_at: 2026-12-07T06:08:49Z
updated_at: 2026-12-07T06:08:49Z
---

embassy-usb-synopsys-otg 0.3.3 (STM32H723 OTG core) keeps `out_size` (a received OUT packet not yet read) across a USB bus reset: `configure_endpoints` does not clear it and `read` reports `Disabled` before looking at it. After the re-enumeration the old session's packet is delivered as the first input of the new one (complete old frames in it would be handled as requests of the new session), and the interrupt drops the new session's first packet ("ep_out buffer overflow"; the host's first request times out once). Found while fixing ksk-1kvk; not the cause of the deafness (the link recovers after one packet).

Options: (a) ignore OUT data until the host raises DTR after a (re)configuration (the host always opens the port, which raises DTR, before it writes; the stale packet is read right after the configuration); (b) take an embassy-usb-synopsys-otg release that clears the buffer on reset (upstream main does, in `configure_endpoints`; it also aborts interrupted IN transfers there, which would make `kiseki_fw_support::otg_in_abort` and `chip::usb_bus_reset` on the H7 unnecessary). (b) needs an embassy-stm32 that depends on it.

Related: ksk-1kvk, ksk-uhx1 (the embassy upgrade, option b).
