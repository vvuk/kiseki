// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `accelerometer` and `resonance-test`: the sensors of the resonance
//! measurement and its limits. Parsed and bounded here; the measurement is
//! `kiseki_machine::measure` (slice 4). The device carrying an accelerometer
//! gets the firmware option `accelerometer` (`crate::firmware_options`,
//! slice 5).

use crate::{Axis, Errs, LinkClass, Origin, Ref, Transport, parse};
use kiseki_board::model::ResourceKind;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const RT_CHILDREN: &str =
    "accel, max-accel, accel-per-hz, glide-distance, glide-accel, frequency-range, sample-rate";

/// `resonance-test accel-per-hz` without the node, mm/s² per Hz.
pub const RESONANCE_ACCEL_PER_HZ: f64 = 75.0;
/// Its bounds, for the config and for a run.
pub const RESONANCE_ACCEL_PER_HZ_RANGE: (f64, f64) = (10.0, 500.0);

/// `resonance-test glide-distance` without the node, mm: how far the axis
/// glides back and forth under the shaking, from one turn to the other.
pub const RESONANCE_GLIDE_DISTANCE: f64 = 40.0;
/// Its bounds, for the config and for a run (0 besides: no glide).
pub const RESONANCE_GLIDE_DISTANCE_RANGE: (f64, f64) = (5.0, 200.0);
/// `resonance-test glide-accel` without the node, mm/s².
pub const RESONANCE_GLIDE_ACCEL: f64 = 400.0;
/// Its bounds, for the config and for a run.
pub const RESONANCE_GLIDE_ACCEL_RANGE: (f64, f64) = (100.0, 5000.0);

/// Why `mm` is no glide distance, `None` when it is one.
pub fn glide_distance_refusal(mm: f64) -> Option<String> {
    let (lo, hi) = RESONANCE_GLIDE_DISTANCE_RANGE;
    (mm != 0.0 && !(lo..=hi).contains(&mm))
        .then(|| format!("{mm} is neither 0 (no glide) nor in {lo}..={hi} mm"))
}

/// Why `a` is no glide acceleration, `None` when it is one.
pub fn glide_accel_refusal(a: f64) -> Option<String> {
    let (lo, hi) = RESONANCE_GLIDE_ACCEL_RANGE;
    (!(lo..=hi).contains(&a)).then(|| format!("{a} is outside {lo}..={hi} mm/s²"))
}

/// Lowest frequency the sweep may start at, Hz (3.5: the orientation fit
/// needs 5-8 Hz).
pub const RESONANCE_F_MIN: f64 = 5.0;
/// Highest frequency the sweep may reach, Hz (3.5: the excitation's segment
/// rate).
pub const RESONANCE_F_MAX: f64 = 150.0;
/// Default `frequency-range`, Hz.
pub const RESONANCE_RANGE_DEFAULT: (f64, f64) = (5.0, 130.0);
/// Largest `resonance-test max-accel`, mm/s² (a typo guard; the excitation's
/// own pre-flight checks the motors).
pub const RESONANCE_MAX_ACCEL_LIMIT: f64 = 50_000.0;
/// Default `sample-rate`, Hz (decision 4).
pub const SAMPLE_RATE_DEFAULT: u16 = 1600;
/// Largest share of a CAN bus the accelerometer streams on it may take
/// together (the rest is the motion, keepalives and replies of the devices
/// on it): [`kiseki_proto::ACCEL_CAN_SHARE_PCT`], which each device also
/// enforces for its own stream.
pub const MAX_CAN_SHARE: f64 = kiseki_proto::ACCEL_CAN_SHARE_PCT as f64 / 100.0;

/// Largest average CAN share of one stream known to fit the firmware's CAN
/// transmit path (1600 Hz at 1 Mbit/s, 25 %): above it, up to
/// [`MAX_CAN_SHARE`], a stream is accepted with a warning that it is
/// expected to lose samples until slice 5 measures the path on hardware
/// (ksk-dq4h). The
/// expectation and its loss figures come from the simulator's CAN model,
/// which is deliberately pessimistic (two frame times per frame); they are
/// not measurements: the real figures need slice 5's hardware test. A
/// stream that fills its path also spoils its device's clock model; in a
/// measurement (one queue run started before the model degrades) that
/// shows as lost samples or samples that cannot be lined up with the
/// motion, and the measurement refuses its result with the remedy, the
/// lower rate (decision 11; proposal section 15).
pub const KNOWN_CAN_SHARE: f64 = 0.25;
/// Bits per classic CAN frame in the bus-load model: the average 8-byte
/// frame with typical bit stuffing (`docs/protocol.md`, the per-segment CAN
/// cost model); with worst-case stuffing an 8-byte frame is 135 bits, so the
/// worst-case load is up to 4.8 % above the modelled one.
pub const CAN_FRAME_BITS: f64 = 125.0;
/// CAN frames per accelerometer batch (a 63 or 64 B message: a START frame
/// with 5 data bytes and 9 continuation frames of 7).
pub const CAN_FRAMES_PER_BATCH: f64 = 10.0;
const _: () = assert!(
    CAN_FRAME_BITS as u32 * CAN_FRAMES_PER_BATCH as u32 == kiseki_proto::ACCEL_CAN_BATCH_BITS
);

/// A resolved `accelerometer`.
#[derive(Clone, Debug, PartialEq)]
pub struct AccelerometerConfig {
    /// Name.
    pub name: String,
    /// Device index.
    pub device: usize,
    /// Index on the device (the first build: always 0, one per device).
    pub index: u8,
    /// Board resource name.
    pub resource: String,
    /// The chip (the board resource's `kind=`).
    pub kind: kiseki_proto::AccelKind,
    /// Its board `spi-bus` is bit-banged (`peripheral="none"`).
    pub bit_banged: bool,
    /// Where.
    pub origin: Origin,
}

/// The highest rate read over a bit-banged bus, Hz: its CPU cost at
/// 3200 Hz is not measured on hardware.
pub const BIT_BANGED_MAX_HZ: u16 = 1600;

impl AccelerometerConfig {
    /// Why this sensor cannot be read at `rate`, `None` when it can.
    pub fn rate_refusal(&self, rate: kiseki_proto::AccelRate) -> Option<String> {
        if !self.kind.has_rate(rate) {
            return Some(format!(
                "is a {}, whose highest rate is 1600 Hz",
                self.kind.name()
            ));
        }
        (self.bit_banged && rate.hz() > BIT_BANGED_MAX_HZ)
            .then(|| format!("is on a bit-banged SPI bus, read at {BIT_BANGED_MAX_HZ} Hz at most"))
    }
}

/// Which accelerometer measures which axes (`resonance-test` `accel`).
#[derive(Clone, Debug, PartialEq)]
pub struct ResonanceAccel {
    /// Index into [`crate::PrinterConfig::accelerometers`].
    pub accel: usize,
    /// X and/or Y.
    pub axes: Vec<Axis>,
}

/// `resonance-test` (defaults without the node).
#[derive(Clone, Debug, PartialEq)]
pub struct ResonanceTestConfig {
    /// Which sensor measures which axis.
    pub accels: Vec<ResonanceAccel>,
    /// The excitation's acceleration cap, mm/s² (decision 3: the only way
    /// above the kinematics `max-accel`, which is the default).
    pub max_accel: f64,
    /// How hard the sweep shakes: its acceleration at a frequency is this
    /// times the frequency, mm/s² per Hz, up to `max_accel`.
    pub accel_per_hz: f64,
    /// How far the axis glides back and forth under the shaking, from one
    /// turn to the other, mm (0: no glide).
    pub glide_distance: f64,
    /// The glide's acceleration at its turns, mm/s².
    pub glide_accel: f64,
    /// Sweep band, Hz: `5 <= min < max <= min(150, sample-rate / 4)`.
    pub frequency_range: (f64, f64),
    /// 800, 1600 or 3200 Hz (3200 only when no LIS2DW12 is measured).
    pub sample_rate: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct RawAccelerometer {
    name: String,
    from: Option<Ref>,
    /// `bus="<printer spi-bus>"` and where it is written.
    bus: Option<(String, Origin)>,
    origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawResonanceTest {
    accels: Vec<(String, Vec<Axis>, Origin)>,
    max_accel: Option<f64>,
    accel_per_hz: Option<f64>,
    glide_distance: Option<f64>,
    glide_accel: Option<f64>,
    range: Option<(f64, f64)>,
    rate: Option<u16>,
    origin: Origin,
    /// Where each value was written (checks after the parse report there).
    spots: kiseki_kdl::Spots,
}

pub(crate) fn accelerometer(
    ctx: &mut Ctx<'_>,
    node: &KdlNode,
    name: String,
) -> Option<RawAccelerometer> {
    let from = req(ctx, node, "from").and_then(|e| parse::reference(ctx, e));
    let bus = match prop(node, "bus") {
        Some(e) => Some((v_str(ctx, e)?, ctx.origin(e.span().offset()))),
        None => {
            ctx.err_help(
                node.span().offset(),
                format!("accelerometer `{name}` needs its SPI bus: `bus=\"<printer spi-bus>\"`"),
                Some("declare the bus it is on and name it: e.g. `spi-bus \"accel\" from=\"tool:SPI2-BUS\"` with `accelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"` (the device opens an SPI bus only when the config declares it)"),
            );
            return None;
        }
    };
    for c in children(node) {
        unknown_child(ctx, "accelerometer", c, "(none)");
    }
    Some(RawAccelerometer {
        name,
        from,
        bus,
        origin: ctx.origin(node.span().offset()),
    })
}

pub(crate) fn resonance_test(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawResonanceTest> {
    let mut r = RawResonanceTest {
        accels: Vec::new(),
        max_accel: None,
        accel_per_hz: None,
        glide_distance: None,
        glide_accel: None,
        range: None,
        rate: None,
        origin: ctx.origin(node.span().offset()),
        spots: kiseki_kdl::Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        let off = c.span().offset();
        let name = c.name().value();
        if name != "accel" && !once(ctx, &mut seen, c) {
            continue;
        }
        match name {
            "accel" => {
                shape(ctx, c, 1, &["axes"], false);
                let Some(n) = str_arg(ctx, c, 0, "the accelerometer's name") else {
                    ok = false;
                    continue;
                };
                let axes_s = c
                    .entries()
                    .iter()
                    .find(|e| e.name().is_some_and(|n| n.value() == "axes"))
                    .and_then(|e| e.value().as_string().map(str::to_string));
                let Some(axes_s) = axes_s else {
                    ctx.err(off, "`accel` needs `axes=\"x\"`, `\"y\"` or `\"x y\"`");
                    ok = false;
                    continue;
                };
                let mut axes = Vec::new();
                for w in axes_s.split_whitespace() {
                    let a = match w {
                        "x" | "X" => Axis::X,
                        "y" | "Y" => Axis::Y,
                        _ => {
                            ctx.err(
                                off,
                                format!("`axes` names `{w}`: only x and y are measured"),
                            );
                            ok = false;
                            continue;
                        }
                    };
                    if axes.contains(&a) {
                        ctx.err(off, format!("`axes` names {a} twice"));
                        ok = false;
                    } else {
                        axes.push(a);
                    }
                }
                if axes.is_empty() {
                    ctx.err(off, "`axes` is empty: name x, y or both");
                    ok = false;
                    continue;
                }
                r.accels.push((n, axes, ctx.origin(off)));
            }
            "max-accel" => match child_f64(ctx, c) {
                Some(v) if v > 0.0 && v <= RESONANCE_MAX_ACCEL_LIMIT => r.max_accel = Some(v),
                Some(v) => {
                    ctx.err(
                        off,
                        format!(
                            "`max-accel` {v} is outside 0 (exclusive)..={RESONANCE_MAX_ACCEL_LIMIT} mm/s²"
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "accel-per-hz" => match child_f64(ctx, c) {
                Some(v)
                    if (RESONANCE_ACCEL_PER_HZ_RANGE.0..=RESONANCE_ACCEL_PER_HZ_RANGE.1)
                        .contains(&v) =>
                {
                    r.accel_per_hz = Some(v)
                }
                Some(v) => {
                    ctx.err(
                        off,
                        format!(
                            "`accel-per-hz` {v} is outside {}..={} mm/s² per Hz",
                            RESONANCE_ACCEL_PER_HZ_RANGE.0, RESONANCE_ACCEL_PER_HZ_RANGE.1
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "glide-distance" | "glide-accel" => {
                let distance = name == "glide-distance";
                let refusal = if distance {
                    glide_distance_refusal
                } else {
                    glide_accel_refusal
                };
                match child_f64(ctx, c) {
                    Some(v) => {
                        if let Some(why) = refusal(v) {
                            ctx.err(off, format!("`{name}` {why}"));
                            ok = false;
                        } else if distance {
                            r.glide_distance = Some(v);
                        } else {
                            r.glide_accel = Some(v);
                        }
                    }
                    None => ok = false,
                }
            }
            "frequency-range" => {
                shape(ctx, c, 2, &[], false);
                let v: Vec<Option<f64>> = args(c).map(|e| v_finite(ctx, e)).collect();
                match v.as_slice() {
                    [Some(a), Some(b)] => r.range = Some((*a, *b)),
                    _ => {
                        ctx.err(off, "`frequency-range` takes two values, Hz: min max");
                        ok = false;
                    }
                }
            }
            "sample-rate" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "the sample rate").and_then(|e| v_int::<u16>(ctx, e)) {
                    Some(v @ (800 | 1600 | 3200)) => r.rate = Some(v),
                    Some(v) => {
                        ctx.err(
                            off,
                            format!("`sample-rate` {v}: the rates are 800, 1600 or 3200 (the LIS2DW12: 800 or 1600)"),
                        );
                        ok = false;
                    }
                    None => ok = false,
                }
            }
            _ => {
                unknown_child(ctx, "resonance-test", c, RT_CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(r)
}

/// Share of a CAN bus at `bitrate` an accelerometer stream at `rate` Hz takes
/// on average ([`CAN_FRAME_BITS`]).
pub fn can_share(rate: u16, bitrate: u32) -> f64 {
    let batches = f64::from(rate) / kiseki_proto::ACCEL_BATCH_LEN as f64;
    batches * CAN_FRAMES_PER_BATCH * CAN_FRAME_BITS / f64::from(bitrate.max(1))
}

/// Resolve the nodes against the boards and the kinematics.
#[allow(clippy::too_many_arguments)] // the resolver context, the buses and the test node
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    spi_buses: &[crate::SpiBusConfig],
    raw: Vec<RawAccelerometer>,
    raw_rt: Option<RawResonanceTest>,
    kin_max_accel: f64,
    warnings: &mut Vec<Diagnostic>,
    e: &mut Errs,
) -> (Vec<AccelerometerConfig>, ResonanceTestConfig) {
    let out = resolve_sensors(devices, find_dev, spi_buses, raw, e);
    resolve_test(devices, out, raw_rt, kin_max_accel, warnings, e)
}

/// The `accelerometer` nodes alone, against the boards (what a firmware
/// image needs: which device carries which board resource; the firmware
/// view, `crate::PrinterConfig::load_firmware`).
pub(crate) fn resolve_sensors(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    spi_buses: &[crate::SpiBusConfig],
    raw: Vec<RawAccelerometer>,
    e: &mut Errs,
) -> Vec<AccelerometerConfig> {
    let mut out: Vec<AccelerometerConfig> = Vec::new();
    for a in raw {
        let Some(o) = &a.from else { continue };
        let Some(di) = find_dev(e, o) else { continue };
        let board = &devices[di].board;
        let list: Vec<&str> = board
            .resources
            .iter()
            .filter(|x| matches!(x.kind, ResourceKind::Accelerometer(_)))
            .map(|x| x.name.as_str())
            .collect();
        let help = || {
            if list.is_empty() {
                format!("board `{}` has no accelerometer", board.id)
            } else {
                format!(
                    "{}accelerometers on this board: {}",
                    did_you_mean(&o.resource, list.iter().copied()),
                    list.join(", ")
                )
            }
        };
        let Some(res) = board.resource(&o.resource) else {
            e.at(
                &o.origin,
                format!(
                    "board `{}` has no accelerometer `{}`{}",
                    board.id,
                    o.resource,
                    board.found(&o.resource)
                ),
                Some(help()),
            );
            continue;
        };
        let ResourceKind::Accelerometer(dev) = &res.kind else {
            e.at(
                &o.origin,
                format!(
                    "`{}:{}` is {}, not an accelerometer",
                    o.device,
                    o.resource,
                    kiseki_kdl::a_kind(res.kind.node_type())
                ),
                Some(help()),
            );
            continue;
        };
        let Some(kind) = dev
            .kind
            .as_deref()
            .and_then(kiseki_proto::AccelKind::from_board_kind)
        else {
            e.at(
                &o.origin,
                format!(
                    "accelerometer `{}`: the board's chip is {}, only the ADXL345 (`adxl345`) and the LIS2DW12 (`lis2dw12`) are supported",
                    a.name,
                    dev.kind
                        .as_deref()
                        .map_or("not named (no `kind=`)".to_string(), |k| format!("`{k}`"))
                ),
                None,
            );
            continue;
        };
        let kiseki_board::model::DeviceBus::Spi { bus: board_bus, .. } = &dev.bus else {
            e.at(
                &o.origin,
                format!(
                    "accelerometer `{}`: only an accelerometer on SPI is supported",
                    a.name
                ),
                None,
            );
            continue;
        };
        // The declared bus it names (`bus=`): the board bus the sensor is
        // on, by name (the pin form is refused), on its
        // device, and not the bus of the board's SPI drivers.
        let Some((bus_name, bo)) = &a.bus else {
            continue;
        };
        let declare = format!("`spi-bus \"{bus_name}\" from=\"{}:{board_bus}\"`", o.device);
        let Some(sb) = spi_buses.iter().find(|b| b.name == *bus_name) else {
            let names: Vec<&str> = spi_buses.iter().map(|b| b.name.as_str()).collect();
            e.at(
                bo,
                format!(
                    "accelerometer `{}`: no spi-bus `{bus_name}` in the printer config{}",
                    a.name,
                    e.found(bus_name, "spi-bus")
                ),
                Some(format!(
                    "{}declare it: {declare}",
                    did_you_mean(bus_name, names.iter().copied())
                )),
            );
            continue;
        };
        if sb.device != di || sb.board_bus.as_deref() != Some(board_bus.as_str()) {
            e.at(
                bo,
                format!(
                    "accelerometer `{}`: spi-bus `{bus_name}` is not the bus the sensor is on (board spi-bus `{board_bus}` of device `{}`{})",
                    a.name,
                    o.device,
                    if sb.board_bus.is_none() && sb.device == di {
                        "; name the board bus with `from=`, not its pins"
                    } else {
                        ""
                    }
                ),
                Some(format!("declare that bus: {declare}")),
            );
            continue;
        }
        if crate::spi_bus::driver_bus(board).is_some_and(|(n, _)| n == *board_bus) {
            e.at(
                bo,
                format!(
                    "accelerometer `{}`: board spi-bus `{board_bus}` also carries board `{}`'s SPI stepper drivers; one SPI bus is not shared between the drivers and the accelerometer (bean ksk-lcxp)",
                    a.name, board.id
                ),
                None,
            );
            continue;
        }
        if let Some(prev) = out.iter().find(|p| p.device == di) {
            e.at(
                &a.origin,
                format!(
                    "accelerometer `{}`: device `{}` already has accelerometer `{}` (one per device)",
                    a.name, devices[di].name, prev.name
                ),
                None,
            );
            continue;
        }
        // Two processes would empty one sensor's FIFO.
        let node = board.spidev_node(&res.name);
        if let Some(prev) = out
            .iter()
            .find(|p| node.is_some() && devices[p.device].board.spidev_node(&p.resource) == node)
        {
            e.at(
                &a.origin,
                format!(
                    "accelerometer `{}` is the same sensor of this host as accelerometer `{}`",
                    a.name, prev.name
                ),
                None,
            );
            continue;
        }
        if out.iter().any(|p| p.name == a.name) {
            e.at(
                &a.origin,
                format!("duplicate accelerometer `{}`", a.name),
                None,
            );
            continue;
        }
        out.push(AccelerometerConfig {
            name: a.name.clone(),
            device: di,
            index: 0,
            resource: res.name.clone(),
            kind,
            bit_banged: board.bus("spi-bus", board_bus).is_some_and(|b| {
                matches!(
                    b.kind,
                    kiseki_board::model::BusKind::Spi { periph: None, .. }
                )
            }),
            origin: a.origin.clone(),
        });
    }
    out
}

/// `resonance-test` and the links' check, over the resolved sensors.
fn resolve_test(
    devices: &[crate::DeviceConfig],
    out: Vec<AccelerometerConfig>,
    raw_rt: Option<RawResonanceTest>,
    kin_max_accel: f64,
    warnings: &mut Vec<Diagnostic>,
    e: &mut Errs,
) -> (Vec<AccelerometerConfig>, ResonanceTestConfig) {
    let mut rt = ResonanceTestConfig {
        accels: Vec::new(),
        max_accel: kin_max_accel,
        accel_per_hz: RESONANCE_ACCEL_PER_HZ,
        glide_distance: RESONANCE_GLIDE_DISTANCE,
        glide_accel: RESONANCE_GLIDE_ACCEL,
        frequency_range: RESONANCE_RANGE_DEFAULT,
        sample_rate: SAMPLE_RATE_DEFAULT,
    };
    let Some(r) = raw_rt else {
        // Without the node: every accelerometer may be named per run;
        // only the defaults' link check below applies.
        check_links(devices, &out, rt.sample_rate, None, warnings, e);
        return (out, rt);
    };
    // A rate one of the chips does not have (the LIS2DW12 has no 3200 Hz),
    // or its bus is too slow for.
    if let Some(rate) = r.rate {
        for a in &out {
            let hz = match rate {
                800 => kiseki_proto::AccelRate::Hz800,
                1600 => kiseki_proto::AccelRate::Hz1600,
                _ => kiseki_proto::AccelRate::Hz3200,
            };
            if let Some(why) = a.rate_refusal(hz) {
                e.at(
                    r.spots.at(&["sample-rate"]),
                    format!(
                        "resonance-test: `sample-rate {rate}`: accelerometer `{}` {why}",
                        a.name
                    ),
                    Some("`sample-rate 1600`".into()),
                );
            }
        }
    }
    rt.sample_rate = r.rate.unwrap_or(SAMPLE_RATE_DEFAULT);
    rt.max_accel = r.max_accel.unwrap_or(kin_max_accel);
    rt.accel_per_hz = r.accel_per_hz.unwrap_or(RESONANCE_ACCEL_PER_HZ);
    rt.glide_distance = r.glide_distance.unwrap_or(RESONANCE_GLIDE_DISTANCE);
    rt.glide_accel = r.glide_accel.unwrap_or(RESONANCE_GLIDE_ACCEL);
    let top = RESONANCE_F_MAX.min(f64::from(rt.sample_rate) / 4.0);
    match r.range {
        Some((a, b)) if a >= RESONANCE_F_MIN && a < b && b <= top => rt.frequency_range = (a, b),
        Some((a, b)) => e.at(
            r.spots.at(&["frequency-range", "sample-rate"]),
            format!(
                "resonance-test: `frequency-range {a} {b}` must be {RESONANCE_F_MIN} <= min < max <= {top} Hz \
                 (at most {RESONANCE_F_MAX}, and a quarter of the sample rate {})",
                rt.sample_rate
            ),
            None,
        ),
        None => {
            rt.frequency_range = (
                RESONANCE_RANGE_DEFAULT.0,
                RESONANCE_RANGE_DEFAULT.1.min(top),
            )
        }
    }
    let mut taken: Vec<(Axis, String)> = Vec::new();
    for (n, axes, origin) in r.accels {
        let Some(i) = out.iter().position(|a| a.name == n) else {
            let names: Vec<&str> = out.iter().map(|a| a.name.as_str()).collect();
            e.at(
                &origin,
                format!("resonance-test: no accelerometer `{n}`"),
                Some(if names.is_empty() {
                    "declare it first: `accelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"` with `spi-bus \"accel\" from=\"tool:SPI2-BUS\"`".into()
                } else {
                    format!("accelerometers: {}", names.join(", "))
                }),
            );
            continue;
        };
        for a in &axes {
            if let Some((_, by)) = taken.iter().find(|(t, _)| t == a) {
                e.at(
                    &origin,
                    format!("resonance-test: axis {a} is already measured by `{by}`"),
                    None,
                );
            } else {
                taken.push((*a, n.clone()));
            }
        }
        rt.accels.push(ResonanceAccel { accel: i, axes });
    }
    // Without `sample-rate` the default's problem is the node's.
    let at = r.spots.get("sample-rate").unwrap_or(&r.origin);
    check_links(devices, &out, rt.sample_rate, Some(at), warnings, e);
    (out, rt)
}

/// Refuse a sample rate the accelerometers' CAN buses cannot carry: the
/// streams of every accelerometer on one bus (one interface) together, on
/// average, within [`MAX_CAN_SHARE`]; warn of one above
/// [`KNOWN_CAN_SHARE`].
fn check_links(
    devices: &[crate::DeviceConfig],
    accels: &[AccelerometerConfig],
    rate: u16,
    rt: Option<&Origin>,
    warnings: &mut Vec<Diagnostic>,
    e: &mut Errs,
) {
    // (interface, bit rate, accelerometers on it)
    let mut buses: Vec<(&str, u32, Vec<&AccelerometerConfig>)> = Vec::new();
    for a in accels {
        let d = &devices[a.device];
        if d.link.kind != LinkClass::Can {
            continue;
        }
        let (interface, bitrate) = match &d.link.transport {
            Transport::Can {
                interface, bitrate, ..
            } => (interface.as_str(), *bitrate),
            _ => ("", crate::DEFAULT_CAN_BITRATE),
        };
        match buses.iter_mut().find(|b| b.0 == interface) {
            Some(b) => b.2.push(a),
            None => buses.push((interface, bitrate, vec![a])),
        }
    }
    for (interface, bitrate, on) in buses {
        let one = can_share(rate, bitrate);
        let share = one * on.len() as f64;
        if share <= MAX_CAN_SHARE {
            if one > KNOWN_CAN_SHARE {
                for a in &on {
                    warnings.push(rt.unwrap_or(&a.origin).diag(
                        format!(
                            "accelerometer `{}`: {rate} Hz takes {:.0} % of device `{}`'s {} kbit/s CAN bus on average: accepted, but expected to lose samples (counted) until the CAN transmit path is measured on hardware, or to deliver them too late to be lined up with the motion (the measurement then gives no result); 1600 Hz at 1 Mbit/s is the CAN rate known to fit",
                            a.name,
                            one * 100.0,
                            devices[a.device].name,
                            bitrate / 1000
                        ),
                        Some("`resonance-test sample-rate 1600` on a 1 Mbit/s bus".into()),
                    ));
                }
            }
            continue;
        }
        let msg = match on.as_slice() {
            [a] => format!(
                "accelerometer `{}`: {rate} Hz would take {:.0} % of device `{}`'s {} kbit/s CAN bus on average (at most {:.0} %)",
                a.name,
                share * 100.0,
                devices[a.device].name,
                bitrate / 1000,
                MAX_CAN_SHARE * 100.0
            ),
            _ => format!(
                "accelerometers {} share CAN bus `{interface}`: {rate} Hz each would take {:.0} % of its {} kbit/s together on average (at most {:.0} %)",
                on.iter()
                    .map(|a| format!("`{}`", a.name))
                    .collect::<Vec<_>>()
                    .join(", "),
                share * 100.0,
                bitrate / 1000,
                MAX_CAN_SHARE * 100.0
            ),
        };
        e.at(
            rt.unwrap_or(&on[0].origin),
            msg,
            Some(
                "lower `resonance-test sample-rate` (800 or 1600; 1600 Hz at 1 Mbit/s is the CAN rate known to fit)"
                    .into(),
            ),
        );
    }
}
