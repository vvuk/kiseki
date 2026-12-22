// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `neopixel`: an addressable LED chain (WS2812B / SK6812 type) on a
//! board `neopixel` pin. Colours, colour order and the brightness cap are
//! the host's; the device clocks out the bytes it is given
//! (`docs/thermal.md` "Addressable LEDs").

use crate::{Errs, Origin, Ref, parse};
use kiseki_board::model::ResourceKind;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const CHILDREN: &str = "count, color-order, max-brightness, default";

/// LEDs per chain the config accepts at most. The device's frame buffer
/// (reported at connect, `kiseki_proto::LedInfo::max_bytes`) is the real
/// limit and is checked at bring-up; this only catches a typo early.
pub const MAX_NEOPIXEL_COUNT: u16 = 1024;

/// Order in which an LED takes its colour bytes on the data line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorOrder {
    /// Green, red, blue (WS2812B, SK6812 RGB).
    Grb,
    /// Red, green, blue.
    Rgb,
    /// Green, red, blue, white (SK6812RGBW).
    Grbw,
    /// Red, green, blue, white.
    Rgbw,
}

impl ColorOrder {
    /// Bytes per LED.
    pub fn bytes(self) -> usize {
        match self {
            Self::Grb | Self::Rgb => 3,
            Self::Grbw | Self::Rgbw => 4,
        }
    }

    /// The LED has a white channel.
    pub fn has_white(self) -> bool {
        self.bytes() == 4
    }

    /// Indices into `[r, g, b, w]` in wire order.
    pub fn wire(self) -> &'static [usize] {
        match self {
            Self::Grb => &[1, 0, 2],
            Self::Rgb => &[0, 1, 2],
            Self::Grbw => &[1, 0, 2, 3],
            Self::Rgbw => &[0, 1, 2, 3],
        }
    }

    /// Config spelling.
    pub fn name(self) -> &'static str {
        match self {
            Self::Grb => "GRB",
            Self::Rgb => "RGB",
            Self::Grbw => "GRBW",
            Self::Rgbw => "RGBW",
        }
    }
}

/// A resolved `neopixel`.
#[derive(Clone, Debug)]
pub struct NeopixelConfig {
    /// Name.
    pub name: String,
    /// Device index in the config.
    pub device: usize,
    /// Chain index on the device (the board's timer-driven `neopixel`s in
    /// file order).
    pub chain: u8,
    /// Board resource name.
    pub resource: String,
    /// LEDs in the chain.
    pub count: u16,
    /// Colour byte order.
    pub order: ColorOrder,
    /// Every channel is scaled by this before it is sent, 0..1.
    pub max_brightness: f64,
    /// Colour of every LED at connect, `[r, g, b, w]` 0..1 (w 0 without a
    /// white channel).
    pub default: [f64; 4],
    /// The device's firmware drives the chain. Not on an RP2040 with a CAN
    /// link, whose PIO block for the LEDs is the CAN controller: the chain
    /// stays dark there.
    pub driven: bool,
    /// Where.
    pub origin: Origin,
}

impl NeopixelConfig {
    /// The loader's warning for a chain that stays dark.
    pub(crate) fn dark_warning(&self, device: &str) -> Option<Diagnostic> {
        (!self.driven).then(|| {
            self.origin.diag(
                format!(
                    "neopixel `{}` stays dark: device `{device}` is an RP2040 on a CAN link, whose firmware has no LED driver",
                    self.name
                ),
                Some("the PIO block that would drive the LEDs is the CAN controller; use the USB link for the LEDs".into()),
            )
        })
    }

    /// Frame bytes.
    pub fn frame_bytes(&self) -> usize {
        usize::from(self.count) * self.order.bytes()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RawNeopixel {
    name: String,
    output: Option<Ref>,
    count: Option<u16>,
    order: ColorOrder,
    max_brightness: f64,
    default: [f64; 4],
    default_white: bool,
    origin: Origin,
}

pub(crate) fn neopixel(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawNeopixel> {
    let output = req(ctx, node, "output").and_then(|e| parse::reference(ctx, e));
    let mut n = RawNeopixel {
        name,
        output,
        count: None,
        order: ColorOrder::Grb,
        max_brightness: 1.0,
        default: [0.0; 4],
        default_white: false,
        origin: ctx.origin(node.span().offset()),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let off = c.span().offset();
        match c.name().value() {
            "count" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "the number of LEDs").and_then(|e| v_int::<u16>(ctx, e)) {
                    Some(v) if (1..=MAX_NEOPIXEL_COUNT).contains(&v) => n.count = Some(v),
                    Some(v) => {
                        ctx.err(
                            off,
                            format!("`count` {v} is outside 1..={MAX_NEOPIXEL_COUNT}"),
                        );
                        ok = false;
                    }
                    None => ok = false,
                }
            }
            "color-order" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "the colour order").and_then(|e| {
                    v_enum(
                        ctx,
                        e,
                        &[
                            ("GRB", ColorOrder::Grb),
                            ("RGB", ColorOrder::Rgb),
                            ("GRBW", ColorOrder::Grbw),
                            ("RGBW", ColorOrder::Rgbw),
                        ],
                    )
                }) {
                    Some(o) => n.order = o,
                    None => ok = false,
                }
            }
            "max-brightness" => match child_f64(ctx, c) {
                Some(v) if v > 0.0 && v <= 1.0 => n.max_brightness = v,
                Some(v) => {
                    ctx.err(
                        off,
                        format!(
                            "`max-brightness` {v} is outside 0 (exclusive)..=1; 0 would keep the chain dark for good"
                        ),
                    );
                    ok = false;
                }
                None => ok = false,
            },
            "default" => {
                shape(ctx, c, 4, &[], false);
                let vals: Vec<Option<f64>> = args(c).map(|e| v_finite(ctx, e)).collect();
                if !(3..=4).contains(&vals.len()) {
                    ctx.err(
                        off,
                        "`default` takes three or four values 0..1: red green blue [white]",
                    );
                    ok = false;
                    continue;
                }
                for (i, v) in vals.iter().enumerate() {
                    match v {
                        Some(v) if (0.0..=1.0).contains(v) => n.default[i] = *v,
                        Some(v) => {
                            ctx.err(off, format!("`default` value {v} is outside 0..=1"));
                            ok = false;
                        }
                        None => ok = false,
                    }
                }
                n.default_white = vals.len() == 4;
            }
            _ => {
                unknown_child(ctx, "neopixel", c, CHILDREN);
                ok = false;
            }
        }
    }
    if n.count.is_none() && ok {
        missing(ctx, node, "count");
        ok = false;
    }
    ok.then_some(n)
}

/// Resolve `neopixel` nodes against the boards.
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    led_names: &[&str],
    raw: Vec<RawNeopixel>,
    e: &mut Errs,
) -> Vec<NeopixelConfig> {
    let mut out: Vec<NeopixelConfig> = Vec::new();
    for n in raw {
        let (Some(o), Some(count)) = (&n.output, n.count) else {
            continue;
        };
        if led_names.contains(&n.name.as_str()) {
            e.at(
                &n.origin,
                format!("neopixel `{}`: an `led` has the same name", n.name),
                Some("`SET_LED LED=` names both kinds: give each a name of its own".into()),
            );
            continue;
        }
        if n.default_white && !n.order.has_white() {
            e.at(
                &n.origin,
                format!(
                    "neopixel `{}`: `default` has a white value, but color-order {} has no white channel",
                    n.name,
                    n.order.name()
                ),
                Some("use GRBW or RGBW for RGBW LEDs (SK6812RGBW), or give three values".into()),
            );
            continue;
        }
        let Some(di) = find_dev(e, o) else { continue };
        let board = &devices[di].board;
        let pixels: Vec<&str> = board
            .resources
            .iter()
            .filter(|x| matches!(x.kind, ResourceKind::Neopixel { .. }))
            .map(|x| x.name.as_str())
            .collect();
        let Some(res) = board.resource(&o.resource) else {
            e.at(
                &o.origin,
                format!(
                    "board `{}` has no neopixel `{}`{}",
                    board.id,
                    o.resource,
                    board.found(&o.resource)
                ),
                Some(if pixels.is_empty() {
                    format!("board `{}` has no neopixel pin", board.id)
                } else {
                    format!(
                        "{}neopixels on this board: {}",
                        did_you_mean(&o.resource, pixels.iter().copied()),
                        pixels.join(", ")
                    )
                }),
            );
            continue;
        };
        let ResourceKind::Neopixel { pin, timer } = &res.kind else {
            e.at(
                &o.origin,
                format!(
                    "`{}:{}` is {}, not a neopixel",
                    o.device,
                    o.resource,
                    kiseki_kdl::a_kind(res.kind.node_type())
                ),
                Some(format!("neopixels on this board: {}", pixels.join(", "))),
            );
            continue;
        };
        // An RP2040 drives the line from PIO on any GPIO: no `timer=`.
        let pio = board.mcu.chip.eq_ignore_ascii_case("RP2040");
        if timer.is_none() && !pio {
            e.at(
                &o.origin,
                format!(
                    "`{}:{}`: the board file gives this neopixel pin no `timer=`, so the firmware does not drive it",
                    o.device, o.resource
                ),
                Some("docs/board-definition.md \"neopixel\": name the pin's timer output in the board file".into()),
            );
            continue;
        }
        // Chain index: the board's driven neopixels (timer-driven; every
        // one on an RP2040) in file order.
        let chain = board
            .resources
            .iter()
            .filter(|x| {
                matches!(x.kind, ResourceKind::Neopixel { timer: Some(_), .. })
                    || (pio && matches!(x.kind, ResourceKind::Neopixel { .. }))
            })
            .position(|x| x.name == res.name)
            .and_then(|i| u8::try_from(i).ok())
            .unwrap_or(u8::MAX);
        if let Some(prev) = out
            .iter()
            .find(|p| p.device == di && p.resource == res.name)
        {
            e.at(
                &n.origin,
                format!(
                    "neopixel `{}`: `{}:{}` is already neopixel `{}`",
                    n.name, o.device, o.resource, prev.name
                ),
                None,
            );
            continue;
        }
        claim(
            e,
            &n.origin,
            di,
            pin.as_str(),
            format!("neopixel `{}`", n.name),
        );
        let mut default = n.default;
        if !n.order.has_white() {
            default[3] = 0.0;
        }
        out.push(NeopixelConfig {
            name: n.name.clone(),
            device: di,
            chain,
            resource: res.name.clone(),
            count,
            order: n.order,
            max_brightness: n.max_brightness,
            default,
            driven: !(pio && devices[di].link.kind == crate::LinkClass::Can),
            origin: n.origin.clone(),
        });
    }
    out
}
