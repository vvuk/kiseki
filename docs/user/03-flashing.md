# 3. Flashing

`cargo build-fw ... --flash` builds the image of one device and writes it.
The method follows from the board's bootloader and link; `--flash-method`
picks another.

| board | default method | other ways |
|---|---|---|
| SKR Mini E3 V3.0 (USB) | `katapult` over USB | `probe-rs`; Katapult's flashtool by hand; STM32 ROM DFU |
| EBB36 (CAN) | `katapult` over CAN | Katapult's flashtool by hand; STM32 ROM DFU |
| Octopus H723 (USB) | `katapult` over USB | `probe-rs`; STM32 ROM DFU |
| Manta M8P V2.0 (USB, through the board's hub to its compute module) | `katapult` over USB | `probe-rs` (SWD header J24); STM32 ROM DFU (BOOT0 button) |
| Eddy USB (RP2040) | `rp2040-rom` | `--uf2-dir` (a drive you mounted) |

```sh
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --print   # the plan; touches nothing
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash
```

References: [`fw/README.md`](../../fw/README.md),
[`docs/katapult-interface.md`](../katapult-interface.md),
[`docs/firmware-flash-proposal.md`](../firmware-flash-proposal.md).

## What every method does

1. **Locks** the device id (and its `previous-id`) for the whole run. A
   running `kiseki-printer` or another Kiseki program owning the board
   refuses the flash: stop it first.
2. **Finds** the board by its `link id=`, then by `previous-id`, or on
   `--port TTY`.
3. **Reads** its state (reads only; they never keep a dead host's drivers
   or heaters alive). A moving board is refused; an enabled driver or a
   heater that is on is refused unless `--force-release`. If the state
   cannot be read it asks on a terminal, and without one refuses unless
   `--accept-unknown-state`.
4. **Warns** before the reset: the drivers release, and **an unbraked Z
   drops**.
5. **Writes and verifies**, then succeeds only when the board answers
   under its id with the build hash just built (with `--elf`, the
   prebuilt image's).

When the board's identity cannot be checked (a board already in its
bootloader, a probe whose chip ID could not be read), the tool says so and
writes only after a confirmation: the flag that names the target
(`--probe`, `--port`, `--usb-path`, `--uf2-dir`, `--katapult-uuid`)
together with `--yes`, or a question on a terminal.

| flag | meaning |
|---|---|
| `--flash-method M` | `probe-rs`, `katapult` or `rp2040-rom` |
| `--port TTY` | the board's serial device, or a Katapult already waiting there |
| `--probe VID:PID[:SN]` | the debug probe, when more than one is attached |
| `--usb-path PATH` | an RP2040 already in BOOTSEL on this USB port path (`1-1.3`) |
| `--uf2-dir DIR` | an RP2040 boot drive you mounted at DIR |
| `--katapult-uuid U` | a CAN board already waiting in Katapult (12 hex digits) |
| `--can-interface IF` | the CAN interface, for a board without a printer config |
| `--force-release` | reset although a driver is enabled |
| `--accept-unknown-state` | flash although the board's state could not be read |
| `--yes` | answer the confirmation |
| `--dead-board` | the board need not answer (blank or crashed image) |
| `--elf FILE` | flash this prebuilt image instead of building ([below](#flashing-a-prebuilt-image-on-the-printer-host)) |

Exit status: 0 flashed and checked; 1 failed after the board was touched
(the message says in what state); 2 refused before anything was touched;
3 the board was left in its bootloader (the message gives the command to
run again). Ctrl-C stops between blocks or sectors and leaves the board in
its bootloader; with probe-rs the first Ctrl-C lets the running write
finish and stops before the reset, a second stops it at once. The
bootloader itself is never written.

## Flashing a prebuilt image on the printer host

A printer host that cannot build (the Trident's Pi) flashes an image built
elsewhere with `--flash --elf FILE`. It needs only the `kiseki-fwbuild`
binary (built for its CPU), the `configs/` tree and the ELF: no `fw/`, no
cargo, no checkout.

```sh
# on the machine that builds: the image, copied as <config>-<device>.elf
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --out dist/
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36 -p kiseki-fwbuild
# copy target/aarch64-unknown-linux-gnu/release/kiseki-fwbuild, configs/ and
# dist/*.elf to the printer host; there:
./kiseki-fwbuild configs/printers/trident-manta-ebb36.kdl --device tool \
    --flash --elf dist/trident-manta-ebb36-tool.elf --print   # plan and the ELF's hash; touches nothing
./kiseki-fwbuild configs/printers/trident-manta-ebb36.kdl --device tool \
    --flash --elf dist/trident-manta-ebb36-tool.elf
```

The options are resolved from the config exactly as for a build, and
before anything is touched the build hash the ELF carries must be the one
they give. Another device's image (the `main` ELF given for `tool`), an
image of another board or link, or one built from a changed config or with
other `--features`, or other `--set` options that change the image
(`test-pwm-outputs`, `test-neopixel`, `burst-limit`, `step-mirror`,
`boot-marker`), is refused (exit 2) with both hashes named.
An ELF without a build identity (built before 2026-12-05, or not Kiseki's)
is refused: rebuild it. An image built for another bootloader offset, or
whose loadable segments overlap, is refused. Then the flash runs as above:
the same locks, state checks, refusals, warning and come-back check against
the ELF's hash. The file is read once, at the start: what was checked is
what is written, even if the file is replaced while the run waits (probe-rs
is given a private copy of those bytes). For the Eddy USB the UF2 is made
from the ELF in memory.

Logging on or off is in the hash, the `DEFMT_LOG` level is not: a
logging-on image built by hand at `debug` passes the check for the `info`
image `cargo build-fw` makes (see [building](02-building-firmware.md)).

The device id is not in the build hash: two devices on the same board file
and link with the same options (each with its own `id=`) have the same
hash, so the image of one passes the check for the other. It is written,
and the come-back check then fails (the board answers under the other id);
flash the right ELF.

What makes the hashes match is the board file's content, the link and the
options the config gives: not the board's name or where its file lies.
Boards are found as for a build: beside the config, in `boards/` or
`../boards`, or with `--board-dir`. Board mode by id (`<board> --board`)
looks the board up in the nearest `configs/boards` above the input, then
above the current directory.

`--elf` needs `--flash`; `--out` and `--clippy` do not go with it.

## Katapult over USB (SKR Mini, Octopus, Manta)

Kiseki's own Katapult client (no Python): it asks the running image to
enter Katapult (an image on another schema gets the 1200-baud touch),
takes only the Katapult device (`1d50:6177`) that appears on the **same
USB port**, writes every block, reads it back, and checks the come-back.

A board already waiting in Katapult (double reset, empty application) is
written only when named: `--port /dev/serial/by-path/... --yes`.

Katapult erases each flash page or sector when its first block arrives and
answers nothing meanwhile: on an STM32H723 a 128 KiB sector takes up to
4 s, so the write pauses at each 128 KiB sector that held data (an erased
sector does not stall). The client waits up to 10 s for each reply (USB and
CAN); the limit is per command, not for the whole run. A board that stays
silent longer fails the run with "no reply from Katapult to SEND_BLOCK for
10.0 s", the block and its address; the board then waits in Katapult with a
partial image, and the same command with `--port <node> --yes` (over CAN:
`--katapult-uuid <uuid> --yes`) writes it again.

The image may fill the chip's flash behind the bootloader offset (on an
STM32H723ZE behind Katapult: `0x0802_0000..0x0808_0000`, 384 KiB); the
flash budget, the end `--flash --print` shows and the check before writing
all use that window. Kiseki assumes a Katapult built for the chip's whole
flash (user decision 2026-12-05). Katapult's own default for the H723 is
smaller (`FLASH_SIZE` 256 KiB from the start of flash, so 128 KiB behind its
offset), and Katapult does not report its size: with such a Katapult an
image over 128 KiB is rejected by Katapult during the write, and the board
stays in Katapult without a runnable application. Rebuild Katapult with
`CONFIG_FLASH_SIZE=0x80000` (H723ZE) and flash again.

The Trident's Manta M8P V2.0 runs Katapult built for the H723's whole
512 KiB: it writes `0x0802_0000..0x0808_0000` (384 KiB). The Manta's
image builds (35 % of that region) and has never been flashed.

## Katapult over CAN (EBB36)

```sh
sudo ip link set can0 up type can bitrate 1000000
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash
```

The tool finds the board by Kiseki discovery under its id (this resets the
node ids of the Kiseki devices on the interface, as any host start does),
reads its chip-ID hash, whose low 6 bytes are its Katapult CAN UUID, asks
it to reset into Katapult, waits for that UUID, writes, reads back and
checks the come-back. Other nodes on the bus are never addressed, and
Katapult's bus-wide "clear node ids" is never sent.
`kiseki-device --can can0 --id ID identify` prints the board's
`Katapult CAN UUID`.

A board already waiting in Katapult: `--katapult-uuid <uuid>` (with `--yes`
to skip the question). Without a printer config give the interface and id:
`--config-node 'link "can" interface="can0" id="<id>"'`.

### Identical boards with one image (toolchangers)

Boards of one kind (the Trident's two EBB36 toolheads, a toolchanger's
tools) can share one image: give each link a **chip-suffixed id**,
`id="<prefix>-xxxx" id-suffix="chip"`
([page 5](05-printer-configuration.md#devices-and-links)). The image
carries only the prefix; each board appends `-xxxx`, the first four hex
digits of its own Katapult CAN UUID, at start. So the toolhead whose
Katapult UUID is `1c5d71fffcd7` answers as `trident-ebb36-1c5d`, the one
with `7572a3173ee8` as `trident-ebb36-7572`, from the same file.

Learning a board's suffix before its first Kiseki flash: Katapult lists the
UUIDs of the boards waiting on the bus; the first four hex digits are the
suffix. On a board running Kiseki,
`kiseki-device --can can0 --id <id> identify` prints
`Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`.

Every chip-suffixed device with the same prefix, board and options builds
the same image with the same build hash, so build it once and flash it to
each board. A board declared in the config is flashed as usual; one that is
not (yet) declared through board mode with the same link node:

```sh
cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash   # toolhead 0, trident-ebb36-1c5d
cargo build-fw btt-ebb36-v1.2 --board \
    --config-node 'link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"' \
    --flash --katapult-uuid 7572a3173ee8 --yes                                   # toolhead 1, waiting in Katapult
```

Board mode gives the same image only when the config's device has nothing
else in it that shapes the image (a `neopixel`, a `firmware { }` node, a
probe bus on that device): `--print` of both shows the build hash.

The flash refuses the wrong board before anything is touched whenever the
chip ID can be read first: a running board whose chip ID gives another
suffix than the config's id, a board flashed by debug probe (its UID is read
through the probe, also with `--dead-board`), or a `--katapult-uuid` whose
first four hex digits are not it ("wrong board for device `tool`: ... would
come back as `trident-ebb36-7572`, not `trident-ebb36-1c5d`"). A board
already waiting in Katapult over USB (`--port`) shows no chip ID: its suffix
is checked only when it comes back, and if it was another board of the kind
the run fails with "WRONG BOARD FLASHED: the board just written came back as
`trident-ebb36-7572` (chip suffix 7572) ..."; that board then runs the
image, the one you meant was not flashed. `--print` says this, shows how the
id is formed and, with `--katapult-uuid`, the id that board comes back as.
A board whose chip ID is all zeros or all 0xFF (an erased or unreadable ID)
answers as `<prefix>-none` and is refused the same way.

## Debug probe (probe-rs)

```sh
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --flash-method probe-rs
```

Exactly one probe must be attached, or name it with `--probe`. Before
writing, the tool reads the chip's unique ID through the probe and compares
it with what the board reported over USB; a mismatch is refused (`the debug
probe ... is NOT wired to main`). It then runs `probe-rs download --verify`
and `probe-rs reset`, writing only from the application start, so the
bootloader stays. USB boards only.

Without the tool, from `fw/` (this also streams the firmware's log):

```sh
cargo run --release                     # SKR Mini (probe-rs chip STM32G0B1RE)
cargo run-small                         # EBB36 (STM32G0B1CBTx)
cargo run-h7                            # Octopus H723 (STM32H723ZETx)
probe-rs attach --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32   # log only
```

On the EBB36 and the Octopus the status LED is on PA13 (SWDIO): once the
firmware runs the probe cannot attach. Build with
`--config-node 'firmware { status-pin "<free pin>" }'`, or use
`probe-rs download --connect-under-reset`.

## RP2040 ROM bootloader (BTT Eddy USB)

The RP2040's ROM bootloader cannot be overwritten; no Katapult is involved.

**Once per host, the udev rule** (the ROM device `2e8a:0003` is otherwise
root-only):

```sh
sudo cp docs/user/examples/60-kiseki-rp2040.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

The rule grants access to the user at the machine's seat (`uaccess`). Over
ssh without a seat, use the commented group line in the file instead.
Without access the flash stops before writing and prints the rule.

**A running board** (the usual case):

```sh
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --flash
```

The tool asks the firmware to reboot into the ROM, takes only the boot
device on the same USB port, erases and writes the image's sectors, reads
every page back, reboots it and waits up to 15 s for it to come back as
`eddy` with the new build hash.

**A blank board, or one left in BOOTSEL.** Hold BOOT while plugging it in
(it appears as the `RPI-RP2` drive and `2e8a:0003`), find its port path
(`dirname $(grep -l 2e8a /sys/bus/usb/devices/*/idVendor)`, the last part is the path, such as `1-1.3`), and name it:

```sh
cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path 1-1.3 --yes
```

The tool never picks "the only RP2040 in BOOTSEL" by itself; whatever
RP2040 is on that port is erased. After an interrupted or failed flash the
board stays in BOOTSEL: run the same command with `--usb-path`.

**A drive you mounted:** `--uf2-dir /media/you/RPI-RP2` copies the UF2
there (no read-back; the come-back check decides). The drive disappearing
at the end is normal.

**By hand:** `kiseki-device --serial DEV bootloader` reboots the board into
BOOTSEL; then copy `fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp.uf2`
to the `RPI-RP2` drive.

## Katapult by hand

Katapult must be built for the chip with the application offset below
(and, on CAN, Kiseki's bit rate, 1 Mbit/s by default). Its
`scripts/flashtool.py` is written `flashtool.py`.

| board | application start | Katapult size |
|---|---|---|
| SKR Mini E3 V3.0, EBB36 | `0x0800_2000` | 8 KiB |
| Octopus V1.1 H723 | `0x0802_0000` | 128 KiB |
| Manta M8P V2.0 | `0x0802_0000` | 128 KiB |

```sh
kiseki-device --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00 bootloader
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f kiseki.bin       # USB
kiseki-device --can can0 --id <id> bootloader
python3 flashtool.py -i can0 -q                                                     # CAN: list
python3 flashtool.py -i can0 -u <UUID> -f kiseki.bin
```

`bootloader` is refused while a motor stream runs. Other ways into Katapult:
a double press of reset (if Katapult was built with it), the 1200-baud touch
(`stty -F "$DEV" 1200`), or an empty application area.

For another bootloader offset build with
`--config-node 'bootloader "<kind>" offset=<offset>'`; for no bootloader
`'bootloader "none"'`.

## STM32 ROM bootloader (first install, recovery)

Hold BOOT (or fit the BOOT0 jumper) while powering up; the board enumerates
as `0483:df11`:

```sh
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D katapult.bin
```

This replaces whatever bootloader was there. Kiseki cannot enter the STM32
ROM bootloader from the application (the RP2040's it can): a button or
jumper is the only way in. The vendor's SD-card bootloader
(`--config-node 'bootloader "sd-card" offset=0x2000'`) flashes from a card,
but Katapult replaces it.

## What a healthy boot looks like

The board enumerates as a CDC-ACM serial device: USB id `1209:0001`,
manufacturer `Kiseki`, product `Kiseki device`, serial number the device id,
node `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`.
`kiseki-device devices` lists it.

| status LED (repeats every second) | meaning |
|---|---|
| slow blink, 500 ms on and off | running, no host |
| heartbeat: two short flashes | a host is connected |
| one long, one short flash | bench image, host connected |
| fast blink, 100 ms | a fault is latched (`kiseki-device clear-fault`) |
| three short flashes | overrun guard tripped (`TickOverrun`); locked out until reset |
| four short flashes | interrupt priorities wrong; locked out until reset |
| five short flashes | a boot check failed (crystal, timer clock, USB supply, RAM code); locked out until reset |
| steady on | panic (with the watchdog on, the chip resets about half a second later) |
| frozen | hang |
| off | rebooting into the bootloader |

A locked-out board refuses motion, enables, heating and configuration, but
its link works: `identify` shows the fault and `bootloader` still works.

## Troubleshooting

| symptom | cause and remedy |
|---|---|
| board dead after a probe session: LED dark, no USB | a killed probe session left the vector catch armed. `probe-rs write b32 0xE000EDFC 0`, or power-cycle |
| `schema hash mismatch` or `protocol version mismatch` | host and firmware from different trees: rebuild both and reflash |
| `ERROR: device ... runs firmware that was not built for this config` | the image's build hash is not the config's. Run the command the message ends with (`cargo build-fw <config> --device D --flash`). For a deliberate test, `kiseki-printer --allow-firmware-mismatch` turns it into a warning |
| `... is in use by another Kiseki process (pid N, kiseki-printer)` | the daemon owns the board, also while it retries in `no-device`. Stop it first |
| flash fails with `Permission denied` on the Katapult or RP2040 node right after the reset | the flash retries the open for up to 3 s while udev applies the node's access rule (a node that leaves its USB path is not waited for; Ctrl-C ends the wait); if it still fails, the board waits in its bootloader (its old image is intact). Check the udev rule and that you are in the `dialout` group (below), and for `Device or resource busy` that no other program (ModemManager, for example) holds the port; then run again with `--port ... --yes` (Katapult) or `--usb-path ... --yes` (RP2040) |
| three, four or five flashes | a lock-out (table above). Reset; if it returns the cause is real |
| no `/dev/ttyACM*` | charge-only cable, or the image was built for another bootloader offset |
| `Permission denied` on the serial device | join the `dialout` group (`uucp` on some distributions) |
| timeouts right after plugging in | ModemManager probing the port; wait or stop it |
| BOOT button ignored on an EBB36 | the BOOT0 pin counts only when an option bit allows it |
