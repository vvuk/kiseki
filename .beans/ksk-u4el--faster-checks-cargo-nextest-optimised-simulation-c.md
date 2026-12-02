---
# ksk-u4el
title: 'Faster checks: cargo-nextest, optimised simulation crates in dev builds, Miri and the slowest tests only at the landing gate'
status: completed
type: task
priority: normal
created_at: 2026-12-02T06:38:54Z
updated_at: 2026-12-02T06:47:24Z
---

User request 2026-12-01 after the check block was timed (host test run 431 s of 935 s, test binaries run one after another; Miri fw-core 239 s).

- [x] cargo-nextest set up (.config/nextest.toml: test binaries in parallel, real-time tests serial, a bound on a hung test; cargo aliases)
- [x] dev-profile opt-level for the simulation-heavy host crates, measured before and after
- [x] process rule: Miri runs once, at the gate before main is advanced, not in an agent's own validation
- [x] process rule: the slowest tests run at that gate too, and in a task only when it touches their area
- [x] AGENTS.md, docs/development.md, docs/decisions.md, agent definitions

## Summary of Changes

- cargo-nextest 0.9.152 installed on the development machine (cargo install --locked); `.config/nextest.toml` with a default profile (every test except 20 slow ones), a `gate` profile (everything), a one-at-a-time group for the real-time tests and a 300 s bound on a hung test; aliases `cargo test-quick` and `cargo test-gate`.
- Dev profile: opt-level 2 for kiseki-machine, kiseki-host, kiseki-thermal, kiseki-config, kiseki-kdl, kiseki-gcode.
- Measured under load: cargo test 431 s; nextest all tests 151 s; with the profile change 67 s; quick run 36 s.
- Process rules (user decisions 2026-12-01): Miri and the slow tests only at the landing gate (slow tests also in a task touching their area). AGENTS.md, docs/development.md (two levels, slow-test table with areas, test speed), docs/decisions.md, agent definitions and their opencode copies.
- Not done: no CI exists to enforce the gate; it is a rule for whoever lands.
