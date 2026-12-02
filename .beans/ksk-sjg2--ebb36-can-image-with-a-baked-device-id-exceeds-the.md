---
# ksk-sjg2
title: EBB36 CAN image with a baked device id exceeds the 85 % flash budget by about 20 bytes
status: todo
type: bug
created_at: 2026-12-02T02:18:37Z
updated_at: 2026-12-02T02:18:37Z
parent: ksk-2fxf
---

cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool fails to link: flash size budget 104448 bytes, the image with link id= baked (the config's id, 52 bytes of constant and branch) is about 20 bytes over (104196 text + 272 data vs 104448). The image without a baked id and without the eddy probe fits (104144 + 272). Workaround: --set size-budget-pct=90. Fix: an exception row in fw/kiseki-fw-stm32/build.rs SIZE_BUDGET_EXCEPTIONS for (btt-ebb36-v1.2, no probe) or shrinking the image (see ksk-01vg for the probe image); not changed in slice 3 (firmware build.rs policy, not asked for).
