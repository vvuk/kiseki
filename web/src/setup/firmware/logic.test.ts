// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { DaemonFirmwareApi, IMAGES_PATH, REQUEST_PATH } from './api';
import { bitRate, commonSteps, flashBase, heaterStep, httpProblem, imageTag, importLine, methodGuide, optionLine, Poller, runsTag, shellWord, shortHash, toolLine, zips } from './logic';
import { mockStatus } from './mock';
import type { FwDevice } from './types';

const st = mockStatus();
const main = st.devices[0];
const eddy = st.devices[1];

describe('device tags', () => {
  it('names what the device runs against what the config needs', () => {
    expect(runsTag(eddy, st)).toMatchObject({ text: 'matches', tone: 'ok' });
    const other = runsTag(main, st);
    expect(other).toMatchObject({ text: 'other build', tone: 'warn' });
    expect(other.title).toContain('refused');
    expect(other.title).toContain('other firmware options');
    // With a session up, the file changed since it came up.
    expect(runsTag(main, { ...st, session: true }).title).toContain('apply the config');
    expect(runsTag({ ...main, matches: null, running: null }, st)).toMatchObject({ text: 'not known', tone: '' });
    expect(runsTag({ ...main, simulated: true }, st).text).toBe('simulated');
    expect(runsTag({ ...main, simulated: true, chip: 'linux' }, st).text).toBe('host process');
    expect(runsTag(eddy, { ...st, sim: true }).title).toContain('simulated device');
  });

  it('tells an allowed mismatch from a config changed since it was applied', () => {
    const allowed = runsTag({ ...main, mismatch_allowed: true, why: null }, { ...st, session: true });
    expect(allowed).toMatchObject({ text: 'other build', tone: 'warn' });
    expect(allowed.title).toContain('--allow-firmware-mismatch');
    expect(allowed.title).toContain('Applying the config changes nothing');
    expect(allowed.title).not.toContain('apply the config, or');
  });

  it('shows a saved image, and its absence only in a package', () => {
    expect(imageTag(main, st)).toMatchObject({ text: 'saved', tone: 'ok' });
    const none: FwDevice = { ...main, saved_image: false, saved_path: null };
    expect(imageTag(none, st)?.text).toBe('not saved');
    expect(imageTag(none, { package: false, deploy: null })).toBeNull();
    expect(imageTag({ ...main, simulated: true }, st)).toBeNull();
  });

  it('shortens hashes and leaves board and link out of the options', () => {
    expect(shortHash('3f2a5c0417ce0e91')).toBe('3f2a…0e91');
    expect(shortHash(null)).toBe('');
    expect(optionLine(main)).toBe('log on');
  });

  it('says what this computer has', () => {
    expect(toolLine(st)).toBe('ks-fw beside the daemon · no Rust toolchain on this computer');
    expect(toolLine({ ...st, fw_tool_from: 'option', toolchain: true })).toBe('ks-fw from --fw-tool (/opt/kiseki/bin/ks-fw) · a Rust toolchain on this computer');
    expect(toolLine({ ...st, fw_tool: null })).toContain('--fw-tool');
  });
});

describe('flashing by hand', () => {
  it('builds the command as the daemon reads its config', () => {
    // A release package: the daemon's data directory, where the saved
    // images the page shows are.
    expect(flashBase(st, main)).toBe('KISEKI_DATA=/home/you/.local/share/kiseki ks-fw flash --config /home/you/.config/kiseki/printer.kdl --device main');
    expect(flashBase({ ...st, data_dir: '/srv/kiseki data' }, main)).toBe("KISEKI_DATA='/srv/kiseki data' ks-fw flash --config /home/you/.config/kiseki/printer.kdl --device main");
    expect(flashBase({ ...st, data_dir: null }, main)).toBe('ks-fw flash --config /home/you/.config/kiseki/printer.kdl --device main');
    // A checkout keeps no saved images: no data directory.
    const co = { ...st, package: false, config_path: '/tmp/my printer/printer.kdl', board_dirs: ['configs/boards'], include_dirs: ['configs'] };
    expect(flashBase(co, main)).toBe("cargo fw flash --config '/tmp/my printer/printer.kdl' --board-dir configs/boards --include-dir configs --device main");
    expect(shellWord("it's")).toBe(`'it'\\''s'`);
  });

  it("names a deploy's own ks-fw and image", () => {
    const deploy = '/home/p/kiseki-dev/x';
    const s = { ...st, package: false, deploy, fw_tool: `${deploy}/bin/ks-fw`, fw_tool_from: 'deploy' };
    const d = { ...main, saved_image: false, deployed_image: `${deploy}/fw/p-main.elf` };
    expect(flashBase(s, d)).toBe(`${deploy}/bin/ks-fw flash --config /home/you/.config/kiseki/printer.kdl --device main --elf ${deploy}/fw/p-main.elf`);
    expect(flashBase(s, { ...d, deployed_image: null })).toContain('--elf <image.elf>');
    expect(imageTag(d, s)).toMatchObject({ text: 'deployed', tone: 'ok' });
    expect(imageTag({ ...d, deployed_image: null }, s)?.text).toBe('not found');
    expect(toolLine(s)).toContain('prebuilt images only');
    // No firmware source: no build request, no import.
    expect([zips(s), zips(st), zips({ ...st, fw_tool: null }), zips(null)]).toEqual([false, true, false, false]);
  });

  it('gives each method the chapter commands', () => {
    const base = flashBase(st, main);
    const usb = methodGuide(st, main, main.methods[0]);
    expect(usb).toMatchObject({ title: 'Katapult over USB', auto: true, command: base, doc: 'user/05-flashing.md#katapult-over-usb' });
    expect(usb.more[0].command).toBe(`${base} --port /dev/serial/by-id/usb-katapult_<...> --yes`);
    const probe = methodGuide(st, main, main.methods[1]);
    expect(probe).toMatchObject({ title: 'Debug probe', auto: false, command: `${base} --flash-method probe-rs` });
    // Only a probe (bootloader none on an STM32): ks-fw chooses it itself.
    expect(methodGuide(st, main, { id: 'probe-rs', auto: true }).command).toBe(base);
    const can = methodGuide(st, { ...main, can_interface: 'can0', can_bitrate: 1000000 }, { id: 'katapult-can', auto: true });
    expect(can.needs[0]).toContain('(1 Mbit/s)');
    expect(can.needs[0]).toContain('sudo ip link set can0 up type can bitrate 1000000');
    expect(can.more[0].command).toBe(`${base} --katapult-uuid <uuid> --yes`);
    const uart = methodGuide(st, main, { id: 'katapult-uart', auto: true });
    expect(uart).toMatchObject({ title: 'Katapult over a UART', command: base });
    expect(uart.more[0].command).toBe(`${base} --port <path> --yes`);
    const rom = methodGuide(st, eddy, eddy.methods[0]);
    expect(rom).toMatchObject({ title: 'RP2040 ROM bootloader', command: flashBase(st, eddy) });
    expect(methodGuide(st, eddy, eddy.methods[1]).command).toBe(`${flashBase(st, eddy)} --uf2-dir /media/you/RPI-RP2`);
    expect(commonSteps(st, main, main.methods[0])[2].command).toBe(`${base} --dry-run`);
    expect(commonSteps(st, main, main.methods[0])[1].text).toContain('stop the daemon');
  });

  it("uses the config's CAN interface and bit rate", () => {
    const d = { ...main, link: 'can', can_interface: 'can1', can_bitrate: 500000 };
    const n = methodGuide(st, d, { id: 'katapult-can', auto: true }).needs[0];
    expect(n).toContain('(500 kbit/s)');
    expect(n).toContain('sudo ip link set can1 up type can bitrate 500000');
    expect(n).not.toContain('can0');
    expect(n).not.toContain('1000000');
    // Not known: no made-up values.
    const u = methodGuide(st, main, { id: 'katapult-can', auto: true }).needs[0];
    expect(u).not.toMatch(/can0|1000000|sudo/);
    expect(bitRate(250000)).toBe('250 kbit/s');
    expect(bitRate(1000000)).toBe('1 Mbit/s');
    expect(bitRate(83333)).toBe('83333 bit/s');
  });

  it('says per method what happens to the heaters', () => {
    // A debug probe leaves a heater on: turn it off first.
    const probe = commonSteps(st, main, { id: 'probe-rs' })[0].text;
    expect(probe).toContain('stays on');
    expect(probe).toContain('off first');
    expect(probe).not.toContain('turns its heaters off');
    for (const id of ['katapult-usb', 'katapult-can', 'katapult-uart', 'rp2040-rom']) {
      expect(heaterStep({ id })).toBe('The board resets into its bootloader, which turns its heaters off.');
    }
    expect(heaterStep({ id: 'uf2-copy' })).toContain('BOOTSEL');
    expect(heaterStep({ id: 'uf2-copy' })).not.toContain('stays on');
  });
});

describe('import and HTTP outcomes', () => {
  it('counts stored and refused images', () => {
    const t = { exit: 0, stderr: '' };
    expect(importLine({ stored: ['a'], refused: [], tool: t })).toBe('1 of 1 image stored.');
    expect(importLine({ stored: ['a'], refused: [{ stem: 'b', reason: 'x' }], tool: t })).toBe('1 of 2 images stored, 1 refused.');
    expect(importLine({ stored: [], refused: [], tool: t })).toBe('ks-fw stored no image.');
  });

  it("reads the daemon's error bodies", () => {
    expect(httpProblem(404, 'Not Found', '{"code":"unavailable","message":"no ks-fw"}')).toBe('no ks-fw (unavailable)');
    expect(httpProblem(400, 'Bad Request', '{"code":"bad-request","message":"refused","tool":{"exit":1,"stderr":""}}')).toBe('refused (bad-request)');
    expect(httpProblem(502, 'Bad Gateway', '<html>')).toBe('502 Bad Gateway');
  });

  it('downloads and uploads over HTTP with the session cookie', async () => {
    const calls: { url: string; init?: RequestInit }[] = [];
    const answers: Response[] = [
      new Response('zip', { status: 200 }),
      new Response('{"code":"unavailable","message":"no ks-fw"}', { status: 404, statusText: 'Not Found' }),
      new Response('{"stored":["a"],"refused":[{"stem":"b","reason":"r"}],"tool":{"exit":1,"stderr":""}}', { status: 422 }),
      new Response('{"code":"bad-request","message":"ks-fw import refused the upload: not a zip"}', { status: 400, statusText: 'Bad Request' }),
    ];
    const api = new DaemonFirmwareApi({ call: () => Promise.reject(new Error('unused')) } as never, (url, init) => {
      calls.push({ url, init });
      return Promise.resolve(answers.shift()!);
    });
    expect(await (await api.request()).text()).toBe('zip');
    await expect(api.request()).rejects.toThrow('no ks-fw (unavailable)');
    const r = await api.upload(new Blob(['x']));
    expect(r.refused[0].stem).toBe('b');
    await expect(api.upload(new Blob(['x']))).rejects.toThrow('not a zip');
    expect(calls.map((c) => [c.url, c.init?.method ?? 'GET', c.init?.credentials])).toEqual([
      [REQUEST_PATH, 'GET', 'same-origin'],
      [REQUEST_PATH, 'GET', 'same-origin'],
      [IMAGES_PATH, 'PUT', 'same-origin'],
      [IMAGES_PATH, 'PUT', 'same-origin'],
    ]);
  });

  it('asks the daemon for setup.firmware.status', async () => {
    const seen: string[] = [];
    const api = new DaemonFirmwareApi({
      call: ((m: string) => {
        seen.push(m);
        return Promise.resolve(mockStatus());
      }) as never,
    });
    expect((await api.status()).devices).toHaveLength(2);
    expect(seen).toEqual(['setup.firmware.status']);
  });
});

describe('the status poll', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  /** A run that ends when `end()` is called. */
  function runs() {
    const ends: (() => void)[] = [];
    let calls = 0;
    const run = () => {
      calls++;
      return new Promise<void>((r) => ends.push(r));
    };
    const end = async () => {
      ends.shift()?.();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    };
    return { run, end, calls: () => calls };
  }

  it('runs one call at a time and the next 5 s after the last answer', async () => {
    vi.useFakeTimers();
    const r = runs();
    const p = new Poller(r.run, 5000, () => true);
    p.kick();
    expect(r.calls()).toBe(1);
    // A slow answer: no second call while the first is out.
    await vi.advanceTimersByTimeAsync(12000);
    expect(r.calls()).toBe(1);
    await r.end();
    await vi.advanceTimersByTimeAsync(4999);
    expect(r.calls()).toBe(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(r.calls()).toBe(2);
    // A kick during a call runs once more after it, not alongside.
    p.kick();
    p.kick();
    expect(r.calls()).toBe(2);
    await r.end();
    expect(r.calls()).toBe(3);
    p.stop();
    await r.end();
    await vi.advanceTimersByTimeAsync(20000);
    expect(r.calls()).toBe(3);
  });

  it('stops while hidden or disconnected and runs at once when back', async () => {
    vi.useFakeTimers();
    const r = runs();
    let active = true;
    const p = new Poller(r.run, 5000, () => active);
    p.kick();
    await r.end();
    // Hidden before the next call is due: no call, and none later.
    active = false;
    await vi.advanceTimersByTimeAsync(60000);
    expect(r.calls()).toBe(1);
    p.kick();
    expect(r.calls()).toBe(1);
    // Shown again: at once.
    active = true;
    p.kick();
    expect(r.calls()).toBe(2);
    // A call that ends while hidden schedules nothing.
    active = false;
    await r.end();
    await vi.advanceTimersByTimeAsync(60000);
    expect(r.calls()).toBe(2);
    p.stop();
  });
});
