# Triggered stops: homing and probing

Status: **PROPOSED, NOT IMPLEMENTED.** Tracked in bean `blt-fy93`.

A triggered stop is a move that ends early when a sensor condition becomes true.
Homing, probing, sensorless homing and filament-runout stops are all this.

## The hard case

A flying-gantry CoreXY has four Z motors on one device (the mainboard) and the Z
sensor on another (the toolhead, on CAN). The sensor triggers on the toolhead; the
Z motors on the mainboard must stop. Two things matter, and they are different:

1. **Accuracy of the reference.** Z=0 must be where the gantry was *when the sensor
   triggered*.
2. **Overshoot.** How far the gantry travels after the trigger before it stops.

## Key idea: the reference is the trigger instant, not the stop position

The proposal does not define Z=0 as "where the motors ended up". It defines it as
"where the motors were at the trigger tick":

* The sensor device latches its own tick counter at the instant of the trigger.
* The host converts that tick to each motor device's tick through the clock models.
* The host already holds a bit-exact copy of every segment each motor ran, so it
  computes each motor's exact position at that tick. No step history is needed on
  the device.
* The motors' actual stop position is read back afterwards. The difference is the
  overshoot, which is known exactly and simply becomes part of the current position.

So overshoot does **not** move the reference. The reference error is
`clock sync error x speed`: at the 25 us placeholder target and 5 mm/s that is
0.125 um. This holds no matter how long the stop takes.

Overshoot still matters **physically**: a nozzle pressed into the bed, a probe
driven past its range, a gantry pushed into its end stop. That is why the stop
must also be as fast as we can make it.

## Stopping fast

### Stop groups

A stop group is a numbered set of motors, possibly on several devices, plus one or
more trigger sources. The host sets it up before the move:

* On each motor device: "motors M belong to group G, arming sequence S".
* On the sensor device: "watch resource R for condition C from tick T; when it
  becomes true, fire group G, sequence S".

The sequence number makes every later message idempotent: a device acts on the
first stop it sees for (G, S) and ignores repeats.

### What happens at the trigger

On the sensor device, in the same interrupt or motion tick that sees the condition:

1. Latch the trigger tick.
2. Stop any of **its own** motors that are in the group, immediately.
3. On CAN, send a **stop broadcast** frame: a fixed high-priority identifier that
   every device on the bus receives, carrying group, sequence and source. It is
   sent several times, since a broadcast has no acknowledgement of its own.
4. Send a `Triggered { group, seq, tick }` message to the host on the normal link.

On each motor device, a stop for an armed (G, S) halts those motors **immediately,
with no deceleration**, ends their streams in a "stopped by trigger" state (not a
fault), discards their queues, and records the stop tick. The host then reads the
positions.

Motors of one group on one device stop on the same motion tick. The four Z motors
of the flying gantry therefore stop together and the gantry stays level.

### The three paths a stop can take

All three are active at once; whichever arrives first wins and the rest are ignored.

| Path | When it applies | Expected delay (estimate, not measured) |
|---|---|---|
| **Local** | sensor and motors on the same device (endstop on the mainboard, sensorless homing) | within one motion tick, about 50 us |
| **CAN broadcast, received directly** | motor device is on the same CAN bus as the sensor device, **including a mainboard acting as the USB-CAN bridge** | about 0.15 to 0.4 ms: wait for a frame already on the wire, send ours, act within one motion tick |
| **Through the host** | always (decided: halts go through the host) | about 1 to 3 ms typical, with no hard upper bound, since it crosses Linux |

The bridge case is the important one. The common layout for the flying-gantry
printer is a mainboard that bridges USB to CAN, with the toolhead on that bus. The
mainboard forwards CAN frames to the host, so it sees the stop broadcast itself
and can act on it directly. The host is not in the stop path at all.

At 5 mm/s, 0.4 ms is 2 um of overshoot and 3 ms is 15 um. At 20 mm/s they are
8 um and 60 um.

If the motor device is not on the sensor's bus (toolhead on CAN through a separate
adapter, mainboard on its own USB cable), only the host path exists. The host
handles the relay on its print-time threads, never in Python. Users who need a
faster stop in that layout can wire the sensor signal to a mainboard pin, which
turns it into the local path.

### If the trigger never comes

* **End of travel.** The homing move is an ordinary stream planned to rest with a
  maximum distance. If it finishes without a trigger, the result is "not triggered"
  and nothing faults.
* **Sensor device lost.** While a group is armed, the sensor device sends a small
  "still armed" broadcast at a fixed interval, and the host relays it to devices
  that cannot hear the bus. A motor device that misses it for a set time stops the
  group and raises a fault. Without this, a toolhead that resets mid-probe would
  let the gantry drive into the bed.
* **Already triggered when armed.** Reported at once as its own result, so homing
  can back off and retry.

## Wire shape (sketch)

| Message | To | Purpose |
|---|---|---|
| `group/join { group, seq, motors, keepalive_ticks }` | motor device | put motors in an armed group |
| `trigger/arm { group, seq, resource, condition, from_tick }` | sensor device | watch a resource |
| `group/disarm { group, seq }` | both | end of move, whatever the outcome |
| `group/stop { group, seq }` | motor device | the host-relayed stop |
| topic `Triggered { group, seq, tick }` | host | from the sensor device |
| topic `GroupStopped { group, seq, tick, cause }` | host | from each motor device |
| CAN broadcast `stop` / `alive` `{ group, seq, source }` | all devices on the bus | below the message protocol, one frame |

Conditions to begin with: a digital input at a level, with an optional
minimum-duration filter. A threshold on a sampled sensor (eddy-current probe, load
cell) uses the same arm and fire path, with the comparison done on the sensor
device.

The existing `Halt` becomes the special case "stop group 0, which is every motor".

## Deliberately left out for now

* **Decelerating stop.** Immediate stop gives the least overshoot and is safe at
  homing speeds. A ramped stop for high-speed triggers can be added as a parameter.
* **One group split across devices stopping at the same instant.** Devices would
  stop at slightly different times, by the difference in path delay. An "all stop
  at trigger time plus a fixed delay" scheme would fix it, at the cost of more
  overshoot. Not needed while a gantry's motors share a device.
* **Device-repeated motion until a trigger** (as Prunt does). A stream with a
  maximum distance covers homing without a new motion primitive.
* **CAN FD or a dedicated stop wire** as further accelerators.

## Open questions

1. Is "reference = position at the trigger tick" acceptable, with overshoot
   treated as a physical concern only?
2. Immediate stop with no deceleration as the only mode to begin with?
3. Should the keepalive be mandatory for every armed group, or optional for
   local-only groups where sensor and motors share a device?
4. Latency targets: what overshoot is acceptable at what probing speed? This sets
   whether the host-only path is ever good enough for Z.
