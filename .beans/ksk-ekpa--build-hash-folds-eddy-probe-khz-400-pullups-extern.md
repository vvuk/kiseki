---
# ksk-ekpa
title: Build hash folds eddy-probe-khz 400 / pullups external as defaults, but the RP2040 image's defaults are 100 / internal
status: completed
type: bug
priority: normal
created_at: 2026-12-02T21:50:50Z
updated_at: 2026-12-03T01:40:44Z
---

Found in the hardware session 2026-12-02 (Eddy USB, test 234). `kiseki_board::build_options::canonical_value` drops `eddy-probe-khz 400` and `eddy-probe-pullups external` as context-free defaults. They are the STM32 image's defaults; `fw/kiseki-fw-rp/build.rs` builds 100 kHz with internal pull-ups when the options are unset. So for board btt-eddy-usb with --device-id eddy:

| options | bus built | build hash |
|---|---|---|
| none | 100 kHz internal | 0xe87deff6430b32ec |
| --eddy-probe-pullups external | 100 kHz external | 0xe87deff6430b32ec |
| --eddy-probe-khz 400 --eddy-probe-pullups external | 400 kHz external | 0xe87deff6430b32ec |
| --eddy-probe-pullups internal | 100 kHz internal (same image as none) | 0xb9d9c32dd0b70f46 |

Three different images share one hash (the flash come-back check and the host's option check cannot tell them apart; only the device's own `Bus` refusal at probe configuration catches a wrong bus), and one image has two hashes (a config-derived build with `i2c-internal-pull-ups #true` refuses the equal default image).

- [x] Make the folded default depend on the chip (or fold nothing for these two options), one function for tool, host and both build scripts
- [x] Test: the four rows above give three hashes, equal images equal hashes
- [x] Docs (`docs/firmware-build-proposal.md` section 6, decisions row)

## Summary of changes
Fixed by ksk-i5di: the bus clock and pull-ups are no longer build options; every bus-setting variant gives one image and one hash (test bus_settings_give_one_image_and_one_hash).

## Summary of Changes

Eddy probe bus clock and pull-ups applied at run time from EddyProbeConfig::bus_mode (STM32, RP2040, shared task re-opens on a mode change); KISEKI_EDDY_PROBE_KHZ/PULLUPS removed from build options and hash (closes ksk-ekpa); defaults 400 kHz external on every chip; settings on `i2c-bus` (board, printer, from= override), probe names it with bus=; configs, docs, tests migrated. Reviewed, one fix round, landed 2026-12-02. EBB36 probe image 60 B over budget: ksk-k1u0.
