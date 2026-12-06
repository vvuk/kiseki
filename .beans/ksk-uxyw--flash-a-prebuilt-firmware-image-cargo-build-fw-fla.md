---
# ksk-uxyw
title: 'Flash a prebuilt firmware image: cargo build-fw --flash with --elf, no build'
status: todo
type: feature
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T01:28:17Z
---

The flash step today builds and flashes on the same machine. On the Trident the boards hang off the CM5, which cannot build. Add a flash-only mode to kiseki-fwbuild: same plan, refusals, identity check and come-back build-hash check, but the image is a given ELF (built here, deployed to the Pi) instead of a fresh build; it must refuse an ELF whose build identity does not match the config/device it is flashed as. Runs on aarch64 without the fw/ workspace.

- [ ] --elf FILE flash-only mode, no cargo
- [ ] build identity of the ELF checked against the config/device before anything is touched
- [ ] tests (simulated bootloaders, as the existing flash tests)
- [ ] docs/user/03-flashing.md and docs/firmware-flash-proposal.md as-built
- [x] hwtest bean for flashing from the CM5 (hwtest 268, ksk-yods)
