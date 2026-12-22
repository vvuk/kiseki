# 5. Flashing

This chapter explains how to write a firmware image to a board. It
describes what a flash does, how to choose the method for your board,
each method in turn, and what to do when a flash fails. Read
[Building firmware](04-building-firmware.md) first; `ks-fw flash` builds
the image as that chapter describes before it writes it.

## What a flash does

A flash resets the board, which turns its heaters off and releases its
motors.

A board's flash memory holds two programs. The *bootloader* sits at the
start and runs first after every reset. The *application*, the Kiseki
image, follows it. To *flash* a board is to replace the application. The
bootloader receives the new image from the host and writes it, and the
bootloader itself stays in place.

On STM32 boards the bootloader is *Katapult*, which you install once
([Installing Katapult](#installing-katapult)). It speaks over USB or CAN,
whichever link the board uses. The RP2040 of the BTT Eddy USB has a
bootloader in its ROM, which cannot be changed. A *debug probe* wired to
the board's debug header can write the flash without any bootloader.

One command does the whole job:

```sh
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --dry-run   # show the plan, touch nothing
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

In a checkout the command is `cargo fw flash`, with the same arguments.
`flash` takes every argument of `ks-fw build`. Without `--device` it
flashes every device of the config
([Every device in one run](#every-device-in-one-run)).

Every method goes through the same steps:

1. **Lock the device.** If `ks-printer` or another Kiseki program owns the
   board, the flash is refused. Stop that program first.
2. **Find the board** by its device id, then by its `previous-id`, or on
   the port given with `--port`.
3. **Compare the images.** The tool compares the new image's build hash
   with the one the board reports, and refuses an image made for another
   chip, link or bootloader
   ([Changing what a board runs](#changing-what-a-board-runs)).
4. **Check its state.** A board whose motors are moving is refused. A
   board with an enabled stepper driver is refused unless you give
   `--force-release`. Heaters are not checked. The firmware turns them off
   when it enters its bootloader. A debug probe instead halts the chip
   and leaves the heater outputs as they are: a heater that is on stays
   on, unregulated, while the probe writes, so turn it off first.
5. **Reset into the bootloader**, write the image and read it back. On a
   terminal each stage shows a bar on stderr, such as
   `writing   [##########..........]  52%`, then `verifying [...]`.
   Katapult and the RP2040 ROM erase while they write, so there is no
   separate erase bar. A debug probe, and copying a UF2 file, show no bar.
6. **Check the result.** The flash succeeds only when the board comes
   back under its device id and reports the build hash and the image id
   of the image just written.

Before the reset, the tool says what it is about to do and asks
`Continue? [y/N]`. `--yes` answers the question. When the tool cannot
confirm which board it is about to write, for example because the board
is already waiting in its bootloader, it asks even with `--yes`, unless
you named the target with `--port`, `--usb-path`, `--katapult-uuid`,
`--probe` or `--uf2-dir`.

## Choosing a method

`ks-fw` chooses the method from the board's bootloader and link.
`--flash-method` selects another: `katapult`, `rp2040-rom` or `probe-rs`.

| board | method | alternative |
|---|---|---|
| SKR Mini E3 V3.0 | Katapult over USB | debug probe |
| Octopus V1.1 H723 | Katapult over USB | debug probe |
| Manta M8P V2.0 | Katapult over USB | debug probe, on the SWD header J24 |
| Sovol Zero main board | Katapult over USB | none |
| EBB36 | Katapult over CAN | none |
| Sovol Zero toolhead | Katapult over CAN | none |
| Sovol SV06 ACE main board | Katapult over a UART | none |
| Eddy USB | the RP2040 ROM bootloader | copying a UF2 file |
| SKR Pico V1.0 | the RP2040 ROM bootloader | copying a UF2 file |
| Mellow Fly SHT36 V3 on USB | the RP2040 ROM bootloader | copying a UF2 file |
| Mellow Fly SHT36 V3 on CAN | none | copying a UF2 file, over USB |

A probe flash works for boards on USB. The tool cannot find a CAN or
UART board for a probe flash, so those boards have no alternative; `debug-run`
can still run an image on one through a probe ([Debug probe](#debug-probe)).
The Sovol Zero main board has a debug header, but its image lies beyond
the flash that the probe software knows for its chip, so a probe flash is
refused.

Find your case here:

* **The board already runs Kiseki.** Run `ks-fw flash` as above. The
  section for your method says what you will see.
* **The board runs other firmware**, such as the maker's or Klipper. Read
  [First flash from other firmware](#first-flash-from-other-firmware).
* **An STM32 board has no Katapult.** Install it first
  ([Installing Katapult](#installing-katapult)), or use a debug probe.
  The Sovol Zero's boards come with Katapult.
* **The printer's computer cannot build Rust.** Build on another machine
  ([Building on another machine](#building-on-another-machine)), then
  flash.

## Access to the USB devices

A flash opens the board's serial device, then the bootloader's. On most
Linux systems only root and the members of the group `dialout` may open
a serial device. Add yourself to it once, and log in again:

```sh
sudo usermod -aG dialout $USER
```

Some distributions call the group `uucp`.

The RP2040's ROM bootloader is not a serial device. It is a plain USB
device, `2e8a:0003`, which only root can reach until a udev rule allows
it. Install the rule once per computer:

```sh
sudo tee /etc/udev/rules.d/60-kiseki-rp2040.rules <<'EOF'
SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", TAG+="uaccess"
EOF
sudo udevadm control --reload-rules && sudo udevadm trigger
```

A checkout has this file as `docs/user/examples/60-kiseki-rp2040.rules`;
a release package does not ship it. The rule grants access to the user
logged in at the machine's own screen or console. A login over ssh has
no such seat. On a printer's computer that you reach by ssh, write the
rule with a group your user is in instead of the tag, for example
`dialout`:

```text
SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", GROUP="dialout"
```

ModemManager, a service on many desktop systems, opens new serial
devices to look for modems. While it does, a flash fails with timeouts or
"Device or resource busy". Wait a few seconds, or stop the service.

## Katapult over USB

Used for the SKR Mini E3, the Octopus, the Manta and the Sovol Zero main
board.

**What you need.** Katapult installed on the board, and the board on USB.
Kiseki has its own Katapult client, so Katapult's tools are not needed.

**The command.**

```sh
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

**What happens.** The tool asks the running firmware to enter Katapult,
waits for Katapult to appear on the same USB port, writes and verifies
the image, and waits for the board to come back under its device id. An
image too old to know that request gets the *1200-baud touch* instead:
the tool opens the port at 1200 baud, which such an image takes as a
request to enter Katapult.
On an STM32H723 the write pauses for up to 4 s at each 128 KiB flash
sector while Katapult erases it. That is normal.

The Sovol Zero main board's Katapult, which Sovol installs, appears on
USB as a plain serial device. The tool finds it like any other.

**A board already waiting in Katapult**, after a double press of reset
or because it has no application, is written only when you name its port:

```sh
ks-fw flash --config CONFIG --device main --port /dev/serial/by-id/usb-katapult_<...> --yes
```

**What can go wrong.**

* If a flash fails part way, the board stays in Katapult with a partial
  image. Run the same command again with `--port ... --yes`, naming the
  Katapult port that the error gives.
* `Permission denied` on the Katapult device right after the reset means
  you lack access to serial devices
  ([Access to the USB devices](#access-to-the-usb-devices)). The board
  waits in Katapult, its old image intact; fix the access and run again
  with `--port ... --yes`.
* A Katapult built for less flash than the chip has rejects a large image
  during the write. Katapult's own default for the H723 is 256 KiB, which
  leaves 128 KiB for the application. With such a Katapult, an image
  larger than 128 KiB is rejected and the board is left in Katapult with
  no runnable application. Rebuild Katapult with
  `CONFIG_FLASH_SIZE=0x80000` ([Installing Katapult](#installing-katapult))
  and flash again.

## Katapult over CAN

Used for the EBB36 and the Sovol Zero toolhead.

**What you need.** Katapult installed on the board, built for the CAN
bit rate the config gives (1 Mbit/s by default), and the host's CAN
interface up at that rate:

```sh
sudo ip link set can0 up type can bitrate 1000000
```

That line lasts until the adapter leaves USB. For a printer, let
systemd-networkd set the interface up so that it comes back by itself.
That matters most for a mainboard that is the CAN adapter, because its
interface is new after each reset; see
[Setting up the interface so that it survives a reset](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset).

**The command.**

```sh
ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool
```

**What happens.** The tool finds the board on the bus by its device id,
asks it to reset into Katapult, waits for its Katapult node to appear,
then writes and verifies the image. Katapult names each board on the bus
by a *Katapult UUID*, twelve hex digits that it derives from the chip's
unique ID; a running Kiseki image tells the tool its UUID. Other boards on
the bus are not addressed.

**A board already waiting in Katapult** is named by its UUID:
`--katapult-uuid <uuid>`.

**A board without a printer config** is flashed in board mode
([Building firmware](04-building-firmware.md)). Give its interface and
id as a config node, `--config-node 'link "can" interface="can0" id="<id>"'`.
`--can-interface IF` also names the interface; with a printer config it
must be the config's.

**What can go wrong.**

* When no new Katapult node appears, or more than one, nothing is
  written, and the error lists the nodes waiting on the interface. Run
  the flash again with `--katapult-uuid <its UUID> --yes`, taking the
  UUID from that list.
* A board whose Katapult was built with a fixed UUID, not the one
  Katapult derives from the chip, is not found after its reset. Send it
  to Katapult with `ks-device --can can0 --id <id> bootloader` and flash
  it with `--katapult-uuid`, or rebuild its Katapult without the fixed
  UUID. `ks-device --can can0 --id <id> identify` prints the UUID the
  board should have.

### A board that runs an image of another schema

The *schema* is the version of the messages between host and firmware.
A board whose image comes from other sources than the flash tool,
typically an older image, can still be flashed. The tool cannot read its
state, so it treats the state as unknown: it asks on a terminal, and
without a terminal it needs `--accept-unknown-state`. The board itself
still refuses to reset while a motor moves. With Katapult over USB and
with the RP2040 nothing more is needed.

On CAN the tool must also know which Katapult node the board will
become:

* An image recent enough to report its chip id tells the tool its
  Katapult UUID, as an image of the tool's own schema does.
* An older image does not. The tool then lists the Katapult nodes right
  before the reset, asks the board to reset, and lists them again. The
  one node that is new is the board; nodes that were waiting before are
  left alone.
  * If the board has a chip-suffixed id (next section), the new node's
    UUID must start with the suffix.
  * Otherwise nothing can prove that the new node is this board; another
    board resetting at the same moment would look the same. The tool
    shows the node's UUID and asks whether it is the board. `--yes` and
    `--accept-unknown-state` do not answer this question, so without a
    terminal the flash is refused before anything is reset. Then reset
    the board yourself with `ks-device --can can0 --id <id> bootloader`,
    find its UUID with Katapult's query, `flashtool.py -i can0 -q`, where
    it is the node that was not there before, and flash it with
    `--katapult-uuid <its UUID> --yes`.

```sh
ks-fw flash --config configs/machines/bigfoot.kdl --device tool --accept-unknown-state
```

### Identical boards with one image (toolchangers)

Several boards of one kind, such as the toolheads of a toolchanger, can
share one image. Give each link a *chip-suffixed id*:

```kdl
link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"
```

The image carries only the prefix, `trident-ebb36`, of at most 15
characters. At start each board appends `-` and the first four hex
digits of its own Katapult UUID. From the same image, a board with the
UUID `1c5d71fffcd7` answers as `trident-ebb36-1c5d`, and one with
`7572a3173ee8` as `trident-ebb36-7572`. The config names the full id.

To learn a board's suffix:

* Before the first Kiseki flash, list the boards waiting in Katapult on
  the bus with `flashtool.py -i can0 -q`. The suffix is the first four
  hex digits of the UUID.
* On a board that runs Kiseki, `ks-device --can can0 --id <id> identify`
  prints `Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`.

Build the image once and flash it to each board. A board that the config
declares is flashed as usual. One that it does not declare is flashed in
board mode, with the same link node:

```sh
# toolhead 1, declared in the config as trident-ebb36-7572
ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool

# toolhead 0, waiting in Katapult
ks-fw flash --board btt-ebb36-v1.2 \
    --config-node 'link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"' \
    --katapult-uuid 1c5d71fffcd7 --yes
```

Board mode gives the same image only when the config's device has
nothing else that shapes the image: no `neopixel`, `firmware { }` node or
probe bus, no motor left unused, and no driver module in a socket.
Compare the build hash that `ks-fw plan` shows for both. Toolheads that
share an image must use the same motors with the same modules.

The flash refuses a wrong board before writing whenever it can read the
chip's ID first. The exception is a board already waiting in Katapult
over USB, named with `--port`, which shows no chip ID. Its suffix can be
checked only when it comes back. If it was the wrong board, the run fails
with `WRONG BOARD FLASHED`: that board now runs the image, and the board
you meant was not flashed.

## Katapult over a UART

Used for the Sovol SV06 ACE main board, which is wired to the printer's
built-in computer on `/dev/ttyS1`.

**What you need.** Katapult installed on the board, and its UART rate
known. Katapult's rate is one of its build options; the image's is the
config's `link "uart" baud=` (250 000 by default). The two need not be
the same: the board file names Katapult's rate on its bootloader node
(`bootloader "katapult" offset=0x4000 baud=250000`), and without `baud=`
there Katapult is taken to run the link's rate. Nothing checks Katapult's
rate beforehand: at a wrong rate Katapult is not found after the reset
(below). The SV06 ACE main board's file names 250 000 baud, so its link
can run faster without rebuilding Katapult. The daemon must be stopped,
since it holds the port while it runs the board:

```sh
sudo systemctl stop kiseki
```

**The command.**

```sh
ks-fw flash --config configs/printers/sovol-sv06-ace.kdl --device main
```

The port is the config's `link "uart" path=`; `--port TTY` names
another.

**What happens.** The tool opens the port at Katapult's rate and first
asks whether Katapult is waiting there. If not, it reopens the port at
the link's rate, identifies the running Kiseki image, checks its state as
on USB, and asks it to enter Katapult. The port stays the same: a UART
neither disappears nor reappears like a USB device. The tool asks on the
same port, at Katapult's rate, until Katapult answers, writes and verifies
the image, and waits until the board answers on the port, at the link's
rate, with the image just written. The tool's heading and `--dry-run`
name both rates when they differ.

**A board already waiting in Katapult**, after an interrupted flash, a
double press of reset or because it has no application, is found on the
port. Its identity cannot be checked, so the tool asks on a terminal;
`--port /dev/ttyS1 --yes` answers that question.

**Changing the link's rate.** After you change `link "uart" baud=`, the
board still runs its image at the old rate, and `ks-fw flash` finds
neither Katapult nor the image. Enter Katapult at the old rate, then
flash; the new image comes back at the new rate:

```sh
ks-device --serial /dev/ttyS1 --baud 250000 bootloader
ks-fw flash --config configs/printers/sovol-sv06-ace.kdl --device main \
  --port /dev/ttyS1 --yes
```

**What can go wrong.**

* "is owned by ks-printer": the daemon still runs. Stop it, then run
  again.
* "answers neither Katapult's CONNECT, nor Kiseki's Identify, nor
  Klipper's identify": the board runs other firmware than Klipper, or
  Klipper at another rate than `--klipper-baud` (the link's rate by
  default), or its image runs at another rate than the config's link (see
  "Changing the link's rate"), or its Katapult at another rate than the
  board file says. A UART has no 1200-baud touch, so the tool cannot
  reset such a board. Enter Katapult by hand (a double press of reset or
  its button, if its Katapult was built with them) and run the command
  again, or write it with a debug probe (`debug-run --dead-board`,
  [Debug probe](#debug-probe)). A board running Klipper is described in
  [A UART board running Klipper](#a-uart-board-running-klipper).
* "a Klipper host (or another program) holds /dev/ttyS1: stop it": a
  program has the port open exclusively, as a running Klipper host does.
  Stop it; nothing was sent.
* `--elf` with an image built from another config (its config hash
  differs) is refused: the image's UART rate is part of that hash and
  cannot be read from the file, and an image at another rate would come
  back where no later flash reaches it. Build it from this config, or
  give `--force-firmware-change` if it runs at the link's rate.
* "Katapult did not answer ... within 10 s": the board did not reach
  Katapult and probably runs its old image again, or its Katapult runs at
  another rate than the tool used (the board file's `bootloader
  "katapult" baud=`, else the link's `baud=`). Nothing was written.
  Power-cycle the board (its old image starts) and check the rate its
  Katapult was built for; name it in the board file if it is not the
  link's.
* "motor ... is enabled and holding" right after the daemon crashed or was
  killed: a UART carries no sign that the host has gone, so the board
  keeps the daemon's session, motors enabled, until its host-loss timeout
  (5 s by default). Wait that long and run again. A daemon stopped
  normally releases the motors first.
* If a flash fails part way, the board stays in Katapult with a partial
  image. Run the same command again: the waiting Katapult is found
  (`--port /dev/ttyS1 --yes` answers its question). Do not power-cycle it
  first: Katapult would start the partial image, and a UART board cannot
  be reset into Katapult from there (see the partial-image paragraph in
  [Flashing from the Setup page](#flashing-from-the-setup-page)). If
  Katapult itself no longer answers, write it with a debug probe
  (`debug-run --dead-board`).

## Debug probe

A debug probe writes the flash through the chip's debug port (SWD),
without a bootloader. Flashing with a debug probe has not yet been tested
on a board.

**What you need.** A board on USB, a probe that
[`probe-rs`](https://probe.rs) supports, wired to the board's debug
header, and `probe-rs` installed. With more
than one probe attached, name one with `--probe VID:PID[:SERIAL]`.

**The command.**

```sh
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --flash-method probe-rs
```

**What happens.** Before writing, the tool reads the chip's unique ID
through the probe and compares it with the ID the board reported over
USB, so a probe wired to another board is refused. Only the application
area is written; the bootloader stays. The first Ctrl-C lets the current
write finish and stops before the reset; a second one stops at once.

To watch the firmware's log while it runs, use `debug-run` instead of
`flash`:

```sh
ks-fw debug-run --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

`debug-run` makes the same checks as a probe flash and takes the same
flags: `--probe`, `--port`, `--force-release`, `--accept-unknown-state`,
`--dead-board` and `--yes`. It writes the image, resets the board and
prints the firmware's log until you stop it with Ctrl-C; the board keeps
running the new image. A Ctrl-C during the write is held until the write
ends, and the board is then not reset. `debug-run` makes no come-back
check; `flash` does. On a board with Katapult it passes
`--no-catch-reset` to `probe-rs run`, because Katapult hands over to the
application with a second reset that a reset catch would halt at. The
first log lines, written before probe-rs finds the log buffer, may then
be missing. Boards with the SD-card loader are run without the flag.

**A board the tool cannot reach on its link.** An image built in board
mode or from a test config has no device id, so the tool cannot find the
board by itself. Name its serial device with `--port /dev/ttyACM0`, or,
for a board that does not answer, add `--dead-board`. `debug-run` does
not search a CAN or UART link, so such a board also needs `--dead-board`. With
`--dead-board` the board's state and identity are unknown, and the tool
asks on the terminal. Without a terminal, give
`--accept-unknown-state --probe VID:PID:SERIAL --yes`, after supporting
the axes.

**What can go wrong.**

* On the EBB36 and the Octopus the status LED shares a pin with the
  debug port (PA13, SWDIO), so once the firmware runs the probe cannot
  attach. Build with `firmware { status-pin "<free pin>" }`, or connect
  under reset (`probe-rs download --connect-under-reset`).
* A probe session that was killed can leave the chip halted: the LED is
  dark and the board does not appear on USB. Run
  `probe-rs write b32 0xE000EDFC 0`, or power-cycle the board.
* The Sovol SV06 ACE main board's GD32F425 is not in probe-rs's chip list:
  the tool names the 512 KiB parts to probe-rs as the STM32F407VE, which has
  the same core and flash layout (other flash sizes are refused). A probe flash of that board is refused, because
  its link is UART and `flash` has no come-back check over it;
  `debug-run --dead-board` writes and runs it through the probe.
* `debug-run` and a probe flash are refused on the Sovol Zero main board;
  see [Choosing a method](#choosing-a-method).

## RP2040 ROM bootloader

The RP2040 boards (the BTT Eddy USB, the BTT SKR Pico V1.0) are flashed
through the bootloader in the chip's ROM, which cannot be overwritten;
no Katapult is involved.

**What you need.** The udev rule for the ROM bootloader, once per
computer ([Access to the USB devices](#access-to-the-usb-devices)).

**The command.**

```sh
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy
```

**What happens.** The tool asks the firmware to reboot into the ROM
bootloader, writes and verifies the image, reboots the board and waits
for it to come back.

**A board on CAN.** An RP2040 board whose link is CAN (the Mellow Fly SHT36
V3) cannot be flashed over the bus, and `ks-fw flash --device` refuses it.
Without `--device`, `flash` skips the board, flashes the others and warns
at the end that this one was not flashed. `ks-device bootloader` is refused
too. Build its image from the printer's config and copy the file by hand:

1. Run `cargo fw build --config <printer config> --device <name>`. The
   `uf2:` line names the file.
2. Turn the printer off and disconnect the board from its power and the
   CAN cable.
3. Hold the board's BOOT button while you plug its USB port into a
   computer. A drive appears.
4. Copy the `.uf2` file to the drive. The board restarts by itself.
5. Unplug USB and connect the board again.

On the SHT36 V3 the jumpers between the chip and the CAN and RS232 ports
must be set to CAN.

**An Eddy USB flashed with an earlier Kiseki** needs this flash once:
its build hash changed when the RP2040 began to take the same build
options as the STM32 boards (the `neopixel` option). Until then the
printer refuses it at startup as "not built for this config" and names
both hashes. The flash itself is the usual one; the different config
hash is only a note.

The SKR Pico's image, from the bench config of a bare board (an example;
your printer config works the same way):

```sh
cargo fw build --config configs/machines/skr-pico-bench.kdl --device main
ks-fw flash --config configs/machines/skr-pico-bench.kdl --device main
```

**Powering the SKR Pico from USB.** The SKR Pico's RP2040 runs from USB
power only with the jumper JP3 fitted; without it the board needs the
motor supply on VIN. The stepper drivers answer only with VIN, so a
bench board on USB alone boots and flashes, but its driver setup fails.

**A blank board, or one left in its bootloader.** Hold the BOOT button
while you plug the board in. The board appears as a USB drive named
`RPI-RP2`. This state is called *BOOTSEL*.

On the SKR Pico the schematic has the jumper JP1 for this instead: with
JP1 fitted, plug the board in or press its reset button. The schematic
is all this rests on; what is fitted on the JP1 footprint has not been
checked on a board. Take JP1 off again once the drive appears: with JP1
fitted, every reset, the one after the flash included, enters the
bootloader again.

Find the board's USB port path:

```sh
dirname $(grep -l 2e8a /sys/bus/usb/devices/*/idVendor)   # the last part, such as 1-1.3
```

Then name that path:

```sh
ks-fw flash --board btt-eddy-usb --config-node 'link "usb" id="eddy"' --usb-path 1-1.3 --yes
ks-fw flash --config configs/machines/skr-pico-bench.kdl --device main --usb-path 1-1.3 --yes
```

Whatever RP2040 is on that port is erased; the tool never picks a board
in BOOTSEL by itself. After an interrupted flash the board stays in
BOOTSEL, so run the same command again.

**A mounted drive.** `--uf2-dir /media/you/RPI-RP2` copies the image's
UF2 file to the drive instead. There is no read-back; the come-back check
decides. The drive disappearing at the end is normal.

**By hand.** `ks-device --serial DEV bootloader` reboots the board into
BOOTSEL. Then copy `fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp.uf2`
to the `RPI-RP2` drive.

**What can go wrong.** `Permission denied` on the boot device means the
udev rule is missing or does not cover your login. The board waits in
BOOTSEL; fix the rule and run again with `--usb-path ... --yes`.

## Every device in one run

```sh
ks-fw flash --config ~/.config/kiseki/printer.kdl                                  # release package
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --out images     # checkout
```

Without `--device`, `flash` writes every device of the config that has
firmware; devices on a simulated board or a `sim` link are skipped. An
RP2040 board on CAN is skipped too, with a warning at the end: flash it by
hand ([RP2040 ROM bootloader](#rp2040-rom-bootloader)).
Flashing every board in one run has not yet been tested on a printer.
The run has three stages and stops at the first failure:

1. **Build every image.** Each image is saved as soon as it is built. In
   a release package it goes under `firmware-builds/` in the data
   directory, and an image saved there earlier for exactly this build is
   used without building again
   ([Saved images in a release package](#saved-images-in-a-release-package)).
   With `--out DIR` the images go in that directory instead. In a
   checkout `--out` is required, and the tool checks for it before it
   builds anything. A failed build stops the run before any board is
   looked at.
2. **Check every device** before the first is written. Each goes through
   the steps of [What a flash does](#what-a-flash-does) up to its
   question: lock, find, identify, compare, state, and the method's own
   checks, such as the chip ID through a probe or the CAN discovery.
   Nothing is asked, reset or written. A board that is missing, owned,
   moving or energised, or whose state is unknown with no terminal to ask,
   stops the run here, and no device is written.
3. **Flash each device in turn**: CAN devices first, then the other
   devices, then the board that provides the CAN interface (the device
   with a `bridge` node), each group in the config's order. CAN devices
   go first because finding one resets the node ids of every Kiseki device
   on the bus; the board providing the interface goes last because
   entering its bootloader removes the interface the CAN devices are
   reached through. Each device goes
   through the whole sequence again, its own question and refusals
   included, because a board's state can change between its check and its
   write. A failure stops the run and names the devices written and the
   ones not started.

Some flags apply to every device of the run; others name one board and
are refused without `--device`:

| flag | without `--device` |
|---|---|
| `--yes` | every checked board is reset without a question, one after another |
| `--force-release` | every board's enabled drivers are released, the toolhead's too |
| `--accept-unknown-state` | every board whose state cannot be read is flashed |
| `--can-interface` | the interface of every CAN device |
| `--elf`, `--port`, `--probe`, `--usb-path`, `--uf2-dir`, `--katapult-uuid`, `--dead-board`, `--force-firmware-change`, `--allow-link-change`, `--flash-method` | refused: each says something about one board. Give `--device NAME`. |

When a check stops the run and only a flag of the last row would answer
it, flash that device alone, with `--device NAME` and the flag.

`--dry-run` prints every device's build and flash plan in the order of
the flash; in a checkout it too needs `--out`. A config with exactly one
device to write is flashed as with `--device`, and needs no `--out` in a
checkout, unless it also has a board to flash by hand.

`--out` means two things. With one device to write, it copies the image
as `<config>-<device>.elf`. Without `--device` and with several devices,
it is where every image is saved, as `<board>-<device>-<hash>.elf` with
its `.key`, and flashed from.

What a Ctrl-C does depends on when you press it:

| Ctrl-C | what happens |
|---|---|
| while a check runs a tool, such as reading the chip ID through a probe | That check fails, and no device is written. |
| during a write | The run stops before the next device is touched. |
| while no tool runs, between two devices or at a question | The process ends at once, without the summary of written and unstarted devices. Each device written has already been reported on its own line. |

## First flash from other firmware

`ks-fw flash` reaches a board's bootloader through its running Kiseki
image. A board that still runs other firmware, such as the maker's stock
firmware or Klipper, cannot be asked that way.

For a board that runs Klipper and has Katapult installed, the tool can
do the whole move itself:
[A USB board running Klipper](#a-usb-board-running-klipper) and
[A CAN board running Klipper](#a-can-board-running-klipper) describe
how. Any other board you put into its bootloader by hand and flash
alone, naming the waiting board:

1. **Stop the other firmware's services** on the printer's computer, and
   keep them from starting again, so that nothing holds the serial ports
   or `can0`. For a Klipper installation that is usually
   `sudo systemctl disable --now klipper moonraker`;
   `systemctl list-units --type=service` shows what else runs. Stop
   Kiseki's own service too.
2. **Install Katapult** on an STM32 board that lacks it
   ([Installing Katapult](#installing-katapult)). The Sovol Zero's boards
   come with Katapult.
3. **Enter the bootloader by hand.**
   * Katapult: a double press of reset, if Katapult was built with that
     option; a button, if it has one; or whatever the old firmware
     offers. A board with no application waits in Katapult by itself.
   * RP2040: hold BOOT while you plug the board in.
4. **Flash each board alone**, in this order: a mainboard that is the CAN
   adapter first, since its Kiseki image provides `can0`; then set up the
   CAN interface
   ([A mainboard as the CAN adapter](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset));
   then the CAN boards.

   ```sh
   # USB, waiting in Katapult: its node from ls /dev/serial/by-id/ (or /dev/ttyACM0)
   ks-fw flash --device main --port /dev/serial/by-id/usb-katapult_<...> --yes
   # CAN, waiting in Katapult: its UUID from python3 flashtool.py -i can0 -q
   ks-fw flash --device toolhead --katapult-uuid <uuid> --yes
   # UART (the SV06 ACE main board on the host's /dev/ttyS1), waiting in
   # Katapult (found at its rate: the board file's bootloader baud=, else
   # the link's); the stock services hold the port: stop them
   ks-fw flash --device main --port /dev/ttyS1 --yes
   # RP2040 in BOOTSEL: its USB port path, as in the RP2040 section
   ks-fw flash --device eddy --usb-path 1-1.3 --yes
   ```

   No running image tells the tool which board this is, so it trusts the
   name you give: check it. The flash succeeds only when the board comes
   back under the config's device id.

From then on, `ks-fw flash` alone updates every board. This way has been
used on the Sovol Zero, for its main board over USB and its toolhead over
CAN, each entered by hand from the stock firmware.

### A CAN board running Klipper

A CAN board that runs Klipper and has Katapult installed can be moved to
Kiseki in one run. Name it by its Katapult UUID, and `ks-fw flash` sends
the CAN reboot request that Katapult's `flashtool.py` sends, which makes
Klipper reboot the board into Katapult. It then backs up the board's
firmware ([The backup before a flash](#the-backup-before-a-flash)) and
writes the board as one waiting in Katapult.

1. Stop the Klipper host (`sudo systemctl disable --now klipper`) and
   power-cycle the board. Making sure that no Klipper host runs for the
   board is your job: the reboot ends whatever the board is doing, turns
   its heaters off and releases its motors.
   `ks-fw` asks a board to reboot only when it answers Katapult's query,
   and it assumes that a board a Klipper host holds does not answer it.
   That assumption has not yet been tested on a board. Your answer to the
   run's question, or `--yes --accept-unknown-state` without a terminal,
   confirms that no Klipper host runs for it.
2. Find its UUID with a `ks-fw flash --device <name>` run. It fails, and
   lists every node that answers the query; the ones running Klipper are
   marked `another firmware`. The flash then waits for Katapult under
   that same UUID.
3. Flash it:

   ```sh
   ks-fw flash --device toolhead --katapult-uuid <uuid> --yes --accept-unknown-state
   ```

   The board's state is unknown, since Klipper's cannot be read, and the
   tool cannot check which board answers to that UUID. Without both flags
   it asks once on a terminal, and without a terminal the run is refused.
   Right before the reboot request the query runs again; if the board no
   longer answers, because a Klipper host has taken it meanwhile, nothing
   is sent to it.

Only the board with the UUID you give is asked; the tool never picks a
Klipper board by itself. What a board without Katapult does after the
request is not known: it may restart Klipper, or it may reboot into its
chip's ROM bootloader, as a Klipper board over USB or a UART does (see
the next section), where some boards switch on a heater. Either way the
run fails with nothing written, and the message says to switch the
board's power off now. A UUID that answers
as a node already waiting in Katapult is flashed as usual.

Every `--katapult-uuid` run gives the board the CAN node id 128, which
uses the CAN ids `0x200` and `0x201`. Traffic on those ids during the
first query, which means that another node uses them, perhaps one a
running Klipper host drives, refuses the run with nothing sent but the
query. This catches only a session that talks within that short window.

A Klipper board that is itself the USB CAN adapter, the one that
provides `can0`, cannot be moved this way: once it reboots, `can0` is
gone and the run fails, although the board waits in Katapult over USB.
It has no serial port to name either, so the next section does not
apply to it. Put it into Katapult by hand, as in step 3 above, and name
the Katapult port with `--port`.

### A USB board running Klipper

A USB board that runs Klipper, or other firmware with a USB serial port
of its own, and has Katapult installed can be moved to Kiseki in one
run. Name the board's serial port. `ks-fw flash` first asks the port
Klipper's `identify`, the one command every Klipper build has and the
only one it sends, which returns Klipper's description of its build. It
then resets the board into Katapult with the 1200-baud touch, and
flashes it as it flashes any Katapult board over USB.

1. Stop the Klipper host (`sudo systemctl disable --now klipper`). No
   other program may be using the board: the touch resets it whatever it
   is doing, so its heaters turn off and its motors are released.
2. Flash it, naming its port:

   ```sh
   ks-fw flash --device main --port /dev/serial/by-id/usb-Klipper_<...> --accept-unknown-state
   ```

   The tool cannot read the board's state, and it cannot check which
   board is on that port, so it asks you once before the touch. A board
   that answers as Klipper is named with its Klipper version and chip,
   and the question says that no Klipper host may run for it and that
   Katapult must be installed. In a script, with no terminal, add
   `--yes`; `--yes` without `--accept-unknown-state` is refused.

The tool then waits for Katapult on the same USB port, backs up the
board's firmware ([The backup before a flash](#the-backup-before-a-flash)),
writes the image and reads it back, and waits for the board to come back
under the config's device id.

What the tool refuses, and what it cannot detect:

| situation | what happens |
|---|---|
| another program has the port open exclusively or locked | Refused: `another process holds the port, nothing was sent`. |
| the board answers as Klipper, but its build is for another chip than the board file's | Refused before the touch: `reports MCU ...: another board on this port?`. Only `identify` was sent. `--check` asks `identify` too, and so does the check of every device before a run of all of them, so such a board is refused before any device is written. |
| the board answers as Klipper, but its description has no `app "Klipper"` (an older build) | Refused before the touch. Enter Katapult by hand and name it with `--port`. |
| the board does not answer as Klipper | It runs other firmware, or it is a Klipper board that missed both identify requests: the touch is sent as described above, after the same question, which also says that Katapult must be installed, since a Klipper board without it reboots into its ROM loader. |
| another program has the port open without a lock | Not detected. The board is reset under that program. |
| `ks-fw` run as root | The exclusive open of another program is not detected either. Do not run `ks-fw` under `sudo`; set up [access to the USB devices](#access-to-the-usb-devices) instead. |
| the port belongs to a USB-to-UART adapter (`ttyUSB*`: FTDI, CH340, CP210x) | Refused. Katapult cannot appear behind an adapter, and the touch might reset whatever is behind it. |
| the board runs Klipper but has no Katapult | Klipper reboots it into the chip's ROM bootloader instead (STM32: USB DFU; STM32F1 and F4: a HID or stm32duino bootloader; RP2040: USB boot). No Katapult appears, and the run fails with nothing written: at once when an STM32 DFU (`0483:df11`) or RP2040 boot (`2e8a:0003`) device appears on the board's USB port, otherwise when the wait runs out. The message (also when the wait is interrupted with Ctrl-C) says to switch the board's power off now, and names any such device that appeared on this computer's USB meanwhile. On some boards the ROM bootloader switches a heater on: **switch the board's power off at once**. After power-on it runs Klipper again. [Install Katapult](#installing-katapult) first. |
| the board's firmware does not reset on the touch | No Katapult appears within the wait. The run fails with nothing written, with the same message, since the tool cannot tell this from a board in its ROM bootloader; switch it off and on, and it runs its firmware again. |

The same touch is used for a board found by its Kiseki id whose image
no longer answers. There the tool asks on a terminal even with `--yes`,
and without a terminal it needs `--port` as well.

This has not yet been tested on a board.

### A UART board running Klipper

A board wired to the printer's computer by a UART, such as the SV06 ACE
main board on `/dev/ttyS1`, that runs Klipper and has Katapult installed
can be moved to Kiseki in one run, as over USB. A UART has no 1200-baud
touch; instead the tool sends Klipper's own bootloader request.

1. Stop the Klipper host (`sudo systemctl disable --now klipper`). While
   it runs it holds the port, and the run is refused: `a Klipper host (or
   another program) holds /dev/ttyS1: stop it`.
2. Flash it:

   ```sh
   ks-fw flash --config configs/printers/sovol-sv06-ace.kdl --device main --accept-unknown-state
   ```

The tool first looks for a waiting Katapult and a Kiseki image on the
port. When neither answers, it asks Klipper's `identify` at the link's
rate, or at `--klipper-baud BAUD` when Klipper runs at another one. To a
board running Klipper it sends only `identify`, the bootloader request
and the sync byte `0x7E`: every other Klipper command depends on how
Klipper was built, and a wrong one shuts the board down. Klipper's answer
must say `app "Klipper"`, name the board file's chip, and give the rate
in use as its UART rate; otherwise the run is refused with nothing sent
but `identify`. `--check`, and the check of every device before a run of
all of them, ask `identify` too and check the backup directory.

The question before the request names the board, the port, Klipper's
version and chip, says that the board is reset whatever it is doing, that
no Klipper host may run for it, and that Katapult must be installed with
the board file's application start and rate. Without a terminal, give
`--yes --accept-unknown-state`. The tool then sends the request, opens
the port at Katapult's rate, and asks until Katapult answers. It backs
up the board's firmware ([The backup before a flash](#the-backup-before-a-flash)),
writes the image and waits for it on the link.

Klipper's description of its build does not say whether Katapult is
installed. A Klipper board without Katapult reboots into its chip's ROM
bootloader instead, and on some boards that powers a heater. Katapult
then does not answer within 10 s, the run fails with nothing written,
and the message says to switch the board's power off now (so does the
failure when the port cannot be opened again after the request); it names an
STM32 DFU (`0483:df11`) or RP2040 boot (`2e8a:0003`) device if the
board's USB is connected to this computer and one appeared. After
power-on the board runs Klipper again.

This has not yet been tested on a board.

## Backing up a board's firmware

`ks-fw backup` reads what a board's flash holds above Katapult into a
file, for example Klipper before you move the board to Kiseki. Nothing
is written to the board, and nothing is built.

```sh
ks-fw backup --config printer.kdl --device main --out main.bin
# a board running Klipper (or other firmware) on its own USB port
ks-fw backup --config printer.kdl --device main --port /dev/serial/by-id/usb-Klipper_<...> --out main.bin --accept-unknown-state
# a CAN board running Klipper, or waiting in Katapult
ks-fw backup --config printer.kdl --device toolhead --katapult-uuid <uuid> --out toolhead.bin --accept-unknown-state
```

The board is found and put into Katapult the way `ks-fw flash` does it,
with the same refusals, locks and questions: its running Kiseki image is
asked, a USB board running other firmware gets the 1200-baud touch, a
CAN board running Klipper is asked to reboot, and a board already
waiting in Katapult is read where it waits. It is reset out of whatever
it is doing. A board running Klipper over a UART is asked to reboot as
in [A UART board running Klipper](#a-uart-board-running-klipper).

The tool reads every block from Katapult's application start to the end
of the flash that the board file states, and never past it. It then
sends Katapult's COMPLETE, which starts the board's firmware again, and
checks that the board comes back:

| the board ran | what is checked afterwards |
|---|---|
| Kiseki | It answers under the same device id with the same build hash and image id. |
| other firmware, over USB | A USB serial device that is not Katapult appears on the same USB port. |
| Klipper, over CAN | Its UUID answers Katapult's query as another firmware again. |
| nothing known: it waited in Katapult | Over USB, as other firmware. Over CAN, that its UUID answers as another firmware again (not seeing it is only a notice); over a UART, that Katapult no longer answers. |

`--out` names the raw file and must end in `.bin`; a record goes beside
it:

| file | holds |
|---|---|
| `main.bin` | The bytes from the application start, without the trailing blocks that are erased (all `0xFF`). Katapult's own `flashtool.py` can write it back as it is. |
| `main.backup.kdl` | When and from which board it was read: device, board, chip, what Katapult reported, the link, what the board ran, and the raw file's length and sha256. Over USB the link holds the board's USB port, and the USB serial numbers of its firmware's device and of its Katapult device where the system shows them. |

If either file exists, the tool asks on a terminal whether to overwrite
it. `--yes` overwrites without asking, and without a terminal and
without `--yes` the run is refused before the board is touched. The
files are written under temporary names and put in place when the read
is complete, the record first and the raw file last; a file that appears
meanwhile is not overwritten, and the data read is kept under its
temporary names, which the message gives. A complete backup removes the
`.partial` pair of an earlier run; a read that ends early leaves an
earlier complete pair as it is.

A read that ends early leaves the board's firmware as it was:

| what happens | result |
|---|---|
| Ctrl-C | The read stops between two blocks, COMPLETE is sent, and no file is written. |
| no reply from Katapult for 10 s, or the link is lost | The blocks read so far go into `main.partial.bin` and `main.partial.backup.kdl`; the record says where the read stopped and why. COMPLETE is tried, and the run fails. |
| the board file states more flash than the chip has | Katapult reads whatever address it is asked for, and an address the chip does not have hangs it. The read then gets no reply, as above. Power-cycle the board: its firmware starts again. This has not been seen on a board so far; the Sovol Zero's main board (STM32H750, its board file states 1024 KiB) is the one to watch. |

The read takes about one block per round trip: an estimated 8 to 16 s for
the 504 KiB of an SKR Mini E3 V3 over USB and about 4 s for an EBB36 over
CAN. These are estimates; it has not yet been run on a board.

### The backup before a flash

`ks-fw flash` backs up a board's firmware by itself before it first
writes Kiseki over it. When the board does not answer as Kiseki (it runs
Klipper or other firmware, or it already waits in Katapult), the tool
reads its flash as `ks-fw backup` does, in the same Katapult session,
after CONNECT and before the first block is written. A board that answers
as Kiseki is not backed up: its image can be built again.

| | |
|---|---|
| where | `--backup-dir DIR`; else, with a printer config `C`, the directory `<dir of C>/<name of C without .kdl>/backups/` (for `configs/machines/bigfoot.kdl`: `configs/machines/bigfoot/backups/`, which git ignores); else `$KISEKI_DATA/firmware-backups/` (`$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki`, when `KISEKI_DATA` is not set) |
| names | `<device>-<UTC time>.bin` and `.backup.kdl`, such as `toolhead-20261219T102231Z.bin`; the board's id when no config names a device |
| before the reset | The directory is created if missing and must take a file, and neither file of the pair may exist; otherwise the run is refused with nothing touched. `--check`, and the check of every device before a run of all of them, check this too. A notice names the file. Free space is not checked. |
| a first block that reads erased | Nothing to keep: no file, a notice, and the flash goes on. |
| the backup fails | A read that ends early, Ctrl-C, or a pair that cannot be written: COMPLETE is sent, the board's firmware starts again, and the flash is refused with nothing written (exit status 1). A read that ends early or is interrupted leaves no file, not even a partial one. When a file of the pair's name appeared during the read, it is kept as it is, and the data read stays in the temporary files the message names (`.tmp`). Run again, or flash with `--no-backup`. |
| `--no-backup` | No backup; a notice says so before the question. |
| `--dry-run` | Names the files a backup would go to. |

The backup adds the read's time to the flash, an estimated 8 to 16 s for
an SKR Mini E3 V3 over USB.

## Restoring a backup

`ks-fw restore` writes a backup back to its board through Katapult, for
example to return a board from Kiseki to the Klipper it ran. Nothing is
built, and what the board runs before the restore is not backed up.

```sh
ks-fw restore main.bin --config printer.kdl --device main
# the backup taken automatically before the first flash
ks-fw restore configs/machines/bigfoot/backups/toolhead-20261219T102231Z.backup.kdl --config configs/machines/bigfoot.kdl --device toolhead
# a board left waiting in Katapult (after a failed restore, say)
ks-fw restore main.bin --config printer.kdl --device main --port /dev/serial/by-id/usb-katapult_<...> --yes
```

The file is either half of the pair; the other must be beside it. Before
anything is touched the tool refuses:

- a missing partner, a partial backup (`.partial`, or a record that says
  where the read stopped), a record it cannot read, or a raw file whose
  length or sha256 differs from the record;
- a board of another chip family, a Katapult application start other
  than the board file's, a backup read over another kind of link, or a
  backup that does not fit the board file's flash.

The board is then found and put into Katapult as `ks-fw flash` does it,
with the same refusals, locks and questions; the question names the file
and what it holds. Where the link shows who the board is, it must be the
board the backup was read from:

| when | what must match the record |
|---|---|
| before the reset | the chip id of a board running Kiseki (when both are known, over USB or a UART); over USB, the serial number of a board that runs the same firmware as the record (the same USB vendor and product id); over CAN, the Katapult UUID the board answers under |
| after Katapult's CONNECT | its block size and application start, its USB serial number (when both are known), its CAN UUID |

A mismatch before the reset is refused with nothing touched; after
CONNECT, COMPLETE is sent and nothing is written.

A backup read from another board id or device name (a renamed device,
another board file for the same board) is written only when one of the
above (a serial number, the Katapult UUID or the chip id) matched; a
notice names both. When nothing matched it is refused. A record that
holds nothing to compare (a backup read over a UART from a board that did
not run Kiseki, or over USB where neither serial number was visible) is
refused at once with another board id or device name: restore it with the
config and `--device` of the board it was read from. With the same names
its identity is not checked, and the tool says so and asks on a
terminal; without one it needs `--yes --accept-unknown-state`.
`--dry-run` shows whether the identity will be checked.

Every block of the backup is written, a block of all `0xFF` included
(Katapult erases a page only when the block at its start arrives), then
every block is read back and compared, and the sha256 of what was read
back must be the record's before COMPLETE. Flash past the end of the
backup is left as it is: stale bytes there do not keep the restored
firmware from starting, and a later backup of the board includes them.

After COMPLETE the board must come back as what the backup holds:

| the backup holds | what is checked |
|---|---|
| Kiseki | It answers under the recorded device id with the recorded build hash and image id. |
| other firmware, over USB | A USB serial device that is not Katapult appears on the same USB port, with the recorded serial number when there is one; it is asked Klipper's `identify` (nothing else), and its app and version are printed when it answers. |
| other firmware, over CAN | Its UUID answers Katapult's query as another firmware again. |
| Klipper, over a UART | Katapult no longer answers, and the board answers Klipper's `identify` at `--klipper-baud` (default the link's `baud=`). |
| nothing known (it waited in Katapult when it was read) | As for a backup of such a board. |

A failure after the write (the board not seen to come back) exits with
status 1; the bytes on the board were read back and matched. A failure
during the write leaves the board waiting in Katapult (exit status 3), as
a flash does: restore again with `--port` or `--katapult-uuid` (with
`--device NAME FILE` after a run of every device, which the failure
names).

## Backing up and restoring every board

```sh
ks-fw backup --config printer.kdl --out backups/          # every device
ks-fw restore --config printer.kdl backups/                # every device from that directory
ks-fw restore --config printer.kdl                         # each device's newest backup taken by flash
```

Without `--device`, `backup --out DIR/` (the `/` says it is a directory,
created when missing) reads every device of the config into
`DIR/<device>.bin` and `.backup.kdl`. Every device must be flashed
through Katapult: a config with a board that is not (an RP2040 Eddy, a
board written by a debug probe) is refused before any board is touched;
back up the others one at a time with `--device`. `restore` with a
directory writes each device's `DIR/<device>.bin` pair (a device with only
one of the two files is refused, not skipped); without a file or
directory it takes each device's newest automatic backup,
`<device>-<UTC time>.bin`, from the directory `flash` writes them to
(`--backup-dir DIR` names another). Only a complete pair of a board that
ran Klipper or another firmware counts: a newer one that is damaged or
half there, holds Kiseki, or was taken of a board already waiting in
Katapult (it may hold part of an image a failed flash wrote) is passed
over, and the tool says which and why. A backup taken with another
printer config's file name gets a line saying so. A device without a
pair is skipped. Every pair is read and checked before any board is
touched.

Both run as [Every device in one run](#every-device-in-one-run) does:
every device is checked before the first one is touched, then each in
turn, CAN devices first and the board that provides their CAN interface
last, stopping at the first failure. Restoring the CAN devices first
means they come back over the interface while it still runs Kiseki; the
board providing it is returned last. The flags for one board (`--port`,
`--katapult-uuid`) need `--device`.

| | backup | restore |
|---|---|---|
| asked once | Files that exist already are named in one question on a terminal; `--yes` overwrites them; without either the run is refused. | The pairs are listed, in the order of the run, with the devices skipped, before one question; `--yes` answers it; without either the run is refused. That answer stands only for each board's plain question: an unknown state, an unchecked identity and a Klipper board's warnings are still asked for that board, after its warnings (or answered by `--yes --accept-unknown-state`). |
| boards covered | Boards running Kiseki (found from the config) and boards already waiting in Katapult. A board running Klipper is not found from the config: back it up alone with `--port` or `--katapult-uuid`, or let `flash` back it up before its first write. | Any board the config finds; usually all of them run Kiseki after the move. |

`--dry-run` prints every device's plan in the order of the run and
creates nothing.

## Changing what a board runs

When the board's running image answers on its link, the tool compares
the build hash of the new image with the one the board reports, before
anything else is sent. The first half of the build hash says what the
image is for ([Building firmware](04-building-firmware.md)):

| what differs | what happens |
|---|---|
| nothing | the flash goes ahead without comment |
| only the config hash: other options, another version of the board file, cargo features | a `note:` line, then the flash |
| the link kind: USB, CAN or UART | refused; `--allow-link-change` flashes it after a warning. The board then answers only on the new link |
| the chip, the flash size, the RP2040's flash setup, the bootloader offset or the board | refused; `--force-firmware-change` flashes it after a warning, and allows a link change too |
| the board runs an image whose hash this tool cannot read | refused, since the two cannot be compared; `--force-firmware-change` flashes it after a warning |

The messages say what each side is, for example: `the bootloader
differs: the image is for STM32G0B1 (512 KiB flash), no bootloader, USB,
board btt-skr-mini-e3-v3.0; the board runs STM32G0B1 (512 KiB flash),
bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0`. Refusing an image
built for another bootloader offset keeps you from overwriting Katapult
by mistake.

A board whose image is older than the current form of the build hash is
refused on its first flash, because the hashes cannot be compared. Check
that the image is meant for that board: the right config, device and
bootloader offset, which `--dry-run` shows on the image's `word:` line.
Then flash it once with `--force-firmware-change`. From then on the
check runs without the flag.

The comparison needs a running image that answers. A board that does
not answer, or one already waiting in its bootloader, is not compared;
[When the board cannot be compared](#when-the-board-cannot-be-compared)
says what checks the image then.

The device id is not part of the build hash. Two devices with the same
board, link and options have the same hash, so the image of one passes
this check for the other. The come-back check then fails, because the
board answers under the wrong id. Flash the right image.

`--allow-firmware-mismatch` is not a flashing flag; it belongs to
`ks-printer`.

### The come-back check

Every method ends by waiting for the board to answer under its device id
with this host's schema, the image's build hash and the image's image id,
the `image id:` line of the build. A board that comes back with another
image id runs other code than the image written:

```text
error: main came back with image id 0c11e4a2, not 5d03b7f1: it runs other firmware code than the image written
```

Run the flash again; no flag skips this check. A board that reports no
image id for an image that has one fails the same way.

A board that comes back with the image's build hash and image id, but
with another schema than the flash tool's, runs the image written. The
flash succeeds, with a notice that the tool was built from other sources
than the image, typically an older installed `ks-fw` used with a newer
checkout.

An image without an image id, linked by a plain `cargo build`, is not
checked this way, and the flash says so in a notice. Without an image id
the other-schema case above is a failure, because the tool cannot tell
the image written from other code. A prebuilt image given with `--elf`
whose image id cannot be read is refused.

### When the board cannot be compared

`--dead-board` does not skip the comparison: a board that answers is
compared, and refused, as without the flag. The comparison does not
happen when:

* you give `--dead-board` and the board does not answer on its link, or
  the tool does not look for it on its link at all: `debug-run` of a CAN
  board, or an image without a device id and no `--port`;
* the board is already waiting in its bootloader: Katapult over USB with
  `--port`, Katapult over CAN with `--katapult-uuid`, the RP2040 with
  `--usb-path` or `--uf2-dir`.

Something still checks the image in those cases. Katapult reports the
chip family and where the application starts, and the tool refuses an
image for another family or another bootloader offset before writing.
The RP2040 ROM takes only RP2040 images, which always start at the
beginning of flash. A debug probe checks only the chip. In the
`--dead-board` cases above nothing checks the bootloader offset, so an
image built for `bootloader "none"` and written by a probe to a board with
Katapult overwrites Katapult. Check the `--dry-run` output, its `word:`
line and the application start, before such a flash.

The comparison is also blind to one difference. A flash size or
bootloader offset that none of the known boards uses shares one "other"
code in the hash with every other such value. Two images that differ
only there differ only in the config hash, so the change gives a note,
not a refusal.

## Flashing a prebuilt image

A printer's computer that cannot build firmware can flash an image built
elsewhere, with `ks-fw flash --elf FILE`. It needs only the `ks-fw`
program, the `configs/` directory and the image. `scripts/deploy.sh`
copies all three ([Getting started](01-getting-started.md)). To do it by
hand:

```sh
# on the machine that builds
cargo fw build --config configs/printers/trident-manta-ebb36.kdl --device tool --out dist/
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.31 -p kiseki-fwbuild

# copy ks-fw, configs/ and dist/*.elf to the printer's computer; there:
./ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool \
    --elf dist/trident-manta-ebb36-tool.elf
```

Before anything is touched, the tool compares the image's build hash
with the one the config implies for that device, by the rules of
[Changing what a board runs](#changing-what-a-board-runs). An image built
from a different config, with other options, gets a note and is flashed;
the printer then refuses it at start until you flash the config's own
image. An image for another link kind, chip, flash size, bootloader or
board is refused unless you give the flag the table names. An image too
old to have the current build hash is refused unless you give
`--force-firmware-change`. The flash then runs as usual.

In a deploy made by `scripts/deploy.sh` you can leave `--elf` out. `flash
--device NAME` then takes the deploy's own image of that device,
`fw/<config>-<device>.elf`, where `<config>` is the printer config the
deploy was made with. It says how the image compares with your config and
asks whether to use it. `--yes` does not answer this question. Without a
terminal nothing is flashed, and the message names the file to give with
`--elf`. `--dry-run` takes the image without asking.

Without `--device`, `flash` in a deploy does this for every device: it
compares every image, lists the files and asks once whether to use them. A
device with no image, or an image that would be refused, stops the run
before anything is touched. The run goes on with stages 2 and 3 of
[Every device in one run](#every-device-in-one-run), each device's own
question included.

A deploy has no firmware source, so `build` is refused there, and so are
`--out` and `--force-rebuild`.

`--features` and the `--set` options that change the image are part of
the build hash, so give the ones the image was built with. `--elf` does
not go with `--out` or `--force-rebuild`.

## Saved images in a release package

`ks-fw` in a release package keeps every image it builds, by `build`,
`flash` or `debug-run`, in `firmware-builds/` in the
[data directory](01-getting-started.md#the-data-directory). A later
`flash` or `debug-run` of exactly the same build uses the saved image
instead of building it again. `--force-rebuild` always builds, and
replaces the saved image.

When the tool uses a saved image it says so, then flashes it as `--elf`
would, identity check included, without running cargo:

```text
using saved image firmware-builds/... (built with rustc ... on ...)
```

A checkout (`cargo fw`) saves nothing and builds every time. The rest of
this section is reference.

**Where they are.** The data directory is `~/.local/share/kiseki` unless
you moved it. The images go in `firmware-builds/<YYYYMMDD>-<release id>/`,
named `<board>-<device>-<build hash>.elf`, with a `.uf2` for an RP2040.
`YYYYMMDD` is the date the release package was built and the release id
is the `id` line of its `RELEASE` file, so the directories sort by age
and a newer release starts a new one. Cargo's own build output goes to
`fw-target/` in the same data directory, unless `CARGO_TARGET_DIR` or
cargo's `build.target-dir` names another.

**The key.** Beside each image is a `.key` file that records everything
that went into the build:

* the firmware source id, which `ks-fw source-id` prints: a hash of
  `fw/`, the crates it uses and the root `Cargo.toml`;
* the board file and the board files it is based on;
* the resolved options, the device id and any bench options included;
* the features and cargo's arguments.

The compiler and the computer that built the image are recorded too, but
not compared.

**When a saved image is used.** Only when its key is exactly this
build's, and the image is the one the key names. Otherwise the tool
builds the image, saves it over the old one and flashes it. A saved
image that does not match is named in a warning with the reason: another
device id or `--set`, an edited board file or firmware source, a damaged
file, or a key written by an older `ks-fw`. When the build succeeds but
saving fails, because the data directory is read-only, the tool warns
and flashes anyway. `--dry-run` says whether the tool would use a saved
image or build.

Editing the package's own `fw/` sources, or the crates under `crates/`,
changes the firmware source id, so the saved images no longer match and
are rebuilt. Installing another Rust version does not: an image of the
same source and options is used as it is. `--force-rebuild` builds it
with the new compiler.

**`--out`.** With one device, `--out DIR` copies the saved image there.
`build` and `flash` without `--device` save every device's image in
`--out DIR` instead of `firmware-builds/` when it is given. `flash` with
`--out` then builds every image; it does not look in `--out` for saved
ones.

**Cleaning up.** Removing a directory under `firmware-builds/`, or all
of `firmware-builds/`, is always safe: the next flash builds the image
again. Only the current release's directory is used, so the older ones,
with the lower dates, can go.

**Without Rust.** A printer whose computer has no Rust flashes saved
images only. When an image is missing, or no longer matches the config,
and there is no `cargo`, `flash` refuses before touching anything. It
names the device and why its saved image does not fit, and says how to
build the image on another machine.

## Building on another machine

A printer's computer that cannot build Rust, such as the Sovol Zero's,
gets its images from a desktop that can. The printer keeps its config,
the desktop builds, and the images come back to the printer's saved
images. There are three ways:

* **A remote builder**, the easiest. `ks-fw build --use-remote-builder`
  on the printer waits on the network, and `ks-fw remote-builder
  --printer HOST` on the desktop builds and sends the images back. The
  printer's daemon need not run.
* **Through the daemon.** With the printer's daemon running,
  `ks-fw build --printer URL` on the desktop does everything.
* **By hand**, with one zip file carried each way.

None of the three has yet been used with a real printer.

The desktop needs a `ks-fw` of the same release as the printer. Install
that release there too, answering yes to Rust:
`curl ... | KISEKI_VERSION=<tag> bash`, where `<tag>` is the `id` line of
`~/kiseki/RELEASE` on the printer. A checkout of the same commit serves
as well. The desktop may run Linux or macOS. It never sees your printer
config, only what the firmware build needs.

Every way ends in the same place. The printer checks each image it
receives, as `ks-fw import` does, and stores it among its saved images.
Then you flash at the printer as usual, with `ks-fw flash`, which says
where each image came from:
`using saved image firmware-builds/... (built with rustc ... on ..., imported <time>)`.

### By hand

```sh
# 1. on the printer: what every device's image needs, in one zip (no cargo)
ks-fw build-request --config ~/printer.kdl --out req.zip

# 2. on the desktop
ks-fw build req.zip --out images.zip

# 3. back on the printer: store the images, then flash as usual
ks-fw import images.zip
ks-fw flash --config ~/printer.kdl
```

`build-request` plans every device of the config as `build` does without
`--device`, runs no cargo, and writes the *request zip*. It holds each
device's key and the board files its build reads, including board files
of your own outside `configs/`. `--device` narrows it to one device, and
`--board-dir`, `--include-dir`, `--set` and `--features` work as for
`build`. A simulated device is skipped and listed. `--out FILE` is
required.

On the desktop, `ks-fw build` recognises a request zip by its contents,
not by its name. Before anything is built it checks that the request was
made by a `ks-fw` of the same firmware source; another release with the
same firmware sources counts as the same. A request from another one is
refused, with both source ids and release names. The desktop plans every
device again and refuses a request it would plan differently, then
builds every device. If any build fails, no images zip is written.
Settings in a cargo configuration outside the tree, such as
`~/.cargo/config.toml`, are named in a warning: cargo applies them, and
the images' keys cannot record them.

`ks-fw import` needs a release package, since a checkout keeps no saved
images. It checks every image: made from this package's firmware source,
its files exactly the ones its key names, the image carrying the build
hash its key names. It prints one line per image, `stored: <name>` or
`refused: <name>: <why>`, and exits with 1 when any was refused; the
others are stored. It does not read the config. `flash` decides whether
a stored image is the config's, and when the config has changed since
the request, it says which line differs.

Both zips are refused whole when anything in them is not what the format
allows: an unknown name, a link or directory entry, an entry beyond the
size limits, encryption, a damaged or truncated file. Nothing is written
from a refused zip.

### Over the LAN with a remote builder

```sh
# on the printer: makes the request (no cargo), then waits
ks-fw build --use-remote-builder --config ~/printer.kdl

# on a Linux or macOS machine with Rust and a ks-fw of the same release
ks-fw remote-builder --printer printer
```

On the printer, `build --use-remote-builder` makes the request as
`build-request` does, with the same flags but no `--out`. It then listens
on port 8781 of every address of the machine, or on the port given with
`--listen-port N`, and prints `Waiting for remote builder on ADDRESS:8781...`
with the command to run on the builder. The port is open only while the
command runs. The printer prints the builder's address when it fetches
the request and when it uploads, stores the images as `ks-fw import`
does, prints a `stored:` or `refused:` line for each, and exits. The exit
status is 0 when every image was stored, and 1 when any was refused, the
zip was refused whole, or the builder reported a failed build, whose
message it prints. Ctrl-C stops the wait. This needs a release package.

On the desktop, `remote-builder --printer HOST[:PORT]` (port 8781 when
left out) asks the printer for a request every 5 s, and says once that
it is waiting while nothing listens there. It builds a request exactly as
`ks-fw build req.zip` does, then uploads the images once. When anything
failed it sends the failure to the printer instead, which prints it and
exits with 1. It then waits for the next request, until you stop it with
Ctrl-C, so one builder serves any number of builds.

There is no authentication. Anyone who can reach the printer's port while
it waits can fetch the request, which holds the build inputs but not the
config, and can send images. The images are checked as `import` checks
them, and an upload flashes nothing. Use this only on a network you
trust.

The listener serves the daemon's firmware paths, so
`ks-fw build --printer http://printer:8781`, with no token, also works as
a one-shot builder for it. The protocol is described in
[`fw/README.md`](../../fw/README.md).

### Through the daemon

A daemon run from a release package serves the same two zips over its
HTTP port. A desktop can fetch the request and send the images back with
one command:

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # the password or a token, not shown
ks-fw build --printer http://printer --out images.zip
```

It fetches the request, builds it exactly as `ks-fw build req.zip` does,
and only when every device has built uploads the images zip once. It then
prints the daemon's result per image, `stored: <name>` or
`refused: <name>: <why>`, and the command to run at the printer,
`ks-fw flash`. It exits with 1 when any image was refused, and uploads
nothing when a build failed. `--out FILE` keeps a copy of the zip it
sent; without it, nothing is written on the desktop.

* `--printer` is `http://HOST[:PORT]`, with port 8780 when it is left
  out; the `http://` may be left out too. The daemon has no TLS, and
  `https://` is refused. For a daemon that listens on loopback only,
  forward the port with `ssh -L 8780:localhost:8780 printer` and give
  `--printer http://localhost:8780`.
* `--token TOKEN|PASSWORD` is the printer's password, or an API token
  made on the printer with `ks-printer token add --config CONFIG desktop`.
  Without `--token`, the variable `KISEKI_TOKEN` is used; the flag wins,
  and an empty one sends nothing. Prefer the variable: a flag is visible
  to other users of the computer in the process list. A password is
  hashed before it is sent ([Access](06-running-kiseki.md#access)). A
  port that needs no password, loopback without `--require-token`,
  takes the command without one.
* When the daemon refuses, the command says why. `401` means a missing
  or wrong password or token, and the message says how to get one.
  `503` means the daemon is shutting down.

Anyone who may use the daemon's API may store an image in
`firmware-builds/`. An upload flashes nothing, and the next `ks-fw flash`
at the printer uses an image only when its key matches the config
exactly. `flash` shows the token that uploaded it, as
`daemon token NAME from ADDRESS`, or `daemon token (password) ...`.

The Setup page's Firmware tab offers the same two zips as buttons, and
shows per device which build the config needs and whether an image for
it is saved ([Setup](07-web-interface.md#firmware)). A daemon run from a
checkout has no `ks-fw` beside it; `ks-printer serve --fw-tool
target/debug/ks-fw` names one, which makes the request but stores no
images.

The daemon serves this on two HTTP paths, which take the same password
or token as the rest of the API. They, and the answers they give, are
described in [`fw/README.md`](../../fw/README.md) for anyone who wants to
script them with `curl`.

## Flashing from the Setup page

The Setup page's Firmware tab can flash a device: the daemon runs
`ks-fw flash` for it, as a job, and the page follows it. This has not
yet been run on a real board: it has run only against a stand-in for
`ks-fw` that touches no board. Until it has, flash by hand as the rest
of this chapter describes.

The daemon drives only the methods `ks-fw` can run with no one at the
board: [Katapult over USB](#katapult-over-usb),
[Katapult over CAN](#katapult-over-can) and the
[RP2040 ROM bootloader](#rp2040-rom-bootloader), each as
the method `ks-fw` chooses for the board and link.
[Katapult over a UART](#katapult-over-a-uart) is not driven: the daemon
holds the board's port while it runs it. A debug probe needs
wiring and leaves the heater outputs as they are, copying a UF2 file
needs the board's drive mounted, and a board with no method needs a
first flash by hand. For those the row's **Flash…** button is disabled
with the reason, and **How to flash** gives the command to run at the
printer's computer. A device is also flashed by hand when the daemon has
no `ks-fw` to run, when its image cannot be built, or when no image of
its build is saved and the computer has no toolchain to build one.

A daemon run from a `scripts/deploy.sh` deploy uses the deploy's own
`ks-fw` and images. It finds a device's image by name, as
[`flash` in a deploy](#flashing-a-prebuilt-image) does, and gives it to
the tool with `--elf`. The plan names the file and says whether it is the
build your config needs, so read it before you confirm. When no file is
named for the device, the button is disabled with the reason.

**Flash…** opens a dialog that lists what the flash does for the
board's method. **Check what would be flashed** has the daemon run
`ks-fw flash --dry-run` for the device, which touches nothing, and
shows its plan. Only then, and only when the dry run succeeded and plans
one of the methods above (the one the daemon chose for the board), the
dialog asks you to type the device's name; **Flash `<device>`** is
enabled when it matches.

The daemon then refuses the flash, and nothing is touched, when:

* a print is running or paused;
* a heater has a target, reads above 50 C, or has no reading (a sensor
  fault, or none yet after the session came up), since it cannot then
  be told cool. With no printer session up there are no readings and
  this is not checked: the daemon drives no heater, Kiseki firmware
  turns its heaters off when it loses the host, and the flash touches
  only the board it resets;
* another flash job runs; one job runs at a time;
* a config write is being applied, or firmware images are being
  imported;
* the plan is not the one you were shown (the config, the image or the
  tool changed since the check), with `conflict`: check again;
* the dry run fails now, or plans another method;
* a tool the daemon could not stop still runs, or a record of an
  earlier flash names no process that can be looked for (below);
* a device does not confirm the session's end: every heater's zero duty
  sent and every motor's release answered. A device whose link has
  failed cannot confirm anything; it acts on its own, as when the host
  goes away ([heaters](../thermal.md) off at once, or within 2.25 s;
  drivers released at its host-loss timeout, which a config may set
  long or off). It lets the flash go ahead only when it is the board
  being flashed, which the flash resets, or carries no motor. A device
  whose link works but did not answer, or an unreachable device with
  motors, refuses the flash, and the message names it. The session then
  comes back.

Otherwise it ends the printer session as a reload does: every board is
halted, heaters off, motors released, and the devices are closed, so
that `ks-fw` can lock them. It runs `ks-fw flash --config <config file>
--device <name> --yes` with the daemon's search directories, in a deploy
also `--elf <image>`, and no other arguments. `--yes` is enough only when `ks-fw` can identify the
board. When it cannot, for example because the board already waits in
its bootloader, the tool's question gets no answer and it refuses: the
page shows the refusal, and the board is flashed by hand with its port
named. The page never guesses a port.

While the tool runs, the page shows the job's phase, the tool's output
as it comes (the last 2000 lines are kept), and the outcome. `ks-fw`
draws its progress bar only on a terminal, so the output is quiet while
the image is written. Every client sees the same job; closing the page
does not stop it. Until the job ends the daemon refuses with `busy` a
reload, a print, a config write, an image import, a heater or fan
output, motion and G-code.

**Cancel** is offered only before the tool starts. The decision to start
the tool is taken at one moment: a cancel or an emergency stop taken
before it ends the job **cancelled**, with nothing touched, and the
session comes back; one after it does not stop the tool, since stopping
it could leave the board half written. A cancel is then refused. An
emergency stop is taken and latches as usual, with no session for it
to act on; the job's log says that the tool runs on, and the session
comes back halted.

| phase | what runs | a cancel | an emergency stop |
|---|---|---|---|
| waiting for the daemon | nothing yet | taken: cancelled | taken: cancelled |
| checking | the dry run again, the heaters, the printer's state | taken: cancelled | taken: cancelled |
| ending the session | the session's end | taken: cancelled, the session comes back | taken: cancelled, the session comes back halted |
| flashing | `ks-fw flash` | refused | taken: the tool runs on, the session comes back halted |
| bringing up | the config applied, the devices opened | refused | taken: the session comes up halted |

A tool still running after 20 minutes is stopped: the daemon sends its
process group SIGTERM, which `ks-fw` takes between two blocks of a
Katapult transfer or two sectors of an RP2040 one, leaving the board in
its bootloader, then SIGKILL 30 s later, and 30 s after that it stops
waiting for a tool that still has not ended (a process stuck on its
device). The printer session then stays down, and no other flash
starts, until that process has ended, also across a restart of the
daemon (its record stays); if it does not end, restart the printer's
computer.

When the tool ends, the daemon applies the config on disk and brings
the session back up, which checks the build hash of every device. The
outcome follows the [exit status](#exit-status) and, where the status
does not tell, the line `ks-fw` closes a refusal with:

| outcome | from | the board | what to do |
|---|---|---|---|
| **flashed** | exit 0 | runs the new image; the row shows **matches** once the session is up | nothing |
| **refused**, nothing touched | exit 2 and `Nothing was touched.`, or the daemon refused | runs what it ran before | the log says why |
| **refused**, nothing written | exit 2 and `Nothing was written.` | old image intact; it may wait in its bootloader | power-cycle it to start the old image, or flash it by hand with its port named |
| **left in its bootloader** | exit 3 | waits in its bootloader, possibly with a partial image or none | flash it by hand with its port named |
| **failed** | exit 1, another status, or a signal | not known: treat as a partial image | as for exit 3, unless the log says nothing was written |
| **stopped at its time limit** | the limit | not known: treat as a partial image | as for exit 3 |
| **ended (outcome not known)** | the daemon stopped or restarted | not known, unless the log ends with one of the two lines above | as for exit 3 |

A Katapult board that may hold a partial image is not power-cycled to
recover it: Katapult waits by itself only when the application area is
empty, so after a partial write a power cycle may start the partial
image instead. Run the same flash by hand with `--port` (USB) or
`--katapult-uuid` (CAN), naming what the log gives; for a USB board not
waiting in Katapult, a double press of reset within half a second enters
it if Katapult was built with that option. A power cycle is the way back
only when nothing was written: Katapult then starts the old image. The
RP2040's bootloader is in ROM: hold BOOT while plugging the board in,
then flash with `--usb-path`. For each outcome the page gives these steps
for the device's method.

**Stopping the daemon interrupts a flash.** The shipped systemd unit
(`docs/user/examples/kiseki.service`) stops every process of the
service when it is stopped or restarted, and when it is restarted after
a crash; `ks-fw` is one of them. It stops between two blocks and leaves
the board in its bootloader, possibly with a partial image: recover it
as above. A daemon that is stopping starts no tool: a stop taken after
the decision and before the start ends the job **cancelled**, with
nothing touched. The daemon itself leaves a running tool alone when it
stops. Its
record of the flash (`flash/job.json` in the printer's state directory,
written before the tool starts) and the tool's output
(`flash/job.log`, written by the tool, not through the daemon) stay.
The next start reads the record:

* the tool still runs (a daemon started by hand or by another
  supervisor, which the tool survived): the daemon follows it, with its
  time limit counted from the tool's own start on the computer's uptime,
  which no change of the clock moves (a computer without a battery
  clock sets its time after boot). No session comes up and no other job
  starts until the tool ends;
* a record that names no process (the daemon stopped as it started the
  tool): the daemon looks for the tool by the job id it gives the tool's
  environment (`KISEKI_FLASH_JOB`), and follows it if it runs. If the
  running processes cannot be listed, the session stays down until you
  remove the record, once you know that no `ks-fw` runs;
* a tool the daemon could not stop: the session stays down while it
  runs;
* the tool has ended, never started, or the computer was restarted
  since: the job is shown **ended (outcome not known)** with the tool's
  log, since the exit status of a process the daemon did not start
  cannot be read;
* a record that does not read: an event says so.

A daemon run with `--sim` refuses to flash, since its `ks-fw` would
reach a real board on the same computer. `--sim-flash` lifts that for a
stand-in tool given with `--fw-tool`
([Running Kiseki](06-running-kiseki.md)): the daemon then runs only a
tool whose dry run says it touches no board, never a real `ks-fw`'s
flash.

## Installing Katapult

Kiseki does not include Katapult. Build it for your chip with these
settings and, for a CAN board, Kiseki's bit rate, 1 Mbit/s by default:

| board | application start | Katapult size |
|---|---|---|
| SKR Mini E3 V3.0, EBB36 | `0x0800_2000` | 8 KiB |
| Octopus V1.1 H723, Manta M8P V2.0 | `0x0802_0000` | 128 KiB; set `CONFIG_FLASH_SIZE=0x80000` |
| Sovol Zero main board | `0x0802_0000` | 128 KiB; installed by Sovol |

Keep the Katapult that Sovol installs on the Zero's main board. The
Kiseki image assumes that the chip has 1 MiB of flash. That Katapult is
probably built for the STM32H743, which shares the H750's silicon, so
Kiseki accepts a Katapult that reports `stm32h750`, `stm32h743` or
`stm32h753` for this board.

Write Katapult through the STM32's ROM bootloader. Hold the BOOT button,
or fit the BOOT0 jumper, while you power the board up. It then appears on
USB as `0483:df11`:

```sh
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D katapult.bin
```

This replaces whatever bootloader was on the board. It is also the way
to recover a board when nothing else works. Kiseki cannot enter the
STM32's ROM bootloader by itself; the button or jumper is the only way
in. On an EBB36 the BOOT button works only if an option bit of the chip
allows it.

To build Kiseki for a different bootloader, set it in the device node:
`bootloader "sd-card" offset=0x2000` for the maker's SD-card bootloader,
or `bootloader "none"`.

### Using Katapult's own tool

Katapult's `scripts/flashtool.py` also works, with a raw binary made as
[Where the image goes](04-building-firmware.md#where-the-image-goes)
shows:

```sh
# USB (-if01 for an image with a CAN bridge)
ks-device --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00 bootloader
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f kiseki.bin

# CAN
ks-device --can can0 --id <id> bootloader
python3 flashtool.py -i can0 -q                      # list waiting boards
python3 flashtool.py -i can0 -u <UUID> -f kiseki.bin
```

`ks-device ... bootloader` is refused while a motor is moving. It works
on an image of another schema too, with a notice naming both schema
hashes; the board's state is not read then, and the reset releases its
drivers. On CAN it prints the board's Katapult UUID
when the image reports its chip id. For an older image,
`flashtool.py -i can0 -q` lists the waiting nodes, and the board is the
one that was not there before.

Other ways into Katapult are a double press of reset, if Katapult was
built with that option and the board has a reset button, and, over USB,
the 1200-baud touch: `stty -F "$DEV" 1200`.

## What a healthy boot looks like

A board running Kiseki appears as a USB serial device with the USB id
`1209:0001`, the product name `Kiseki device` and its device id as the
serial number. Its node is
`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`, and
`ks-device devices` lists it. An image with a CAN bridge presents
`1d50:606f` instead; its node ends in `-if01`, and its CAN interface
appears too
([A mainboard as the CAN adapter](03j-can-adapter.md)).
Kiseki finds its boards by the manufacturer `Kiseki` and the serial
number, never by the USB id.

The status LED shows the board's state. A slow blink, 1 s on and 1 s
off, means normal operation; every other pattern means something is
wrong. A *flash* of the LED is 100 ms on, with 100 ms between flashes and
1 s dark after the last one.

| status LED | meaning |
|---|---|
| slow blink, 1 s on and 1 s off | a host is connected |
| two flashes | running, no host |
| one long and one short flash | a bench image, host connected |
| fast blink, 100 ms on and off | a fault is latched; clear it with `ks-device clear-fault` |
| three flashes | the overrun guard tripped (`TickOverrun`) |
| four flashes | the interrupt priorities are wrong |
| five flashes | a boot check failed: crystal, timer clock, USB supply or RAM code |
| steady on | a panic; the watchdog resets the chip about half a second later |
| frozen | a hang |
| off | rebooting into the bootloader |

Three, four and five flashes are lock-outs that last until the board is
reset. A locked-out board refuses motion, heating and configuration, but
its link still works, so `ks-device identify` shows the fault and
`bootloader` still works. If the pattern returns after a reset, the cause
is real.

## Flags

The flags of `ks-fw flash`, beside those of `ks-fw build`:

| flag | meaning |
|---|---|
| `--dry-run` | print the build and flash plans; build and touch nothing |
| `--flash-method M` | `katapult`, `rp2040-rom` or `probe-rs` |
| `--port TTY` | the board's serial device, or a Katapult already waiting there |
| `--probe VID:PID[:SN]` | the debug probe, when more than one is attached |
| `--usb-path PATH` | an RP2040 already in BOOTSEL on this USB port path, such as `1-1.3` |
| `--uf2-dir DIR` | an RP2040 boot drive that you mounted at `DIR` |
| `--katapult-uuid U` | a CAN board already waiting in Katapult, or running Klipper with no Klipper host for it; 12 hex digits |
| `--can-interface IF` | the CAN interface, for a board without a printer config |
| `--no-backup` | write a board that does not run Kiseki without first backing up its firmware ([The backup before a flash](#the-backup-before-a-flash)) |
| `--backup-dir DIR` | where that backup goes |
| `--klipper-baud BAUD` | on a UART, the rate of a board running Klipper (default: the link's `baud=`) |
| `--force-release` | reset the board although a driver is enabled |
| `--accept-unknown-state` | flash although the board's state could not be read |
| `--dead-board` | do not expect the board to answer on its link: a blank or crashed image |
| `--allow-link-change` | flash an image for another link kind |
| `--force-firmware-change` | flash an image for another chip, flash size, bootloader or board |
| `--yes` | answer the question before the reset |
| `--elf FILE` | flash this prebuilt image instead of building one |
| `--force-rebuild` | build even when a release package has a saved image of this build |
| `--out DIR` | copy the image to `DIR`; without `--device`, where every image is saved |

`debug-run` takes `--dry-run`, `--port`, `--probe`, `--force-release`,
`--accept-unknown-state`, `--dead-board`, `--allow-link-change`,
`--force-firmware-change`, `--yes`, `--elf`, `--force-rebuild` and
`--out`.

## Exit status

| status | meaning |
|---|---|
| 0 | flashed and checked |
| 1 | a build error (nothing touched), or a failure after the board was reset: before the write (nothing written, the old image intact) or after a complete write (the come-back check failed); the message says which. With a debug probe it can also follow a write that stopped part way |
| 2 | refused, nothing written. The last line before `Failed.` says how far it got: `Nothing was touched.` (nothing was sent to the board) or `Nothing was written.` (the board was asked to enter its bootloader, or its CAN node id was set: its old image is intact, and it may wait in its bootloader) |
| 3 | the board was left in its bootloader, possibly with a partial image or none; the message gives the command to run again |

In a run of every device, a refusal of a later device exits with 1, not
2, once an earlier device has been written.

Ctrl-C during a write stops it cleanly and leaves the board in its
bootloader. With a debug probe, the first Ctrl-C lets the current write
finish and stops before the reset, and a second one stops at once. A
Ctrl-C before the board is reset, such as while the chip ID is read
through a probe, stops the run with nothing touched, exit status 2,
whatever `--yes` says.

## Troubleshooting

| symptom | cause and remedy |
|---|---|
| `Permission denied` on the serial device | You are not in the `dialout` group (`uucp` on some distributions). See [Access to the USB devices](#access-to-the-usb-devices). |
| `Permission denied` on the Katapult or RP2040 device right after the reset | Missing access to the bootloader's device: the `dialout` group for Katapult, the udev rule for the RP2040 ([Access to the USB devices](#access-to-the-usb-devices)). The board waits in its bootloader; run again with `--port ... --yes` (Katapult) or `--usb-path ... --yes` (RP2040). |
| `Device or resource busy` | Another program holds the port, often ModemManager. Wait, or stop it. |
| timeouts right after plugging a board in | ModemManager is probing the port. Wait, or stop it. |
| `... is in use by another Kiseki process (pid N, ks-printer)` | The daemon owns the board. Stop it first. |
| `main was not found on its link: Katapult is reached through the running image` | The board runs other firmware, or a Kiseki image that hangs. See [First flash from other firmware](#first-flash-from-other-firmware); for a hung image, power-cycle the board. |
| `another process holds the port, nothing was sent` | Another program, such as another firmware's host or a serial terminal, has the port. Stop it and run the flash again. |
| `... differs: ... Give --allow-link-change` or `--force-firmware-change` | The board runs an image for another link kind, or for another chip, flash size, bootloader or board. Check that you are flashing the right device; see [Changing what a board runs](#changing-what-a-board-runs). |
| `... came back with image id ..., not ...` | The board runs other code than the image written. Run the flash again. |
| `WRONG BOARD FLASHED` | A board waiting in Katapult over USB was not the one you named. It now runs the image; flash the right image to it, and flash the board you meant. |
| `device ... must be reflashed: it runs firmware that was not built for this config` | Seen at bring-up: the image's build hash is not the config's, and the message says which part differs. Run the command at the end of the message. For a deliberate test, `--allow-firmware-mismatch` on `ks-printer serve`, `run` or `exec` turns the error into a warning. |
| `schema hash mismatch` or `protocol version mismatch` | The host programs and the firmware come from different sources. Build the firmware again with the `ks-fw` of the Kiseki you run, and flash it. |
| no `/dev/ttyACM*` appears | A charge-only cable, or an image built for another bootloader offset. |
| the board is dead after a debug probe session: LED dark, no USB | A killed probe session left the chip halted. Run `probe-rs write b32 0xE000EDFC 0`, or power-cycle the board. |
| an H723 board is left in Katapult after a large image | Katapult was built for less flash; see [Katapult over USB](#katapult-over-usb). |
| a CAN board is not found after its reset into Katapult | Its Katapult has a fixed UUID; see [Katapult over CAN](#katapult-over-can). |
