# 13e. Accelerometer

An *accelerometer* measures how the toolhead or the bed shakes. Kiseki
uses it to find the frequencies at which each axis rings, and suggests
the [input shaper](03f-motion.md#input-shaping) that removes most of the
ringing from your prints. It shakes one axis through a range of
frequencies for about a minute and reads the sensor meanwhile.

You need the sensor only for that measurement. Without one, print the
[ringing tower](12-macros.md#ringing-tower) instead.

## What you need

* An ADXL345 or an ST LIS2DW12.
* A place for it: on a board with an STM32G0 or STM32F103 chip, such as the
  EBB36 or the toolheads of the Sovol Zero and SV06 ACE, or on the SPI pins
  of the
  [printer's own computer](03e-devices-and-links.md#a-sensor-on-the-printers-own-computer).
  A board takes one accelerometer.
* The sensor fixed firmly to the part that moves. On a printer whose bed
  moves in Y, a sensor on the toolhead cannot measure Y: that takes one
  on the bed. The SV06 ACE has both.

## Setting it up

```kdl
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
resonance-test {
    accel "toolhead" axes="x y"
    max-accel 6000
}
```

| node | what it says |
|---|---|
| `spi-bus` | The [bus](03e-devices-and-links.md#buses) the sensor is on. |
| `accelerometer` | The sensor, under a name you choose. `from=` names it as the board file does. |
| `resonance-test` | Which sensor measures which axis, and the limits of the test. |

You need not say how the sensor is turned: the measurement finds that out.

These are the limits you can set in `resonance-test`:

| setting | default | what it means |
|---|---|---|
| `max-accel` | the printer's `max-accel` | The hardest shake allowed, in mm/s². |
| `accel-per-hz` | 75 | How hard the sweep shakes, from 10 to 500: at each frequency the acceleration is this times the frequency, in mm/s², up to `max-accel`. With 75 it is 7500 mm/s² at 100 Hz. |
| `glide-distance` | 40 | How far the axis glides slowly back and forth while it shakes, from one turn to the other, in mm: from 5 to 200, or 0 for no glide. |
| `glide-accel` | 400 | The highest acceleration of the glide, in mm/s², from 100 to 5000. It counts towards `max-accel`. |
| `frequency-range` | `5 130` | The range of the sweep, in Hz: anything from 5 to 150. A run can use another range. |
| `sample-rate` | 1600 | Readings per second: 800, 1600 or 3200. 3200 needs an ADXL345 on a hardware SPI bus: the LIS2DW12 has no such rate, and a bus that the board file marks `peripheral="none"` is too slow. |

The **glide** keeps friction out of the measurement. A head at rest needs
a push before it starts to move, and the small shakes of a sweep can be
too weak for that. While the head glides, friction only pulls steadily one
way. For that the glide has to be clearly faster than the shaking. Its top
speed is about 0.85 times the square root of distance times acceleration:
107 mm/s with the defaults. The shaking reaches `accel-per-hz` divided by
8: 9.4 mm/s with 75. A glide of less than twice that speed is refused, and
so is one that turns so often that its own motion would reach into the
sweep.

A result can be trusted only from a glide at least 8 times as fast as the
shaking. A slower one still lets the head stop and turn round in much of
each pass, and the friction then moves the resonance, by up to 18 % in a
friction model, without showing in the fit. Such a run gives its figures,
but `apply` refuses them and the output names the run to do instead. With
the default glide this concerns an `accel-per-hz` above 107.

Build and flash the board's firmware again after you add the sensor. A
sensor on the printer's own computer needs no firmware.
`configs/printers/sovol-zero.kdl` and `configs/sim/corexy-accel-ebb36.kdl`
are complete examples, and the
[config reference](../config.md#accelerometer-and-resonance-test) has
every detail.

## Checking the sensor

Record the sensor for a few seconds with the printer at rest. This is a
command only, and nothing moves:

```sh
ks accel record toolhead --seconds 3
```

```text
accelerometer `toolhead` (ADXL345, chip id 0xe5) on `tool`: 1600 Hz ±16 g, 3.00 s recorded of 3 s asked: stopped after the 3 s asked
samples 4824 in 603 batches (ok 603); gaps 0 (lost 0, device dropped 0); overflows 0; refused batches 0
X: mean +0.0000 g, rms 0.0041 g, raw -3 to 4, low zero bits 0
Y: mean -0.0000 g, rms 0.0042 g, raw -4 to 4, low zero bits 0
Z: mean +1.0000 g, rms 0.0041 g, raw 253 to 260, low zero bits 0
...
alignment bound (`resonance.measure` leaves the phase out from 3 ms): 0.965 ms = ...
```

Four things to look at:

* The axis that points up or down reads about 1 g and the others about 0.
  A sensor mounted at an angle spreads the 1 g over its axes.
* `rms` is the noise. It should be small and similar on all three axes.
  `low zero bits` only says how finely the sensor measures.
* `lost`, `dropped` and `overflows` should be 0. If they are not, use a
  lower `--rate`.
* The alignment bound should stay below 3 ms. Above it a measurement uses
  only the height of the response, and at 20 ms it is refused.

## Measuring resonances

Home the axis you want to measure, move the toolhead to the middle of the
bed, and raise Z well clear of the bed. Only the measured axis has to be
homed. Nothing checks Z for you.

With the default glide the measured axis travels about 20 mm to each side
of where it starts, up to 25 mm with the shaking and the margins. Near an
end of the axis, where that has no room, it travels the whole 40 mm to the
side with more room instead. It needs about 46 mm in all. Keep that path
clear.

In the web interface, the **Input shaper** tool of the **Calibrate** tab
does all of this, one axis at a time
([Input shaper](07-web-interface.md#input-shaper)). The rest of this section
uses the `ks` commands, and explains the result for both.

First ask what the measurement would do. This moves nothing:

```sh
ks resonance check x
```

```text
X: sweep 5 to 130 Hz in 62.9 s at 75 mm/s² per Hz, up to 6000 mm/s², gliding 40 mm at 400 mm/s², accelerometer `toolhead` on `tool` at 1600 Hz (answered, chip id 0xe5)
travel -23.44 to +20.11 mm from 150.00 and peak 126.9 mm/s (a stop at any moment included), 270 of 762 segments/s, smallest lobe 1.10 microsteps
```

A sensor that does not answer is refused here. The travel and the peak
speed are the most the axis could reach, also if you stop it half way.
`segments/s` is the load on the board and the most it can carry, and
`smallest lobe` is the smallest shake, which must be above one microstep.

Then measure:

```sh
ks resonance measure x
ks resonance measure y
```

Each takes a little over a minute. The axis shakes and buzzes, rising in
pitch, while it glides back and forth, and ends where it began.

| option | does |
|---|---|
| `--from HZ`, `--to HZ` | Sweep another range than the config's, from 5 to 150 Hz. Keep the expected resonance inside it. |
| `--accel-per-hz N` | Shake harder or softer than the config's `accel-per-hz`. |
| `--glide-distance MM` | Glide another distance than the config's; 0 turns the glide off. |
| `--glide-accel MM/S2` | Glide with another acceleration. More makes the glide faster. |
| `--max-accel MM/S2` | Lower the acceleration limit. |
| `--accel NAME` | Use another sensor than the one `resonance-test` names for the axis. |

`--max-accel` can only lower what the config allows. If the sweep is too
gentle for the motors to follow, it is refused, and the message says
which `max-accel` to set in `resonance-test`:

```text
X would move less than one microstep (0.0125 mm) above 40.8 Hz at resonance-test max-accel 500 mm/s²: set resonance-test max-accel to at least 5470 mm/s² to reach 130 Hz, or measure up to 40 Hz
```

`max-accel` in `resonance-test` may be higher than your printing limit. A
motor can then skip steps without Kiseki noticing, so home again after
the first run at a new value.

On the web interface, the **Input shaper** tool of the **Calibrate** tab
does the same step by step
([Input shaper](07-web-interface.md#input-shaper)).

### Reading the result

```text
X: resonance 48.0 Hz, damping 0.081, peak gain 6.3
type       Hz  damping  remaining  worst ±5%    length    corner
zv       48.0     0.08       <1 %        7 %   10.5 ms  0.052 mm  <- suggested
mzv      47.8     0.08       <1 %        4 %   15.7 ms  0.079 mm
zvd      48.0     0.08       <1 %       <1 %   20.9 ms  0.105 mm
42355 samples, 0 lost, 0 FIFO overflows, alignment within 0.6 ms, scale 1.00
not in force yet: `resonance apply x` uses the suggested shaper and saves it. As config text:
axis "x" { input-shaper "zv" frequency=48.0 damping=0.08 }   // measured, remaining vibration under 1 %, at most 7 % if the resonances are up to 5 % off
```

This run is from the simulator, with `--from 20 --to 70`.

| column or line | meaning |
|---|---|
| resonance | each ringing frequency found, with its damping |
| remaining | the ringing predicted to remain after a corner, compared with no shaper |
| worst ±5% | the same if the real frequency is up to 5 % off (10 % when the result is an estimate) |
| length, corner | how long the shaper is and how much it rounds a corner; shorter is better |
| `<- suggested` | the shortest shaper whose remaining and worst figures are both 10 % or less |
| "no shaper reaches the 10 % target" | none does; the one with the smallest worst case is suggested |
| `sample times within` | how far the time of a sample can be off at worst, what it is made of and when in the sweep that was |
| `the sample times are in doubt`, `the phase of the response did not fit` | the resonances were found from the height of the response alone. The frequencies are usually right, but a sensor that clips or a resonance above the range would not show, so nothing is recommended: measure again, or [pick a shaper yourself](#keeping-it) and judge it with a test print |
| "Resonance frequency is clear, but shape is not ideal: remaining vibration is an estimate." | you can use the suggested shaper; see [below](#when-the-shape-is-not-ideal) |
| `<8 %`, "probably under 8 %" | an estimate: the worst case within ±10 %, rounded up. It can be a point or two more, and more with a second resonance that the measurement did not see |
| `-` under remaining | the result is an estimate: the figure for an ideal resonance would read as a promise, so only the worst case is given |
| "The small peak near ... is uncertain and is not counted" | the shaper is made for the main peak only; the small one rings too little to matter much |
| "(frequency not clear)", "the resonance frequency is not clear" | there is a peak, but the real frequency may be another. The figures read `not known` and no shaper is recommended. The message names the peak it found and the next thing to do, for example to measure with the glide |

The predicted vibration leaves out the ringing that comes from moving in
whole microsteps, which no shaper removes. More microsteps make it
smaller.

### When the shape is not ideal

The measurement compares your printer with an ideal resonance, a single
smooth peak. Real printers have some play and friction, so the peak can be
rough or flattened even when it is clear where it is. The shaper is then
made for the right frequency, but how much ringing it leaves can only be
estimated. Kiseki suggests a shaper that forgives a frequency up to 10 %
off, usually `mzv`, instead of the shortest one. Apply it, then look at the
corners of a test print. If they still ring, try `zvd`.

Only a run with the glide, at its default speed or faster, can give this
result. Without the glide, friction can move the peak and still leave it
looking clean.

### Keeping it

A measurement changes nothing by itself. To use a shaper, press **Apply**
beside it on the page, or run:

```sh
ks resonance apply x          # the suggested one
ks resonance apply x mzv      # or another type
```

`apply` uses the shaper from then on and saves it in the
[saved data](03d-your-own-printers-file.md#saved-data), so it is still
there after a restart. It never changes your own config file, and it is
refused during a print.

The suggested shaper comes from the latest measurement of the axis:

* If that measurement gave no result, because it was stopped or refused,
  `apply` is refused. It does not fall back to an older one; measure
  again.
* If the glide was [too slow](#setting-it-up) for the shaking, friction may
  have shifted the result, and `apply` is refused with the run to do
  instead.
* If the resonance frequency is not clear, or was found from the height of
  the response alone, no figure backs the suggestion
  and `apply` is refused. Do what the message says and measure again.
* If the frequency is clear but the shape is not ideal, `apply` sets the
  shaper and repeats that the remaining vibration is an estimate.
* If no shaper reaches the 10 % target, `apply` sets the best one and says
  that it is above the target, with its figures.

You can pick a shaper yourself even where the suggestion is refused, as
long as there is a result to take it from: press **Apply** in its row under
**All shapers and the figures**, or name it, as in
`ks resonance apply x mzv`. The reply says what is not known about it.
Check it with a test print.

`ks resonance last` shows the results again. A result belongs to the
machine it was measured on, so the results are cleared when the config is
reloaded with a change, when the session reconnects and when the daemon
restarts. `last` and `apply` then say that the result was cleared.

### Stopping it

* `ks abort`, from a second terminal, stops the shaking within about 1.5 s
  (0.7 s with the default glide). The toolhead stays where the stop leaves
  it, at most as far from the start as the travel that `check` shows, and
  the message says how far. The axes stay homed, there is no fault, and
  there is no result. If the sweep had already finished, the toolhead is
  back at its start; the recording runs on for 2 s after that, and an abort
  then only ends it early, so you still get the result. **Stop the
  measurement** on the web page does the same.
* `ks estop` stops everything at once. Run `ks recover` afterwards.
* Closing the client does not stop the measurement. It belongs to the
  daemon, and a second client sees it too.

Commands you send during a measurement wait and run afterwards, from
wherever the measurement left the toolhead. `clear-queue` drops them, and
`estop` cancels them. A print started during a measurement is refused;
one sent before the measurement began runs after it.

### A measurement without a result

When the sweep ran to its end but gave no result, the measured response is
kept. `ks resonance last` prints the highest gain in each 10 Hz, and the web
interface and `ks-tui` plot it. A gain of 1 means the toolhead follows the
motors exactly; a resonance is a peak clearly above that.

The samples of the latest sweep of each axis are kept too, with or without
a result. `ks resonance save x FILE` writes them to a CSV file, and so does
**Save the samples (CSV)** on the web page. The first lines, which start
with `#`, say what the sweep was and how well its sample times are known.
The columns are the time in the sweep, the commanded acceleration, the three
measured ones, and how far the time can be off by the sensor's own timing
and by the board's clock. The next run of the axis replaces them, and they
are cleared together with the results.

## Sample rates on CAN

For a sensor on a CAN toolhead, use `sample-rate 1600` (the default) on a
1 Mbit/s bus and 800 on a 500 kbit/s bus. Those are the rates known to
fit. Above them, expect lost samples, or samples that arrive too late to
be lined up well with the motion. Too many lost samples end the
measurement. With samples that are only late it goes on from the height of
the response alone, as `the sample times are in doubt` in the output says,
and is refused only when they are off by 20 ms or more. The message then
names the rate that fits your bus, for example "set resonance-test
sample-rate to 800 (the highest rate known to fit a 500 kbit/s bus)".

## Recording to a file

`ks accel record NAME FILE` also writes every reading to a CSV file, for
your own analysis. A recording is refused during a print, and while it
runs every move and every print is refused. `abort` ends it early and
keeps what it has.

| option | values | default |
|---|---|---|
| `--rate HZ` | 800, 1600 or 3200 (the LIS2DW12 has no 3200) | 1600 |
| `--range G` | 2, 4, 8 or 16 | 16 |
| `--seconds S` | above 0, at most 120 | 10 |

The columns are `kind,index,tick,x,y,z,residual,late`. A row of kind
`sample` holds one reading: its number, its time in ticks of the board's
clock, and the three raw values. The summary gives the clock's rate. Rows
of kind `read` are for judging the timing and can be ignored. A field is
empty where there is no value.

## Commands

| command | what it does |
|---|---|
| `ks accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]` | Records the sensor at rest and prints a summary. |
| `ks resonance check X\|Y` | Says what a measurement would do. Nothing moves. |
| `ks resonance measure X\|Y` | Measures one axis and suggests a shaper. |
| `ks resonance last [X\|Y]` | Shows the latest results again. |
| `ks resonance save X\|Y FILE` | Writes the samples of the axis's latest sweep to a CSV file. |
| `ks resonance apply X\|Y [SHAPER]` | Uses a measured shaper from now on and saves it. |
| `SET_INPUT_SHAPER` | Sets a shaper by hand ([Motion tuning](14b-supported-gcode.md#motion-tuning)). |

In the console, type the `accel` and `resonance` commands without `ks`
and in lower case. They are not G-code: a print file or a macro cannot
start a measurement.

## When something goes wrong

| the message contains | do this |
|---|---|
| `not homed` | Home the axis. |
| `no room for the glide` | The glide does not fit where the axis is. Move the axis as the message says, or use the `--glide-distance` it names: a shorter glide, or 0 for none. |
| `too slow to keep friction`, `turns … times a second, too often` | The glide would not help. Use the `--glide-distance` or the `--glide-accel` the message names. |
| `more than half of … too little for the shaking` | The glide's acceleration is too high for this `max-accel`. Lower it with `--glide-accel`, or raise `max-accel`. |
| `towards its maximum first`, `towards its minimum first` | The sweep, a stop during it and a margin (1 mm, more for a stronger shake) do not fit there. Move by the amount the message names. |
| `reaches … mm/s, above the velocity limit` | If the message names a `--glide-distance`, use that. Without a glide: a stop early in the sweep is faster than the sweep itself (30.5 mm/s on the default range). Start higher, with the `--from` the message names; a lower `--max-accel` does not help. If you raised `accel-per-hz`, lower it. Or raise the axis's `max-velocity` if it is set very low. |
| `axis is too short` | Start higher, with the `--from` the message names. If it names none, the axis cannot be measured over that range. |
| `less than one microstep` | Raise `resonance-test max-accel`, the `--max-accel` you gave or `accel-per-hz`, or lower `--to`, as the message says. |
| `did not answer its configuration` | The sensor is missing, unplugged, or not in the board's firmware. |
| `no accelerometer measures` | Name the sensor in `resonance-test`. |
| `a sweep can go from` | Give `--from` and `--to` within the range the message names. |
| `may only lower` | `--max-accel` is above the config's; change the config instead. |
| `above its max-accel` | Lower `resonance-test max-accel`. |
| `this firmware image has no accelerometer` | Build the board's firmware with the accelerometer. |
| `bus error`, `sent nothing for 500 ms` | Check the sensor's cable. |
| `do not follow the motion`, `follows the motion at only` | Check that the sensor is fixed firmly to what moves, and check the wiring. Friction can cause this too: if the message goes on to name a command, run it. |
| `the glide was too slow for this shaking` | Run the command the message gives: a faster or longer glide, or weaker shaking where no faster glide fits. |
| `no resonance found`, `still rising at` | The axis resonates above the range. Widen it, at most to 150 Hz. |
| `the shaking was too weak to overcome friction` | The head stuck instead of moving with the motors, so nothing is known about its resonance. Run the command the message gives. After a run without the glide that is one with it; after a run with it, a faster glide or a higher `--accel-per-hz`. Raise `max-accel` first if it says so. If it stays, check that the head starts moving without a firm push (grease the rail) and that the belts are tight. |
| `no resonance found`, `only a weak peak` | The axis hardly rings, so an input shaper would change little. |
| `no resonance found`, `does not have the shape of a resonance` | Look at the response. Check for loose parts, and that the sensor is fixed firmly. |
| `no resonance found`, `the response is flat` | The axis is stiff over this range. Widen it if it can be wider. |
| `no usable response above` | Check the mounting, and try a higher `max-accel`. |
| `there is a peak at about … friction bends the response` | The head stuck for part of each shake, so the peak is real but its frequency is not the resonance: it moves with the strength. Set no shaper from it. Run the command the message gives. |
| `the sweep starts too close to it` | You narrowed the range to just around the resonance. Start lower, best at 5 Hz. |
| `the accelerometer reads … g at rest` | Before the sweep the sensor did not read gravity, 1 g in total (0.7 to 1.4 g passes). The board file names another chip than the one fitted, or the sensor is faulty. |
| `the accelerometer reads … times the real acceleration` | The readings are wrong by a factor of about two or more, which no resonance explains. Record the sensor at rest: the axis that points up or down must read about 1 g. If it does not, the board file names another chip than the one fitted, or the sensor is faulty. |
| `too many lost samples`, `cannot be lined up with the motion` | See [Sample rates on CAN](#sample-rates-on-can). |
| `an eddy probe calibration session is open` | Run `eddy accept` or `eddy abort` first. |
