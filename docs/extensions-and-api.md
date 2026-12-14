# Extensions and API layering

**DESIGN, NOT IMPLEMENTED.**

> Extensions and macros are now designed in
> [extensions-proposal.md](extensions-proposal.md) (PROPOSED, 2026-12-03):
> Python runs in a separate extension host process, not in-process; one
> API instead of two layers; per-move hooks out of scope for now; plain
> macros are extended G-code, not Python and not templates. Its
> section 11 lists what it changes on this page; where they disagree, it
> wins.

The daemon and its first API are specified in
[daemon-proposal.md](daemon-proposal.md) (accepted 2026-11-30; slice 1
built on the simulator: `crates/kiseki-api`, `crates/kiseki-printer`). It
differs from this page in places (its section 11 lists them: a typed
state document instead of the object tree, one JSON envelope as the wire
format, a minimal file store and one job in core) and wins where they
disagree. Extensions, Python and the object model on this page are still
design only.

## Extensions

- **Python** extensions run in-process as async coroutines on one
  interpreter thread, in command time only (never in the print-time path;
  see [host-architecture.md](host-architecture.md)).
- Python per-move hooks are allowed upstream of the planner, batched.
- Built-in features use the extension API where possible; anything that
  cannot is a "core feature".
- **Native Rust** extensions are crates compiled into a custom host build.
- **WebAssembly** extensions: deferred.
- **Firmware** is extensible in Rust (mechanism not designed).
- Python is required on the host; a Python-free build exists for core
  testing.

Reason: Klipper extensions reach into internals; Kiseki extensions get a
declared API instead.

## API layers

1. **Core public API** (Python and Rust): the foundation. Every G-code
   command has a core API method; not every API method has a G-code.
2. **Front-end API**: a separately declared layer on top of the core API,
   with its own commands. Some pass straight through (e.g. e-stop).
   Extensions can declare front-end commands.

- Object state is published generically (object model), not per-feature.
  (Designed: [api-object-model-proposal.md](api-object-model-proposal.md),
  accepted 2026-12-06, not built.)
- Clean break from Moonraker; a compatibility shim is possible later
  (built since, outside the daemon: `ks-moonraker`,
  [moonraker-shim-proposal.md](moonraker-shim-proposal.md)).
- Front-end wire format: OPEN.
- Web and touchscreen front ends are separate programs using the front-end
  API.

## Out of core scope

File storage, job queue, print history, webcams. Possibly bundled
extensions later.
