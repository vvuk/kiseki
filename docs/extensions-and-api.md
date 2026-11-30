# Extensions and API layering

**DESIGN, NOT IMPLEMENTED.**

A concrete proposal for the daemon and a first API
([daemon-proposal.md](daemon-proposal.md), 2026-11-30, awaiting user
decisions) differs from this page in places; its section 11 lists them.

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
- Clean break from Moonraker; a compatibility shim is possible later.
- Front-end wire format: OPEN.
- Web and touchscreen front ends are separate programs using the front-end
  API.

## Out of core scope

File storage, job queue, print history, webcams. Possibly bundled
extensions later.
