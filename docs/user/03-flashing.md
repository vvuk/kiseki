# 3. Flashing

> **Hardware status:** flashing touches hardware, so **no command on this
> page was run while writing it**; their form comes from `fw/README.md` and
> the code. What the project has recorded as done on a real board: an SKR
> Mini E3 V3.0 was flashed through Katapult with its flashtool, a debug
> probe was attached to read its log, and the image booted, enumerated on
> USB and answered `identify`. Everything about the EBB36 and the Octopus H723, Katapult over
> CAN (by hand and through `cargo build-fw --flash`), and the reboot-into-Katapult request is **untested on hardware**.

There are two ways to put Kiseki on a board: a debug probe, or the Katapult
bootloader. Every board file assumes Katapult is installed, so every default
image is linked to start after it.

References: [`fw/README.md`](../../fw/README.md) (flashing sections per
board), [`docs/katapult-interface.md`](../katapult-interface.md) (the
Katapult facts Kiseki relies on, with their sources).

## Where the application lives

| board | flash start of the application | Katapult's size |
|---|---|---|
| SKR Mini E3 V3.0, EBB36 (STM32G0B1) | `0x0800_2000` | 8 KiB |
| Octopus V1.1 H723 | `0x0802_0000` | 128 KiB |

Build Katapult with the same application offset. If your bootloader differs,
build Kiseki with `--config-node 'bootloader "<kind>" offset=<offset>'` (the `bootloader` child of the device in a printer config), or `bootloader "none"` for an image
at `0x0800_0000`.

A Katapult build of Kiseki reserves the last 8 bytes of RAM. To enter the
bootloader on request, the firmware writes Katapult's request word there and
resets; Katapult finds it and stays in the bootloader.

## With the build tool: `cargo build-fw --flash` (Katapult over USB)

> **Hardware status:** built and tested on the simulator and over ptys
> only; the first real Katapult flash is hardware test 231.

A board whose board file says Katapult on a USB link (the SKR Mini E3
V3.0) flashes through Katapult by default, with Kiseki's own client (no
Python, no flashtool):

```sh
cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --print   # the plan only
cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash
```

What it does: the same finding, locks, state check and refusals as the
probe method below (moving: never; a driver enabled or a heater on:
refused unless `--force-release`, with the Z warning; state unknown: a
terminal question or `--accept-unknown-state`), then asks the running
image to enter Katapult (an image on another schema gets the 1200-baud
touch), waits up to 10 s for exactly one Katapult device (USB id
`1d50:6177`) on the **same USB port** the board was on (Katapults on other
ports are never used; a board whose USB port cannot be read is refused
before the reset), checks what Katapult reports (application start, MCU,
block size; a mismatch writes nothing and restarts the old image), reads
the first and the last block the image will occupy back to check that
Katapult answers as expected (if not: nothing is written, the old image is
restarted, and the message names what did not match), writes every block
(Katapult erases each page just before writing it), reads every block back
and compares, sends COMPLETE, and succeeds only when the board answers
under its id with the build hash just built. That last check is what
proves the write; the read-back is an early warning.

Not yet confirmed (no real Katapult has been flashed by this tool; open
questions in [katapult-interface](../katapult-interface.md) "Assumptions
not yet confirmed"): the exact layout of Katapult's replies. Every layout
but one is checked before anything is written. The exception is
SEND_BLOCK's reply, which only the first block shows: if that is not as
assumed, the first page is already erased, the board waits in Katapult
with no runnable application, and running the flash again fails the same
way. The bootloader is intact; flash with the debug probe then
(`--flash-method probe-rs --dead-board`, below) and report the message.

A board already waiting in Katapult (double reset, button, empty
application): name its node, `--port /dev/serial/by-path/...` (or the
`/dev/ttyACM*` node); the tool writes it only then, and only if the node
carries Katapult's USB id. Which board waits there cannot be checked, so
the identity rule applies: `--port ... --yes` writes without a question;
without `--yes` a terminal asks and no terminal refuses.

Exit status 3 means the board was left in Katapult: the message says
whether the image is partial and gives both ways back: the `--port <node>`
command to flash again (after a power cycle reach Katapult by its double
reset or button), and, if that fails the same way, the debug probe
(`--flash-method probe-rs --dead-board`), which does not depend on how
Katapult answers. The bootloader itself is never written. Ctrl-C (also
SIGTERM, SIGHUP) once the board was asked to enter Katapult stops the
transfer before the next block, leaves Katapult waiting (exit 3, partial
image, rerun with `--port`); before the first block the old image should
start again. A command in flight is finished first (at most about 4 s);
after COMPLETE a signal ends the wait for the board (written and started,
not checked). SIGKILL is the only hard stop.

On the Octopus V1.1 H723, Katapult as built by default writes at most
128 KiB behind its 128 KiB offset: a larger image is refused before
anything is touched.

## With the build tool: `cargo build-fw --flash` (debug probe)

**Hardware status: run on the simulator only** (a fake `probe-rs` and
simulated boards on ptys); the first real flash is hardware test 229.

`--flash` builds the image of one device of a printer config and writes it
with a debug probe through `probe-rs` (flash slice 1; Katapult and the
RP2040 ROM have their own sections on this page,
[firmware-flash-proposal](../firmware-flash-proposal.md)):

```sh
cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
    --flash --flash-method probe-rs --print     # the plan only; nothing is touched
cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
    --flash --flash-method probe-rs
```

What it does, in order (and what stops it):

1. Takes the board's ownership lock by its id (and by its `previous-id`)
   for the whole run. A running daemon or `kiseki-cli` session owns it:
   `device main is owned by kiseki-printer (pid N). Stop it (systemctl stop
   kiseki-printer, or end that kiseki-cli session) and run this again.`
2. Finds the board under `/dev/serial/by-id` by its `link id=`, then by its
   `previous-id` (`found main under its previous id P; it will come back as
   I`), or on `--port TTY`. Not found: refused, with the ids seen.
3. Identifies it and, when its image has this host's schema, reads every
   motor's enable and stream state, the heaters' state and the hash of the
   chip's unique ID. These are reads only: they never restart the board's
   host-loss timer, so running the tool again and again never keeps a
   dead host's drivers or heaters on. A moving board is always refused. A
   heater that is on (or armed) is refused (the probe halts the chip with
   its outputs frozen). An enabled driver is refused unless
   `--force-release`, which prints the warning below and goes on. When the
   state cannot be read (another schema, `--dead-board`, no thermal report:
   a board whose host timed out sends none while a heater is configured)
   it says a heater MAY be on and asks on a terminal; with no terminal it
   is refused unless `--accept-unknown-state` (`--force-release` and
   `--yes` never accept an unknown state).
4. Runs `probe-rs list`: exactly one probe must be attached, or name it
   with `--probe VID:PID[:SERIAL]`. Every later probe-rs call names that
   probe in full and runs with `--non-interactive`.
5. Checks that the probe is wired to this board: reads the chip's unique ID
   through the probe (`probe-rs read ... b32 0x1fff7590 3` on the G0B1)
   and compares it with what the board reported over USB. A mismatch is
   refused before anything is written (`the debug probe ... is NOT wired to
   main`), naming both. It then prints which probe and chip it will use and
   which board it checked. When the identity cannot be checked (the board
   did not answer, another schema, an RP2040, the read failed) it says
   `IDENTITY NOT CHECKED`: the probe writes whatever board it is wired to.
   Then a confirmation naming probe and chip is required: `--probe ...
   --yes` answers it without a question (on a terminal too); otherwise a
   terminal asks, and without a terminal it is refused. Every flash method
   follows this one rule when the identity is not checked, with its own
   naming flag (`--probe`, `--usb-path`, `--uf2-dir`, `--port`). On a terminal with the identity checked it asks `Flash main
   through probe <probe> (<chip>) now (it resets)?` (`--yes` answers it).
6. Runs `probe-rs download --chip <mcu> --probe <probe> --non-interactive
   --verify <elf>` and `probe-rs reset --chip <mcu> --probe <probe>
   --non-interactive` (the board file's `mcu` is the chip; output streams
   as it comes; the tool's environment is cleaned to `PATH`, `HOME`,
   `USER`, `LANG`, `LC_ALL`, `TERM`, `NO_COLOR`; a tool that times out is
   killed with everything it started).
7. Waits up to 10 s for the board under its new id (on the same USB path),
   identifies it and compares the build hash with the one this run built.
   Only then: `flashed main: <elf> build hash 0x..., came back as <id>`.

```
WARNING: flashing resets main. Its stepper drivers release at the reset: an
unbraked Z axis DROPS. Support the gantry/bed now.
```

With the state unknown the warning adds that whether a heater is on is
not known, and that one that is stays on, frozen, while the probe writes.

| flag | meaning |
|---|---|
| `--flash` | build, then flash (always builds: the hash checked afterwards is this run's) |
| `--flash-method probe-rs` | the method; the default comes from the board's bootloader and link (Katapult on USB for the SKR; this flag picks the debug probe instead) |
| `--port TTY` | the board's serial device instead of finding it by id; with Katapult, a node with Katapult's USB id is written directly (a board already in Katapult) |
| `--probe VID:PID[:SN]` | the probe, when several are attached; with `--yes` it also answers the identity confirmation |
| `--force-release` | reset although a driver is enabled (never covers an unknown state) |
| `--accept-unknown-state` | flash although the board's state could not be read |
| `--yes` | answer the confirmation (when the identity is not checked, only together with the flag that named the board: `--probe`, `--usb-path`, `--uf2-dir`, `--port` or `--katapult-uuid`); never accepts an unknown state |
| `--dead-board` | the board need not answer (blank or crashed image); its state and identity are then unknown |

Exit status: 0 flashed and checked; 1 failed after the board was touched
(the message says what state it is likely in: a failed download leaves a
partly written image the probe can always rewrite, run it again); 2
refused before anything was touched. One device per run; the probe-rs
method finds USB boards only (CAN boards flash through Katapult over CAN,
below).

**Ctrl-C during a flash** (also SIGTERM or SIGHUP, e.g. a closed
terminal). Before probe-rs starts and after it ends, Ctrl-C stops the tool
at once; nothing is being written. While `probe-rs download` writes, the
first Ctrl-C is held: the tool says so, lets the write finish (a write
cut off half way leaves a partial image that may not start; a finished
one does not) and then stops BEFORE the reset, exit 1, `flash interrupted
... NOT reset`. Press Ctrl-C again to stop the write at once: the tool
stops probe-rs (SIGTERM, SIGKILL after 2 s), waits for it to end, and
exits 1 saying the board's state is unknown, possibly a partial image.
During any other probe-rs call (list, the UID read, the reset) the first
Ctrl-C stops it at once. Either way the board stays locked against other
Kiseki programs until probe-rs is gone, this method never writes the
bootloader region, and the way back is the same: run the flash again
(the probe can always rewrite the board; a halted board may also need a
power cycle). Not run on hardware.

## With the build tool: `cargo build-fw --flash` (RP2040, BTT Eddy USB)

**Hardware status: run on the simulator only** (a simulated RP2040 ROM and
a fake Eddy USB); nothing has been flashed to a real RP2040 by this tool.
The first real flashes are the Eddy USB hwtest beans (hwtest 233
to 235).

For an RP2040 board (the BTT Eddy USB) the build tool writes through the
RP2040's ROM bootloader over USB (method `rp2040-rom`, PICOBOOT); no
Katapult is involved and the ROM cannot be damaged.

**Once per host: the udev rule.** The ROM bootloader (USB id `2e8a:0003`)
can be opened by a normal user only with a udev rule:

```sh
sudo cp docs/user/examples/60-kiseki-rp2040.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

The rule uses `TAG+="uaccess"`: access for the user logged in at the
machine's seat (a desktop or console session). It does not assume a `plugdev`
group: not every distribution has one, and udev ignores an unknown group. Over
ssh without a seat there is no `uaccess`; replace the tag by a group your user
is in (the commented alternative in the file). Without access the flash stops
before writing anything and prints the rule.

**First flash of a blank board.** Hold the board's BOOT button while
plugging it in: it appears as the `RPI-RP2` drive and as `2e8a:0003`.
Find its USB port path (`ls /sys/bus/usb/devices/`, or
`grep -l 2e8a /sys/bus/usb/devices/*/idVendor`) and name it:

```sh
cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print   # the plan, touches nothing
cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path 1-1.3
```

The tool never picks "the only RP2040 in BOOTSEL" by itself. A board named
this way cannot be asked who it is (no Kiseki image runs on it): the tool says
what it did verify (the USB id and the port) and that whatever RP2040 is there
will be **erased**. With `--usb-path` **and** `--yes` it writes without a
question; without `--yes` it asks on a terminal, and without a terminal it
refuses before touching anything. It writes, reads
every page back, reboots the board and waits up to 15 s for it to come back
as `eddy` with the build hash just built.

**Re-flashing a running board.** Without `--usb-path` the tool finds the
board by its id, checks it, asks its firmware to reboot into the ROM, and
writes only to the boot device that appears on the same USB port. A board
whose image is on another schema is refused (use BOOT and `--usb-path`).

**If it is interrupted or fails**, the board stays in its ROM bootloader
with a partial image; run the same command again with `--usb-path` (after a
power cycle, hold BOOT while plugging it in first).

**Fallback: `--uf2-dir`.** If you mounted the `RPI-RP2` drive yourself
(the tool never mounts anything), `--uf2-dir /media/you/RPI-RP2` writes the
UF2 file there instead. The tool checks the drive's `INFO_UF2.TXT` and, if
it can, which USB port the drive is on; if it cannot, it says the drive is
UNVERIFIED. Either way the board's identity cannot be checked: the same rule
as for `--usb-path` (`--uf2-dir` with `--yes` writes without a question;
without `--yes` a terminal asks and no terminal refuses). There is no read-back over the drive: once the whole
file has been written the ROM reboots and the drive disappears, which is
normal (a sync error at that point is not a failure); the come-back check
decides whether it worked. The `--uf2-dir` way is for a board already in
BOOTSEL (it does not wait for a mount).

## With a debug probe (probe-rs)

Wire the probe to the board's SWD header (SWDIO PA13, SWCLK PA14, GND, and
reset if available) and power the board.

```sh
cd fw
cargo run --release
# the same as:
probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

This writes only from the application's start address up, so the bootloader
stays in place. It then streams the firmware's log. To attach to firmware
that is already running, without flashing:

```sh
probe-rs attach --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32
```

| board | chip name for probe-rs | run alias |
|---|---|---|
| SKR Mini E3 V3.0 | `STM32G0B1RE` | `cargo run --release` |
| EBB36 | `STM32G0B1CBTx` | `cargo run-small` |
| Octopus V1.1 H723 | `STM32H723ZETx` | `cargo run-h7` |

**Boards whose status LED is on a debug pin.** On the EBB36 and the Octopus
H723 the LED is on PA13, which is SWDIO. Once the firmware runs, the probe
cannot attach. Build with `--config-node 'firmware { status-pin "<a free pin>" }'` (the `status-pin` of the device's `firmware` node) to keep the debug
port, or flash under reset:

```sh
probe-rs download --chip STM32G0B1CBTx --connect-under-reset \
    target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32
```

## With Katapult over USB

Prerequisites, once per board and your own job: Katapult built for the chip
with USB and the application offset above, installed on the board; and
Katapult's `scripts/flashtool.py` from your Katapult checkout, written below
as `flashtool.py`.

```sh
cd fw
cargo build --release
arm-none-eabi-objcopy -O binary target/thumbv6m-none-eabi/release/kiseki-fw-stm32 kiseki.bin
```

**The board is in Katapult** (first install, or after the steps below). It
appears as a serial device with USB id `1d50:6177`:

```sh
ls /dev/serial/by-id/                  # usb-katapult_<chip>_<serial>-if00
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f fw/kiseki.bin
```

**The board is running Kiseki.** Ask it to reboot into Katapult, then flash:

```sh
DEV=$(ls /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if00)
kiseki-device --serial "$DEV" bootloader
# device accepted: resetting into Katapult in 100 ms; it leaves the link now
sleep 2
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f fw/kiseki.bin
```

`bootloader` is refused while a motor stream is running or queued (`halt`
first), and on an image whose bootloader cannot be entered by software.

**Other ways into Katapult:**

* **Double reset.** If Katapult was built with that option, pressing the
  reset button twice within about half a second keeps it in the bootloader.
  This works whatever state the application is in, and is the recovery path
  when the application does not come up.
* **The 1200-baud touch.** Closing the serial port while it is set to 1200
  baud makes a Katapult build of Kiseki reboot into the bootloader:
  `stty -F "$DEV" 1200`. The host tools never use 1200 baud themselves.
* **An empty application area.** A board with no valid application stays in
  Katapult by itself.

Katapult's flashtool reboots a board into Katapult on its own only when it
recognises the board as running the firmware it was written for; it does not
recognise Kiseki, which is why Kiseki has its own request.

## With the build tool: `cargo build-fw --flash` (Katapult over CAN, EBB36)

> **Hardware status:** simulator and in-memory CAN bus only; **never run
> on a real bus** (hardware tests 236 to 238).

A board whose board file says `katapult` on a CAN link flashes through
Katapult over CAN by default:

```sh
sudo ip link set can0 up type can bitrate 1000000     # as for normal use
cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print   # the plan; touches nothing
cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash
```

What it does: locks the interface and the device id for the whole run (a
running daemon refuses it: stop it first); finds the board by Kiseki
discovery under its id (then `previous-id`), which, like any host start,
resets the node ids of the Kiseki devices on that interface; reads its
state (refusals as for the other methods) and its chip id's hash
`uid_hash`, whose low 6 bytes are the UUID the board's Katapult will
answer with; asks the board to reset into Katapult; waits up to 10 s for
that UUID to answer Katapult's query; gives it node id 128, checks its
UUID with GET_CANBUS_ID, writes and reads back every block, COMPLETE;
then waits for the board to answer discovery under its id with the build
hash just built. Other Katapult nodes and other firmwares' nodes on the
bus are never addressed. Sent to the whole bus: Katapult's query and one
"set node id" for this board's UUID; never Katapult's "clear every node
id". `kiseki-device --can can0 --id <id> identify` prints the board's
`Katapult CAN UUID`.

A board already waiting in Katapult (blank, stuck after an interrupted
flash, or running an older Kiseki image whose chip-id hash meant
something else) is written only when named: `--katapult-uuid <12 hex
digits>` (the UUID as Katapult's tools print it; an interrupted run prints
it in its recovery text). Its identity cannot be checked: with `--yes`
too it is not asked; on a terminal it asks; without a terminal and
without `--yes` it is refused. A board without a printer config needs
the CAN interface and the device id, best in one node: `--config-node 'link "can" interface="can0" id="ID"'` (`--can-interface IF` says the interface too; if both are given they must agree, else the flash is refused).

Exit status and Ctrl-C as for Katapult over USB: 3 when the board is left
waiting in Katapult (the message names `--katapult-uuid <uuid>` to run it
again).

## With Katapult over CAN by hand (EBB36)

Prerequisites: Katapult built for the STM32G0B1 with CAN on PB0/PB1, the
8 KiB offset and **the same bit rate as Kiseki** (1 Mbit/s by default;
Katapult does not detect the rate), installed once through the ROM
bootloader below.

```sh
cargo build-fw btt-ebb36-v1.2 --board        # or: cargo build-fw <printer.kdl> --device NAME
cd fw
arm-none-eabi-objcopy -O binary target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32 kiseki-ebb36.bin
cd ..
kiseki-device --can can0 --id <device id> bootloader    # Kiseki running: reboot into Katapult
python3 flashtool.py -i can0 -q                        # lists the node waiting in Katapult
python3 flashtool.py -i can0 -u <UUID> -f fw/kiseki-ebb36.bin
```

Katapult speaks its own CAN protocol and addresses nodes by its own UUID,
not by the Kiseki device id. Query with only one node waiting.

Bring the CAN interface up first; the settings must match the firmware:

```sh
sudo ip link set can0 type can bitrate 1000000 sample-point 0.75
sudo ip link set can0 txqueuelen 128
sudo ip link set up can0
```

## First install and recovery: the ROM bootloader

Every STM32 has a bootloader in ROM that speaks USB DFU. It is how Katapult
gets onto a board the first time, and the fallback when everything else
fails. Hold the board's BOOT button (or fit its BOOT0 jumper) while powering
up or resetting; it enumerates as `0483:df11`.

```sh
dfu-util -l
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D katapult.bin
```

Writing at `0x0800_0000` replaces whatever bootloader was there. To put
Kiseki itself there, without any bootloader, build it with
`--config-node 'bootloader "none"'` (`cargo build-fw`).

## What a healthy boot looks like

**USB.** The board enumerates as a CDC-ACM serial device:

| property | value |
|---|---|
| USB id | `1209:0001` (a test id, for private use only) |
| manufacturer, product | `Kiseki`, `Kiseki device` |
| serial number | the device id: 12 characters derived from the chip's unique id, or `KISEKI_DEVICE_ID` |
| device node | `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<device id>-if00` |

```sh
ls /dev/serial/by-id/
lsusb | grep 1209:0001
kiseki-device devices              # lists Kiseki USB devices by id
```

**Status LED.** Firmware-owned; patterns repeat every second:

| pattern | meaning |
|---|---|
| slow blink: 500 ms on, 500 ms off | running, no host |
| heartbeat: two short flashes, then off | a host is connected and has spoken recently |
| one long flash, one short flash | bench image, host connected |
| fast blink: 100 ms on, 100 ms off | a fault is latched; `kiseki-device clear-fault` clears it |
| three short flashes | **the overrun guard tripped** (`TickOverrun`): the motion interrupt took too long. Locked out until reset |
| four short flashes | **interrupt priorities wrong** (`InterruptPriority`). Locked out until reset |
| five short flashes | **a boot check failed** (`BootCheck`: crystal, timer clock, USB supply, RAM code). Locked out until reset |
| steady on | panic; the watchdog, if on, resets about half a second later |
| frozen, on or off | hang |
| off | rebooting into the bootloader |

In the three locked-out states the board refuses motion, enables, heating
and configuration until it is reset, but the link stays up: `identify`
works, the fault is reported, and `kiseki-device bootloader` still returns it
to Katapult.

**Log, with a probe attached.** The first lines look like this (serial and
times differ):

```text
kiseki-fw-stm32 0.1.0 on btt-skr-mini-e3-v3.0 (STM32G0B1RE, opt-level 2), board hash ..., UID ...
app at 0x08002000 (bootloader katapult), link usb, clock HSE -> 64 MHz, status LED PD8
tick-in-ram: ... bytes of tick code run from SRAM
reset cause ..., watchdog off (KISEKI_WATCHDOG=off)
device tick 8000000 Hz on TIM2 (timer clock 64000000 Hz)
```

Then `kiseki-device --serial "$DEV" identify` should answer
([Talking to a device](04-talking-to-a-device.md)).

## Troubleshooting

| symptom | cause and remedy |
|---|---|
| the board looks dead after a debug-probe session: LED dark, no USB | a probe session that was killed left the core's *vector catch* armed (the debug register DEMCR), so the next reset halts the core at the reset vector. Clear it with the probe attached, `probe-rs write b32 0xE000EDFC 0`, or power-cycle the board (the register resets only on power-on) |
| `schema hash mismatch` or `protocol version mismatch` from the host | the host tool and the firmware were built from different source trees. Rebuild both from the same tree and reflash |
| `ERROR: device ... runs firmware that was not built for this config` at bring-up | the image's build hash is not the one the printer config implies: it was built from a different board file, for a different link, or with other firmware options (a board-mode build with other nodes, a direct `fw/` build without the config's options, an old image, a bench image). Run the command the message ends with, `cargo build-fw <printer config> --device D`, and flash the result. The cause line says which case it is: an image built with no options (a direct `fw/` build without `KISEKI_*` variables), an image that predates build-option checking (flash it once with `cargo build-fw`), a config that cannot be built at all (fix the config first), or another hash (other board file, link, options or cargo features such as a bench image: both hashes are printed). Switching between printer configs on one board needs a reflash too. If you want to run the config against that image anyway (a test), `kiseki-cli --config ... --allow-firmware-mismatch` prints a WARNING instead (not in the daemon). `kiseki-cli` without `--config` does not check this and talks to any image. **Stop `kiseki-printer` before reflashing a refused board with the plain CLI**: the daemon owns the board while it retries in `no-device`, so `kiseki-device --serial ... bootloader` is refused (`is in use by another Kiseki process`) until it exits |
| LED shows three, four or five flashes | a lock-out, see the table above. `identify` prints the fault and its cause. Reset the board; if it returns, the cause is real (for three flashes, the firmware is too slow on this board: report it) |
| LED fast blink | a latched fault. `kiseki-device identify` shows it; `kiseki-device clear-fault` clears it |
| no `/dev/ttyACM*`, nothing in the kernel log | a charge-only cable, or the firmware is not running: check the bootloader offset the image was built for |
| "device descriptor read error" in the kernel log | USB clock or pins wrong, or a marginal cable or hub |
| the LED never blinks after flashing | the image was linked for another offset, or the chip has a different flash size than the board file says |
| `Permission denied` on the serial device | add yourself to the `dialout` group (`uucp` on some distributions) and log in again |
| timeouts right after plugging in | ModemManager probes new serial devices for a few seconds. Wait, or stop it |
| `kiseki-device clock` reports a rate far from 8 MHz | the timer clock is wrong; the boot log line `device tick ... (timer clock ... Hz)` shows what it runs from |
| the BOOT button is ignored on an EBB36 | on the STM32G0 the BOOT0 pin counts only when an option bit allows it; check the option bytes with the vendor's programmer |
| Katapult cannot flash after a Kiseki image with `KISEKI_WATCHDOG=on` | the running watchdog may reset Katapult. Power-cycle, enter Katapult before Kiseki starts (button or double reset), flash an image with the watchdog off |

## Not yet

* The STM32 ROM DFU is not wrapped by the build tool.
* Kiseki cannot enter the STM32 ROM bootloader from the application (the
  RP2040's it can).
* Flashing from an SD card works only with the vendor's SD-card bootloader
  (`--config-node 'bootloader "sd-card" offset=0x2000'`), which Katapult replaces.
