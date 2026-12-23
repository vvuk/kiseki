# Setup: building firmware on the host

Status: not built. The rest of Setup is built and described where it
belongs: the page in [`web/README.md`](../../web/README.md) "Setup", its
API in [`docs/config.md`](../config.md) "Editing the config over the
API" and "The schema".

The Firmware tab shows which build each device needs, offers the build
request and takes the finished images as zips, and flashes a device from
a saved image. It cannot make the image. On a host that has a toolchain
it could.

## What it adds

`setup.build.start(device)` runs `ks-fw build --config F --device D` as
a job of the daemon. The daemon does not link the builder: it starts
`ks-fw` as a child process, as it does for a flash, and keeps the log.
The page asks for the lines after the last one it has with
`setup.build.job {since}`, as it does with `setup.flash.job`. The result
is a saved image, which the existing flash then uses.

* A build takes minutes, so the 60 s limit of the other `ks-fw` calls
  does not apply to it.
* One job runs at a time, builds and flashes together. A second one is
  refused `busy`.
* A build touches no device, so `setup.build.cancel` can end it at any
  time. A flash cannot be cancelled once its tool runs: a board whose
  write stops halfway stays in its bootloader.
* A build is refused while a print runs, as a flash is: it loads the
  computer that feeds the printer (user). Proposed, for the same reason: a
  print is refused while a build runs, and cancelling the build frees the
  printer.

The page offers the build only when `setup.firmware.status` reports a
toolchain. For that `ks-fw` gains `ks-fw toolchain --json`, which answers
whether cargo, the targets of the config's chips and the firmware sources
are there. Without one the page offers what it does now: the request and
images zips, or `ks-fw build --printer URL` on a desktop.

## Fault, stop, restart

| event | behaviour |
|---|---|
| emergency stop during a build | acts as always; the build runs on, since it has nothing to do with the machine |
| daemon ends during a build | the build ends with it, and the next start reports the job as ended. The shipped systemd unit stops every process of the service, a flash included; a daemon started by hand stops the build itself, since a broken-off build does no harm |
| the build fails | the job is `failed` with the exit code and the log; nothing else changes |

## Tests

A fake `ks-fw`, as the flash tests use: a build that succeeds, one that
fails, one that is cancelled, a second job refused, no toolchain. No
hardware is involved.
