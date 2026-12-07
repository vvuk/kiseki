---
# ksk-05n5
title: 'fw: the image differs between two checkout directories (symbol hashes), despite rustc-remap.sh'
status: todo
type: bug
created_at: 2026-12-07T17:58:34Z
updated_at: 2026-12-07T17:58:34Z
parent: ksk-ppoi
---

fw/rustc-remap.sh says the image and its size do not depend on the checkout path. Found by the ksk-wwyf review: the same source built in two jj workspaces gives different crate disambiguators (e.g. kiseki_fw_core CsiBZkp7YqzGg vs Csie45eDodIaH in nm), hence different function order: EBB36 CAN 1869 differing bytes at equal size; SKR text 158656 vs 158672 (16 bytes); EBB36 USB and eddy + accelerometer sizes 12 and 28 bytes apart. Likely cause: cargo derives -C metadata from the package id, which includes the path; remapping paths does not touch it.

So byte comparisons are only meaningful built in one directory, and a flash margin can move by tens of bytes with the checkout path. Either say so in the script comment and fw/README.md 'Size', or make the metadata path-independent.

Related (ksk-wwyf fix round): in the SKR image even a comment edit of fw-stm32/src/main.rs with the same line count swaps two literal-pool words (deterministic over clean builds).

Parent: the firmware build tool epic (ksk-2fxf) is completed, so this is under the first-print epic.
