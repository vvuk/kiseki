---
# ksk-cavy
title: 'kiseki-flash: come-back check across a schema change reports a build-hash mismatch with equal hashes'
status: todo
type: bug
priority: low
created_at: 2026-12-07T17:49:38Z
updated_at: 2026-12-07T17:49:38Z
---

2026-12-07, Trident: flashing the toolheads with the previous deploy's kiseki-fwbuild (old schema 6d99..., new image dbdf...) wrote and read back every block, then failed: 'came back as trident-ebb36-1c5d with build hash 0xdff0651322b01d1d (schema 0xdbdf573fde176bcc), not 0xdff0651322b01d1d: the image now running is not the one this run built'. The image was right; the check compares the schema too and the message names only the build hash. Say the schema differs from this tool's (expected when flashing a newer image with an older tool) and treat a matching build hash plus the ELF's schema as success if the ELF's schema is known. Related: ksk-z5r9 (the build hash does not cover the code). Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 5).
