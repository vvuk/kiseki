---
# ksk-6fr5
title: "hwtest 212: BTT Eddy USB: clock exchange quality"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 212 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 212" or "#212" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] Clock exchanges for 10 min (the host's clock model as in the SKR's
  clock test): record the rate error (ppm, the 12 MHz crystal) and the
  model's stated uncertainty; expected comparable to the SKR's (the 1 µs
  tick adds at most 1 µs of quantisation). Pass: uncertainty below 100 µs
  after the model settles; record the value.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** one default `clock` run only (50 exchanges): +2.08 ppm, max residual 456 ticks (456 us). The 10 min run with the host's clock model was not done (it needs a printer config with this device, which also brings up the mainboard).
