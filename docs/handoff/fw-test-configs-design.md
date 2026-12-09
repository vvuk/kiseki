# Handoff: firmware test configs design (ksk-kxs9)

Proposal: `docs/fw-test-configs-proposal.md`. Bean: ksk-kxs9 (feature,
four slices as its checklist). User decisions of 2026-12-08, the six from
the brief plus clippy opt-in and the fixture-board move, are recorded in
`docs/decisions.md`, with a superseded marker on the 2026-12-01/02
"development path" sentence. Pointers were added in
`docs/firmware-build-proposal.md` (Decisions) and
`docs/board-mode-config-proposal.md` (2.6). There is one new row in the
AGENTS.md docs index.

## Decisions needed from the user (verbatim from the proposal)

1. **Clippy-only steps.** Three current steps run clippy on an option set
   without building it. Options: (a) every test config builds, so the three
   become build plus clippy; (b) a header child `build #false` for
   clippy-only files. Recommend (a): one file is one image (`--out` and the
   hash claim hold for every file), at a cost of about 1-2 minutes
   (unmeasured).
2. **Path base for `config=`.** (a) relative to the test config file, like
   `board=` (decided); (b) relative to the repository root, as the brief's
   example wrote it. Recommend (a): one path rule per file, the same as
   `include`.
3. **rust-analyzer's options.** (a) a checked-in golden options file plus a
   relative `KISEKI_BUILD_OPTIONS` resolved against `fw/`; (b) a file
   generated under `fw/target` by a command run before opening the editor;
   (c) absolute paths only, set in each user's editor settings. Recommend
   (a): it works on a fresh clone, and a test keeps it current.
4. **`--run` safety.** (a) the flash step's probe-rs pre-flight (board
   state, UID), then `probe-rs run`; (b) build then plain `probe-rs run`,
   as the old aliases did. Recommend (a): one safety implementation, and
   the bench's held-off-driver images still pass.
5. **Where a bare `cargo build` fails.** (a) the first statement of both
   `build.rs` (after the host build-dependencies compile; cold, tens of
   seconds); (b) a tiny dependency-free guard crate that both firmware
   crates depend on (fails within a second or two, even cold). Recommend
   (a): nothing new to maintain; the delay is only on a cold cache.
6. **`fw/.cargo/config.toml` leftovers.** (a) keep `[build] target`, the
   rustc wrapper and `[env] DEFMT_LOG` (images never use them as
   defaults); (b) drop `[build] target` and `[env]` too, and give
   `step-time-bench/run.sh` an explicit `--target`. Recommend (a): they
   are not hidden image defaults, and RA and the bench script use them.
7. **Fixture boards and `based-on`.** (a) fixtures are self-contained,
   enforced by a test; (b) add `configs/boards` as a second base search
   directory in `build.rs`, the tool and the config loader. Recommend (a):
   neither fixture uses a base today, and (b) can come when one needs it.
8. **Old bean commands.** (a) rewrite the 16 open beans that spell
   `KISEKI_*` commands and leave the completed ones as records; (b)
   rewrite all 40. Recommend (a): completed beans record what was run.

## Slice plan

1. Test config mode in `kiseki-fwbuild`: header, errors, the blanked
   header as one board-mode layer, `--print` `test:`/`same as:` lines,
   `--set opt-level`.
2. The 28 files, 2 refusal options fixtures and the fixture-board move;
   `check-fw.sh` rewritten; migration and hash-equality tests; run normal
   and full once each.
3. `--run`, `--options-file`, a relative `KISEKI_BUILD_OPTIONS`,
   `fw/rust-analyzer.toml` with a golden options file; check the RA OPEN
   points.
4. Remove the development path (variables refused, defaults, aliases,
   messages) and sweep the docs and open beans.

## Not done or not verified

* No code and no checks were run. This is a design-only commit.
* Whether rust-analyzer honours `cargo.*` keys from `rust-analyzer.toml`,
  and whether `--workspace --features stm32g0b1re` is accepted: both OPEN
  (section 9), to be checked in slice 3.
* Whether each board-mode file reproduces its old variable set exactly
  (for example the EXP1.4/EXP1.5 `i2c-bus` by pins, and the RP no-probe
  `remove` nodes) is unverified. The slice 2 migration check decides it.
