---
# ksk-90jo
title: 'Trident dev loop: aarch64 host cross-build, deploy to the CM5, remote cargo runner, nextest archive'
status: todo
type: feature
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T01:28:17Z
---

Development on the Trident host (Pi CM5 'bigfoot', aarch64, Debian 12, glibc 2.36, 4 GiB RAM, 16 GB eMMC): nothing is built on the Pi. Host binaries are cross-built here with cargo-zigbuild for aarch64-unknown-linux-gnu.2.36, deployed with rsync into versioned directories next to the firmware images and configs of the same tree, and run over ssh.

- [ ] cross-build of the host binaries (kiseki-printer, kiseki-cli, kiseki-device, kiseki-monitor, kiseki-fwbuild) for aarch64 glibc 2.36 via zigbuild
- [ ] deploy script: host binaries + Trident firmware images (main, tool) + configs + web assets to bigfoot:~/kiseki/<change>/, current symlink
- [ ] cargo runner for the aarch64 target: rsync the binary and run it on the Pi over ssh
- [ ] nextest archive recipe for running chosen tests on the Pi
- [ ] docs (developer and user guide) and the check in docs/development.md
- [x] hwtest bean for the first run on the CM5 (hwtest 267, ksk-sb2l)
