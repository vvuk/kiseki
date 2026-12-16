// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Records the `resonance.*` exchanges the resonance section's tests replay
// (src/lib/calibration/resonance-recorded.json) from two `--sim` daemons:
//
//   D=$(mktemp -d)   # short: the --socket path must fit a unix socket name
//   mkdir -p $D/a/gcode $D/n; printf 'G28\nG4 P600000\n' > $D/a/gcode/long.gcode
//   ks-printer serve --config configs/sim/corexy-accel-ebb36.kdl --sim --sim-pace 10 \
//       --listen 127.0.0.1:8791 --socket $D/a.sock --data $D/a &
//   ks-printer serve --config configs/sim/corexy-4z-ebb36.kdl --sim --sim-pace 10 \
//       --listen 127.0.0.1:8792 --socket $D/n.sock --data $D/n &
//   node web/scripts/record-resonance.mjs ws://127.0.0.1:8791/api/ws ws://127.0.0.1:8792/api/ws \
//       web/src/lib/calibration/resonance-recorded.json
//
// A daemon that requires an API token or its password (`--require-token`,
// or not bound to loopback) gets it from KISEKI_TOKEN, sent as
// `Authorization: Bearer` to both daemons (a password as its hash, as
// every client sends it: src/lib/credential.ts).
//
// Then stop both daemons. Every answer is the daemon's, unchanged; only
// the exchanges of interest are kept, by name.
import fs from 'node:fs';
import crypto from 'node:crypto';

const [accelUrl, noAccelUrl, out] = process.argv.slice(2);
if (!out) {
  console.error('usage: record-resonance.mjs ACCEL_WS_URL NO_ACCEL_WS_URL OUT');
  process.exit(2);
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const rec = { exchanges: {}, events: [], queue_while_measuring: null };

function connect(url) {
  return new Promise((resolve, reject) => {
    const entered = (process.env.KISEKI_TOKEN ?? '').trim();
    const token = !entered
      ? null
      : /^[0-9a-fA-F]{64}$/.test(entered)
        ? entered
        : crypto.createHash('sha256').update(`kiseki-password:${entered}`).digest('hex');
    const ws = new WebSocket(url, token ? { headers: { Authorization: `Bearer ${token}` } } : undefined);
    let id = 1;
    const pend = new Map();
    ws.onerror = () => reject(new Error(`cannot connect to ${url}`));
    ws.onmessage = (m) => {
      const v = JSON.parse(m.data);
      if (v.type === 'hello') return resolve(api);
      if (v.topic === 'event') {
        if (v.data.progress === 'resonance') rec.events.push(v.data);
        return;
      }
      if (v.topic) return;
      const p = pend.get(v.id);
      if (p) {
        pend.delete(v.id);
        p(v);
      }
    };
    const call = (method, params = {}) =>
      new Promise((res) => {
        const i = id++;
        pend.set(i, res);
        ws.send(JSON.stringify({ id: i, method, params }));
      });
    /** A named exchange, kept. */
    const keep = async (name, method, params = {}) => {
      const v = await call(method, params);
      rec.exchanges[name] = { method, params, response: v.error ? { error: v.error } : { result: v.result } };
      return v;
    };
    const api = { call, keep, close: () => ws.close() };
  });
}

const a = await connect(accelUrl);
await a.call('subscribe', { topics: ['event'] });
await a.keep('check-not-ready', 'resonance.check', { axis: 'x' });
await a.keep('last-empty', 'resonance.last');
await a.call('machine.enable');
await a.call('machine.home', { axes: ['x', 'y', 'z'] });
await a.call('gcode.run', { line: 'G1 X150 Y150 Z30 F6000' });
await a.keep('check-pass', 'resonance.check', { axis: 'x' });
await a.keep('check-narrow', 'resonance.check', { axis: 'x', f_min: 20, f_max: 70 });
await a.keep('check-refused-widen', 'resonance.check', { axis: 'x', f_min: 2 });
await a.keep('check-refused-raise', 'resonance.check', { axis: 'x', max_accel: 9000 });
await a.keep('apply-none', 'resonance.apply', { axis: 'x' });
const mx = a.keep('measure-x', 'resonance.measure', { axis: 'x', f_min: 20, f_max: 70 });
await sleep(300);
rec.queue_while_measuring = (await a.call('state.get')).result.queue;
await mx;
await a.keep('last-after-x', 'resonance.last');
await a.keep('apply-x', 'resonance.apply', { axis: 'x', shaper: 'zv' });
await a.keep('apply-x-mzv', 'resonance.apply', { axis: 'x', shaper: 'mzv' });
const my = a.keep('measure-y-stopped', 'resonance.measure', { axis: 'y', f_min: 20, f_max: 70 });
await sleep(1500); // into the sweep at --sim-pace 10
await a.keep('abort', 'machine.abort');
await my;
await a.keep('last-after-stopped', 'resonance.last');
await a.keep('apply-y-after-stopped', 'resonance.apply', { axis: 'y', shaper: 'zv' });
// A band that holds no resonance on the simulated plant: refused after the sweep.
await a.keep('measure-x-refused-after-sweep', 'resonance.measure', { axis: 'x', f_min: 44, f_max: 52 });
await a.keep('last-after-refused', 'resonance.last');
await a.keep('reconnect', 'session.reconnect');
await sleep(500);
await a.keep('last-cleared', 'resonance.last');
await a.keep('apply-cleared', 'resonance.apply', { axis: 'x', shaper: 'zv' });
// A job runs: everything is refused.
await a.call('machine.enable');
await a.call('machine.home', { axes: ['x', 'y', 'z'] });
await a.call('job.start', { file: 'long.gcode' });
await sleep(500);
await a.keep('check-during-job', 'resonance.check', { axis: 'x' });
await a.keep('measure-during-job', 'resonance.measure', { axis: 'x' });
await a.keep('apply-during-job', 'resonance.apply', { axis: 'x', shaper: 'zv' });
await a.call('job.cancel');
a.close();

const n = await connect(noAccelUrl);
await n.call('machine.enable');
await n.call('machine.home', { axes: ['x', 'y'] });
await n.keep('check-no-accel', 'resonance.check', { axis: 'x' });
n.close();

fs.writeFileSync(out, JSON.stringify(rec, null, 1) + '\n');
process.exit(0);
