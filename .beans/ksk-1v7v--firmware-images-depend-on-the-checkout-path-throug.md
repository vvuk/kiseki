---
# ksk-1v7v
title: Firmware images depend on the target directory path when it is outside the checkout
status: todo
type: bug
priority: normal
created_at: 2026-12-02T00:57:54Z
updated_at: 2026-12-02T00:58:04Z
---

Building the same source with two CARGO_TARGET_DIR paths of different length (both outside the checkout) gives images that differ by 16 bytes of .rodata: the build script OUT_DIR (.../out/board.rs) appears in panic locations and debug info, and fw/rustc-remap.sh remaps only the checkout root and the cargo home. An in-tree fw/target is remapped. Not measured: whether the hash in the OUT_DIR name differs between checkouts (it differed in the two builds, so cross-checkout byte identity is doubtful). Fix idea: remap the target directory in rustc-remap.sh. Found checking ksk-r7vy.
