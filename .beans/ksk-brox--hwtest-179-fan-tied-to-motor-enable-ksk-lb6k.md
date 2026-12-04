---
# ksk-brox
title: "hwtest 179: Fan tied to motor enable (ksk-lb6k)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 179 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 179" or "#179" mean this bean).

Implementation: ksk-lb6k

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Host-side rule; nothing new in the firmware. Needs a board with drivers
powered (motors may stay unplugged if the drivers tolerate it; otherwise
motors connected and free to hold), a fan or a meter on the fan output,
and a printer config with

```kdl
fan "controller" output="main:FAN2" { with-motors { off-delay 10; } }
```

- [ ] The daemon `kiseki-printer --config configs/printers/<x>.kdl` running, then `kiseki-cli enable` (the commands below are `kiseki-cli` commands or lines of `kiseki-cli console`): the
  fan output goes to 100 % within about 0.5 s of the enable (meter:
  supply voltage across the fan header; analyser: the PWM pin constant
  active).
- [ ] `disable`: the fan stays on for 10 s (+0.25 s), then stops.
- [ ] `enable`, then kill the host process (SIGKILL the daemon): the drivers release
  after the host-loss timeout (default 5 s); the fan stays on (stated
  behaviour: last duty kept). Reset the board: fan off.
- [ ] `enable`, SIGKILL the daemon and start it again within the
  host-loss timeout (set `host-loss-timeout 30` for this step): the fan is
  on from the connect (the drivers still hold), not switched off; once
  bring-up has released the drivers it runs `off-delay` more and stops.
- [ ] `enable`, `home`, a few jogs (`G1 X.. Y..` moves): the fan stays on
  throughout; `SET_FAN FAN=controller SPEED=0.5` is refused ("set by its
  `with-motors` rule").

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
