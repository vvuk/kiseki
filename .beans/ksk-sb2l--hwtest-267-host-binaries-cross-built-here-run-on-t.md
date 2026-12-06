---
# ksk-sb2l
title: 'hwtest 267: Host binaries cross-built here run on the Trident CM5 and see both boards'
status: todo
type: task
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T01:28:17Z
parent: ksk-ucrl
---

Closes: the aarch64 cross-build and deploy work on the real Trident host.
Equipment: Trident, CM5 'bigfoot' (Debian 12, glibc 2.36), Octopus H723 on USB, EBB36 on can0 (USB-CAN adapter, 1 Mbit/s).
Setup: deploy from the dev box with the deploy script.
Do: on bigfoot run kiseki-printer --version, kiseki-device devices (USB) and kiseki-device devices --can can0; run one binary through the cargo runner.
Expected: every binary starts (no glibc symbol errors); the device listing works (boards running other firmware may show as not kiseki; nothing is flashed).

Implementation: ksk-90jo
