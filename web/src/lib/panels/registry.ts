// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The panel types (docs/proposals/web-ui-proposal.md section 5), stage 2:
// the printing and machine panels in `printing/` (Job, Temperatures, Live
// tune, Toolhead in part A; Objects, Console, Files, Macros, Machine,
// Fans and outputs in part B); Events is the old control page's part as
// stage 1 ported it; stage 3 added the monitor's panels, the Calibration
// page as one panel, Bed mesh and Input shaper. A new type: a component taking `PanelProps`, an
// entry here, a line in `web/README.md`.
import type { Component } from "svelte";
import type { Objects, Want } from "../api/objects";
import type { Known, Size } from "./layout";
import type { PanelDef, PanelProps } from "./types";
import "./control/control.css";
import "./printing/printing.css";
import JobPanel from "./printing/JobPanel.svelte";
import TemperaturesPanel from "./printing/TemperaturesPanel.svelte";
import LiveTunePanel from "./printing/LiveTunePanel.svelte";
import ToolheadPanel from "./printing/ToolheadPanel.svelte";
import ObjectsPanel from "./printing/ObjectsPanel.svelte";
import ConsolePanel from "./printing/ConsolePanel.svelte";
import MachinePanel from "./printing/MachinePanel.svelte";
import MacrosPanel from "./printing/MacrosPanel.svelte";
import FilesPanel from "./printing/FilesPanel.svelte";

const always = () => true;
const s = (w: number, h: number): Size => ({ w, h });

function def(
  type: string,
  title: string,
  group: PanelDef["group"],
  component: Component<PanelProps>,
  basic: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  return {
    type,
    title,
    group,
    component,
    sizes: { basic, advanced: basic, min },
    hasAdvanced: false,
    defaults: {},
    want,
    available: always,
    blurb,
  };
}

/** A type with one view whose code is loaded when first shown. */
function lazyDef(
  type: string,
  title: string,
  group: PanelDef["group"],
  load: NonNullable<PanelDef["load"]>,
  basic: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  const d = def(type, title, group, null as unknown as Component<PanelProps>, basic, min, want, blurb);
  delete d.component;
  return { ...d, load };
}

/** A monitor panel type (group Diagnostics; loaded on demand; reads the
 *  telemetry feed, so no objects and no "values not live"). With
 *  `advanced`, it has an advanced view of that size. */
function mon(
  type: string,
  title: string,
  load: NonNullable<PanelDef["load"]>,
  basic: Size,
  min: Size,
  blurb: string,
  advanced?: Size,
): PanelDef {
  return {
    type,
    title,
    group: "diagnostics",
    load,
    sizes: { basic, advanced: advanced ?? basic, min },
    hasAdvanced: !!advanced,
    defaults: {},
    want: {},
    available: always,
    ownFeed: true,
    blurb,
  };
}

/** A type with both views whose code (and uPlot) is loaded on demand. */
function lazy2(
  load: NonNullable<PanelDef["load"]>,
  type: string,
  title: string,
  group: PanelDef["group"],
  basic: Size,
  advanced: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  return {
    type,
    title,
    group,
    load,
    sizes: { basic, advanced, min },
    hasAdvanced: true,
    defaults: {},
    want,
    available: always,
    blurb,
  };
}

/** A type with a basic and an advanced view. */
function def2(
  type: string,
  title: string,
  group: PanelDef["group"],
  component: Component<PanelProps>,
  basic: Size,
  advanced: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  return {
    ...def(type, title, group, component, basic, min, want, blurb),
    sizes: { basic, advanced, min },
    hasAdvanced: true,
  };
}

export const PANELS: PanelDef[] = [
  def2(
    "job",
    "Job",
    "printing",
    JobPanel,
    s(4, 5),
    s(4, 8),
    s(3, 4),
    { daemon: null, job: null, last_job: null, factors: null },
    "The job: progress, times, pause, resume, cancel; its report",
  ),
  def2(
    "temperatures",
    "Temperatures",
    "printing",
    TemperaturesPanel,
    s(5, 5),
    s(5, 9),
    s(3, 3),
    {
      daemon: null,
      "heaters.*": null,
      "sensors.*": null,
      "toolheads.*": ["heater"],
      job: ["state", "elapsed_s", "paused_s"],
      "calibration.eddy": ["session"],
    },
    "Heaters and sensors: targets, presets, all off; the chart",
  ),
  def2(
    "livetune",
    "Live tune",
    "printing",
    LiveTunePanel,
    s(3, 5),
    s(4, 10),
    s(3, 5),
    {
      daemon: null,
      job: ["state", "id"],
      gcode_offset: null,
      factors: null,
      toolhead: ["part_fan"],
      "fans.*": null,
      motion: ["velocity", "accel", "square_corner_velocity"],
      config: ["kinematics"],
      shaper: null,
    },
    "Z offset, speed, flow, part fan; pressure advance, limits",
  ),
  def2(
    "objects",
    "Objects",
    "printing",
    ObjectsPanel,
    s(3, 4),
    s(5, 6),
    s(3, 3),
    { job: null },
    "The job's labelled objects on the plate; exclude one",
  ),
  def2(
    "files",
    "Files",
    "printing",
    FilesPanel,
    s(5, 4),
    s(6, 6),
    s(3, 3),
    { daemon: null, job: ["state", "name"], files: null },
    "G-code files: print, upload (or drop), download, delete",
  ),
  def2(
    "macros",
    "Macros",
    "printing",
    MacrosPanel,
    s(3, 4),
    s(4, 6),
    s(2, 2),
    { daemon: null },
    "The config's macros as buttons by group, with a form for parameters",
  ),
  def2(
    "console",
    "Console",
    "printing",
    ConsolePanel,
    s(5, 4),
    s(6, 6),
    s(3, 3),
    { daemon: null },
    "The shared console with the events; a line to send",
  ),
  def2(
    "toolhead",
    "Toolhead",
    "machine",
    ToolheadPanel,
    s(4, 4),
    s(5, 8),
    s(3, 4),
    {
      daemon: null,
      toolhead: null,
      machine: ["motor_position", "mesh_correction"],
      config: ["axes"],
      "heaters.*": ["temp"],
      "fans.*": ["duty"],
    },
    "Position, jog, home, extrude; motors, endstops",
  ),
  def2(
    "machine",
    "Machine",
    "machine",
    MachinePanel,
    s(4, 4),
    s(6, 8),
    s(3, 4),
    {
      daemon: null,
      config: ["ok", "file", "errors"],
      machine: ["state", "reason", "release_in_s", "fault_released", "idle_release_in_s", "age_s"],
      toolhead: ["homed"],
      "devices.*": null,
      "steppers.*": null,
    },
    "Devices, links, homed axes; recover, reconnect, reload; daemon and clocks",
  ),
  {
    // Not on a shipped tab: loaded when first shown (K-852).
    ...lazyDef(
      "fans",
      "Fans and outputs",
      "machine",
      () => import("./printing/FansPanel.svelte"),
      s(3, 4),
      s(3, 3),
      { daemon: null, "fans.*": null, "leds.*": null },
      "Every fan (a slider, or its rule), LEDs shown",
    ),
    probe: { "fans.*": ["rule"], "leds.*": ["kind"] },
    available: (o: Objects) =>
      o.members("fans").length > 0 || o.members("leds").length > 0,
  },
  lazyDef(
    "events",
    "Events",
    "diagnostics",
    () => import("./control/EventsPanel.svelte"),
    s(5, 5),
    s(3, 2),
    {},
    "The daemon's event log",
  ),
  // The monitor's panels (stage 3): the telemetry feed, not the objects;
  // loaded on demand with the monitor's code.
  mon(
    "monitor-controls",
    "Monitor controls",
    () => import("../monitor/panels/ControlsPanel.svelte"),
    s(12, 2),
    s(4, 2),
    "The feed, the job it reports; window, pause, zoom, devices for the tab",
    s(12, 3),
  ),
  mon(
    "monitor-health",
    "Health strip",
    () => import("../monitor/panels/HealthPanel.svelte"),
    s(12, 2),
    s(3, 2),
    "Queued motion, speed, heaters, links at a glance",
  ),
  mon(
    "monitor-queue",
    "Queue health",
    () => import("../monitor/panels/QueuePanel.svelte"),
    s(8, 4),
    s(4, 3),
    "Motion queued per device against the guarantee",
  ),
  mon(
    "monitor-trace",
    "Toolhead trace",
    () => import("../monitor/panels/TracePanel.svelte"),
    s(4, 4),
    s(3, 3),
    "The XY path of the last 30 s, coloured by speed",
  ),
  mon(
    "monitor-segments",
    "Segment queues",
    () => import("../monitor/panels/SegmentsPanel.svelte"),
    s(6, 3),
    s(3, 2),
    "Each motor's segment queue fill over time",
  ),
  mon(
    "monitor-motors",
    "Motors",
    () => import("../monitor/panels/MotorsPanel.svelte"),
    s(6, 3),
    s(3, 3),
    "Step rate per motor",
  ),
  mon(
    "monitor-motion",
    "Motion",
    () => import("../monitor/panels/MotionPanel.svelte"),
    s(12, 3),
    s(4, 3),
    "Speed, segments per second and link use, planned ahead, merging",
  ),
  mon(
    "monitor-thermal",
    "Thermal",
    () => import("../monitor/panels/ThermalPanel.svelte"),
    s(12, 3),
    s(4, 3),
    "Temperatures and targets, heater duty, fans (telemetry)",
  ),
  mon(
    "monitor-loadcell",
    "Load cell",
    () => import("../monitor/panels/LoadCellPanel.svelte"),
    s(12, 3),
    s(4, 3),
    "Load-cell readings while a cell streams: raw counts, force from the tare",
  ),
  mon(
    "monitor-links",
    "Links and clocks",
    () => import("../monitor/panels/LinksPanel.svelte"),
    s(12, 4),
    s(4, 3),
    "Throughput, clock round trip and uncertainty, drops per device",
    s(12, 4),
  ),
  mon(
    "monitor-events",
    "Telemetry events",
    () => import("../monitor/panels/EventsPanel.svelte"),
    s(6, 3),
    s(3, 2),
    "The stream's events; select one to zoom to it",
  ),
  mon(
    "monitor-hostcost",
    "Host cost",
    () => import("../monitor/panels/HostCostPanel.svelte"),
    s(6, 3),
    s(3, 3),
    "The telemetry tap's lock time per snapshot",
  ),
  lazy2(
    () => import("./calibration/BedMeshPanel.svelte"),
    "bedmesh",
    "Bed mesh",
    "calibration",
    s(6, 5),
    s(8, 9),
    s(3, 4),
    {
      daemon: ["summary", "queue_running"],
      mesh: null,
      toolhead: ["homed"],
      machine: ["state", "mesh_correction"],
      capabilities: ["bed_mesh", "z_tilt"],
    },
    "The bed mesh as a height map: range, highest, lowest; measure, level Z",
  ),
  lazy2(
    () => import("./calibration/ShaperPanel.svelte"),
    "shaper",
    "Input shaper",
    "calibration",
    s(6, 6),
    s(6, 9),
    s(4, 4),
    { shaper: null, daemon: ["queue_running"], capabilities: ["resonance_x", "resonance_y"] },
    "The input shaper in force per axis; the last resonance measurement with its plot",
  ),
  // The guided calibration page, one panel that fills the Calibrate tab.
  {
    type: "calibration",
    title: "Calibration",
    group: "calibration",
    load: () => import("../calibration/CalibrationPanel.svelte"),
    sizes: { basic: s(12, 8), advanced: s(12, 8), min: s(6, 5) },
    hasAdvanced: false,
    defaults: {},
    // What `busy` reads: an open eddy probe session, a resonance
    // measurement in the queue.
    want: { daemon: ["queue_running"], "calibration.eddy": ["session"] },
    available: always,
    busy: (o: Objects) =>
      o.get<{ session?: unknown }>("calibration.eddy")?.session != null
        ? "an eddy probe calibration is open in it"
        : o.get<{ queue_running?: string | null }>("daemon")?.queue_running === "resonance.measure"
          ? "a resonance measurement is running in it"
          : null,
    blurb: "The guided procedures: eddy probe, resonance (best alone on a tab)",
  },
];

// The Camera (stage 5): its own chunk; several allowed; no objects.
PANELS.push({
  type: "camera",
  title: "Camera",
  group: "machine",
  load: () => import("./camera/CameraPanel.svelte"),
  sizes: { basic: s(4, 4), advanced: s(4, 4), min: s(2, 2) },
  hasAdvanced: false,
  defaults: {},
  want: {},
  available: always,
  ownFeed: true,
  blurb: "A camera's stream or snapshot from an address you give",
});

/** Heights on a phone (`PanelDef.phone`; K-859): what fills its box gets
 *  a body high enough to read (a chart about 200 px, a stack of them
 *  more); logs and lists are capped and scroll inside; the rest is as
 *  high as its content. */
export const PHONE: Record<string, NonNullable<PanelDef["phone"]>> = {
  console: { fill: 440 },
  files: { cap: 480 },
  macros: { cap: 480 },
  events: { cap: 420 },
  objects: { fill: 320 },
  "monitor-queue": { fill: 260 },
  "monitor-trace": { fill: 340 },
  "monitor-segments": { cap: 320 },
  "monitor-motors": { fill: 240 },
  "monitor-motion": { fill: 720 },
  "monitor-thermal": { fill: 560 },
  "monitor-loadcell": { fill: 560 },
  "monitor-links": { fill: 640 },
  "monitor-events": { cap: 420 },
  "monitor-hostcost": { fill: 240 },
  bedmesh: { fill: 420 },
  camera: { fill: 260 },
};
for (const p of PANELS) if (PHONE[p.type]) p.phone = PHONE[p.type];

const BY_TYPE = new Map(PANELS.map((p) => [p.type, p]));

export function panelDef(type: string): PanelDef | null {
  return BY_TYPE.get(type) ?? null;
}

/** What the layout document's validation needs. */
export const known: Known = (type) => {
  const d = BY_TYPE.get(type);
  return d
    ? {
        min: d.sizes.min,
        advanced: d.hasAdvanced ? d.sizes.advanced : undefined,
      }
    : null;
};
