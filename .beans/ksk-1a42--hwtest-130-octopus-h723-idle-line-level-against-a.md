---
# ksk-1a42
title: "hwtest 130: Octopus H723: idle line level against a fitted module"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 130 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 130" or "#130" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** idle lines held high by the MCU pull-up against PDN_UART.
- **Do:** a TMC2209 module fitted in UART jumpering, idle, scope DRIVER0_CS;
  then capture the release edge at the end of a request (trigger on it).
- **Expected:** idle level a clean logic high (well above V_IH) despite the
  module's PDN_UART input circuit; no glitch or low pulse at release.
