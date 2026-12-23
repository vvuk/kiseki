# Extensions in Python

Status: not built. Built are the parts this stands on, described in
[`docs/dev/09-host.md`](../dev/09-host.md) "Sessions and extension
hosts" and [`docs/config.md`](../config.md) "Macros" and "Plugins": the
macros, the sessions, the protocol of an extension host, the process
supervision of `extension exec=`, and the Rust client `kiseki-ext`.
What plugins still lack in any language is in
[plugin-interface-proposal.md](plugin-interface-proposal.md).

A manifest may already say `extension python="module"`. It is read, and
the plugin's commands fail with "`extension python=` is not supported
yet".

## 1. What is decided

* An extension runs in a process of its own, one per plugin. It may move
  in-process later.
* The programming model is an async function with a `printer` object, not
  a generator of commands.
* The extension API is the daemon's API plus the `ext.*` methods that
  only a host may call. There is no second layer to keep in step.
* The Python `printer` object reads the same objects, under the same ids,
  as every other client.
* The daemon needs no Python when no plugin asks for it.

Proposed, for the user to decide: the package lives in this repository,
uses the standard library only, needs Python 3.11 or later, and is put on
`PYTHONPATH` by the daemon from its own copy, so its version always
matches the daemon's. The checks then need that Python and run a few
end-to-end tests with a real interpreter, because only a real one tests
the event loop and the yield rule. The alternative is a separately
published package tested against a stand-in.

## 2. The package

`kiseki_ext`, in `python/`:

| module | contents |
|---|---|
| `host` | entry point: the socket, the loop, importing the plugin's module, routing invoke and cancel |
| `loop` | the event loop (section 3) |
| `printer` | the `Printer` and `Session` objects, typed results, errors (`Refused`, `Faulted`; `Cancelled` is `asyncio.CancelledError`) |
| `wire` | the envelope, request ids, one future per id |
| `testing` | a fake daemon for a plugin's unit tests |

A command is an async function named in the manifest:

```python
from kiseki_ext import extension

ext = extension("pa_tower")

@ext.command("PA_TOWER")
async def pa_tower(p, START, END, HEIGHT):
    async with p.session() as s:
        for layer in range(HEIGHT):
            await s.set_pressure_advance(START + (END - START) * layer / HEIGHT)
            await s.gcode(...)
```

| Python | wire |
|---|---|
| `await p.gcode(...)`, `p.move(...)`, `p.set_pressure_advance(...)`, `p.idle()`, `p.home(*axes)` | `session.call` |
| `p.toolhead.position`, `p.toolhead.live_position` | `motion.position` |
| `p.objects["heaters.bed"].temp`; `p.heaters["bed"]` and `p.toolhead` for the same ids | `objects.subscribe` |
| `await p.heaters["bed"].set_target(60)` | `heater.set_target` |
| `p.log.info(...)` | `ext.log` |
| `printer.now()`, `asyncio.sleep` | daemon time (section 3) |
| `p.config`, `p.options` | the config, and the plugin's options |

Awaiting a machine call means that it was accepted into the queue, as in
a Rust extension, so a loop of moves is one continuous run.

## 3. The event loop

The loop is stock asyncio with time from the daemon. A subclass of
`asyncio.SelectorEventLoop` returns daemon time from `time()`. Where the
selector would sleep it sends `ext.yield` with the time of its next timer
and blocks on the socket. The daemon answers with messages, or with
`ext.tick` when that time has come. asyncio's timers all go through
`call_at` and `time()`, so `asyncio.sleep`, `wait_for`, `timeout`,
`gather` and `TaskGroup` work unchanged and run in virtual time in a
simulated world.

Blocking work, such as a numpy fit, goes through `await p.offload(fn,
*args)`, which runs it in a worker process of the host. In a simulated
world it runs inline, since the world waits anyway and the result is the
same. Code that blocks the loop is caught by the hang limit that every
host has. The loop logs a callback of more than 1 s with its name.

## 4. Cancel, pause, stop

| event | reaches the script as |
|---|---|
| cancel, `machine.abort` | `asyncio.CancelledError` at its current await. `finally` and `async with` run; machine calls made in them are refused, because the session is closed. |
| pause | nothing: the next machine call resolves after the resume |
| emergency stop | `CancelledError` in every task that has a session |
| an exception in a command | that command fails with the traceback in the event log; the host goes on |

A script that never awaits cannot be interrupted inside the host. It does
not hold the machine: its session takes no calls, so the motion runs out
to a planned stop, and the hang limit ends the process. Extension failure
is a failed command, never a machine fault.

## 5. Later, each on its own

* **Config conditionals.** The macros' expression language, with only
  values of the config in scope and evaluated once at load
  (`docs/config.md` "Not built").
* **Per-move hooks.** Out of scope, but not to be ruled out. A hook that
  sees or alters every move sits before the planner, in command time. It
  cannot be a round trip per move. It could be a filter on blocks of some
  hundred moves, with the pending queue deep enough that a block in
  flight never starves the window.
* **In-process Python.** Nothing depends on the process boundary but the
  socket: an interpreter in the daemon would be a thread that speaks the
  same messages over a channel in memory.
* **`{}` on console lines**, for single lines only.

## 6. Tests

The pressure-advance tower written in Python, run by a real interpreter
against the simulator in virtual time: each layer is one run, a cancel in
the middle ends in a planned stop, and the same seed gives the same log.
The rest of the package has unit tests under `python3 -m unittest`, which
joins the checks. The user guide gets a page.
