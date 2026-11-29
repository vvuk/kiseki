---
# ksk-tx09
title: Unbounded clock waits inside embassy init keep the link down on a chip fault
status: todo
type: bug
priority: normal
created_at: 2026-11-29T04:58:04Z
updated_at: 2026-11-29T04:58:04Z
---

embassy-stm32 0.6.0 init waits without a bound for: G0 HSIRDY (rcc/g0.rs:142), PLLRDY (g0.rs:233), HSI48RDY (rcc/hsi48.rs:52); H7 HSIRDY (rcc/h.rs:437), SWS (h.rs:448), PLLRDY on/off (h.rs:813, 949), VOS ready (h.rs:366-424), HSI48RDY. On a chip fault (oscillator, PLL or regulator never ready) the boot never reaches the link: with KISEKI_WATCHDOG=on a 500 ms reset loop, else a silent hang with the LED dark. Outputs stay safe (forced before init). Option: pre-check each through the PAC with a bounded wait and fall back (HSI without PLL, a different tick rate) or lock out; or patch/upstream bounded waits in embassy. Found in review of ksk-naox; the HSE wait is already pre-checked on both chips. Listed in fw/README.md 'Boot checks'.
