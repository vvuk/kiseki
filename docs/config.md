# Printer configuration and macros

**DESIGN, NOT IMPLEMENTED.** Board definition files are separate and partly
implemented: [board-definition.md](board-definition.md), `crates/bullet-board`.

## Format

- KDL, with includes and conditional sections driven by values defined in
  the config.
- Includes use the same whole-node replace / explicit remove rules as board
  files.
- One expression language for config conditions and macros: minijinja.
  PROPOSED.
- No compatibility with Klipper `printer.cfg`.

## Ownership: user files vs overlays

- The host never rewrites user config files.
- Machine-written overlay files hold calibration results, runtime changes and
  front-end changes.
- Overlays win over user files. Each overlay entry records the base value it
  was made against.
- If the user later edits that base value: warn, and the user chooses either
  to delete the overlay entry or to update its recorded base.
- Every effective value carries provenance (which file / overlay set it).

## Configuring through the API

- Fully configurable through the front-end API starting from a blank config,
  including adding and removing sections.
- Rich schemas for every section; an explicit unconfigured state.
- Named sections (several instances of one kind).
- Transactional changes (apply all or nothing).
- Each setting is either live-changeable or requires reconfigure; schemas
  say which.
- Export of the effective config.

## Macros

- Both Python macros and Klipper-style G-code macros with Jinja-type
  templates.
- No Klipper macro compatibility.
- **Incremental evaluation with live state.** A macro is not rendered to text
  once at its start. It is evaluated command by command, and each command sees
  variable and printer state as it is at that moment, including changes made by
  earlier commands in the same macro. (Klipper expands the whole template
  against a snapshot taken when the macro starts; Bullet does not.)
- **Queued versus instantaneous state** (decided 2026-11-25). Motion state
  (position, velocity, acceleration and the like) has two views:
  - *Queued* (the default): the state once everything queued before this
    command has run. For position, that is where the toolhead will be when
    this command executes.
  - *Instantaneous*: the state right now, while earlier motion may still be
    in progress. Available explicitly.

  Measured values such as temperatures and other sensor readings only have an
  instantaneous view. A macro that needs a reading taken after earlier motion
  has physically finished must wait for the queue to drain first.
  PROPOSED, not confirmed: the same split applies to any state that queued
  commands set (fan speed, heater target), not only to motion state.

## OPEN

- Exact KDL schema for printer config.
- Overlay file layout and naming.
- Expression language (minijinja PROPOSED).
