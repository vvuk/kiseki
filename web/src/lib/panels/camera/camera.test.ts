// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Camera panel's rules: addresses, kinds, options, the export.
import { describe, expect, it, vi } from 'vitest';
import { CAMERA_DEFAULTS, cameraOptions, cameraUrl, cookieReach, kindOf, loadRule, mixedContent, probeCamera, snapshotUrl, stripCameraSecrets, stripSecretsText, stripCredentials, transformOf, URL_MAX } from './camera';
import { defaultLayout, type PanelPlace } from '../layout';

const BASE = 'http://printer.local:8795/#/dashboard';
const u = (s: string) => {
  const r = cameraUrl(s, BASE);
  if (!r.ok) throw new Error(r.why);
  return r.url;
};

describe('cameraUrl', () => {
  it('takes http and https, absolute or relative to the page', () => {
    expect(u('http://10.0.0.5:8080/?action=stream').href).toBe('http://10.0.0.5:8080/?action=stream');
    expect(u('  https://cam.example/snap.jpg ').protocol).toBe('https:');
    expect(u('/webcam/?action=stream').href).toBe('http://printer.local:8795/webcam/?action=stream');
  });
  it('refuses every other scheme, an empty or over-long text', () => {
    for (const bad of ['javascript:alert(1)', 'JaVaScRiPt:alert(1)', 'data:image/png;base64,AAAA', 'file:///etc/passwd', 'blob:http://x/1', 'ftp://cam/x', 'ws://cam/x']) {
      const r = cameraUrl(bad, BASE);
      expect(r.ok, bad).toBe(false);
    }
    expect(cameraUrl('', BASE).ok).toBe(false);
    expect(cameraUrl('   ', BASE).ok).toBe(false);
    expect(cameraUrl(`http://a/${'x'.repeat(URL_MAX)}`, BASE).ok).toBe(false);
    expect(cameraUrl('http://[::1', BASE).ok).toBe(false);
  });
});

describe('kindOf', () => {
  it('auto: a video by its ending, a still by its ending or snapshot, else a stream', () => {
    expect(kindOf(u('http://c/clip.mp4'), 'auto')).toBe('video');
    expect(kindOf(u('http://c/a.WEBM'), 'auto')).toBe('video');
    expect(kindOf(u('http://c/snap.jpg'), 'auto')).toBe('snapshot');
    expect(kindOf(u('http://c/?action=snapshot'), 'auto')).toBe('snapshot');
    expect(kindOf(u('http://c/?action=stream'), 'auto')).toBe('stream');
    expect(kindOf(u('http://c/clip.mp4'), 'stream')).toBe('stream');
    expect(kindOf(u('http://c/?action=stream'), 'snapshot')).toBe('snapshot');
  });
});

describe('cameraOptions', () => {
  it('reads defaults for absent or broken values, bounds numbers', () => {
    expect(cameraOptions({})).toEqual(CAMERA_DEFAULTS);
    expect(cameraOptions(null)).toEqual(CAMERA_DEFAULTS);
    const o = cameraOptions({ url: 5, kind: 'hls', refresh_s: 0, rotate: 45, flip_h: 'yes', fit: 'stretch', label: 'Bed\ncam'.padEnd(80, 'x'), stall_s: 1e9 });
    expect(o.url).toBe('');
    expect(o.kind).toBe('auto');
    expect(o.refresh_s).toBe(0.5);
    expect(o.rotate).toBe(0);
    expect(o.flip_h).toBe(false);
    expect(o.fit).toBe('contain');
    expect(o.label).toHaveLength(40);
    expect(o.label.includes('\n')).toBe(false);
    expect(o.stall_s).toBe(120);
    expect(cameraOptions({ refresh_s: NaN }).refresh_s).toBe(2);
    expect(cameraOptions({ rotate: 270, flip_v: true, fit: 'cover', kind: 'video' })).toMatchObject({ rotate: 270, flip_v: true, fit: 'cover', kind: 'video' });
  });
});

describe('secrets and the page', () => {
  it('strips a user name and password, nothing else', () => {
    expect(stripCredentials('http://admin:pw@10.0.0.5:8080/?action=stream')).toBe('http://10.0.0.5:8080/?action=stream');
    expect(stripCredentials('http://admin@10.0.0.5/')).toBe('http://10.0.0.5/');
    expect(stripCredentials('http://10.0.0.5/?user=a&pass=b')).toBe('http://10.0.0.5/?user=a&pass=b');
    expect(stripCredentials('/webcam/')).toBe('/webcam/');
  });
  it('an export keeps every camera panel but its credentials, and every other panel as is', () => {
    const doc = defaultLayout();
    const cam = (id: string, url: string): PanelPlace => ({ id, type: 'camera', x: 0, y: 20, w: 4, h: 4, view: 'basic', options: { url, label: 'Bed' } });
    doc.tabs[0].panels.push(cam('c1', 'http://u:p@cam/s'), cam('c2', 'http://cam/t'));
    const before = JSON.stringify(doc);
    const r = stripCameraSecrets(doc);
    expect(r.stripped).toBe(1);
    const cams = r.doc.tabs[0].panels.filter((p) => p.type === 'camera');
    expect(cams.map((p) => p.options.url)).toEqual(['http://cam/s', 'http://cam/t']);
    expect(cams[0].options.label).toBe('Bed');
    expect(JSON.stringify(doc)).toBe(before);
    expect(r.doc.tabs[0].panels.filter((p) => p.type !== 'camera')).toEqual(doc.tabs[0].panels.filter((p) => p.type !== 'camera'));
  });
  it('an export drops the cookie choice', () => {
    const doc = defaultLayout();
    doc.tabs[0].panels.push({ id: 'c3', type: 'camera', x: 0, y: 20, w: 4, h: 4, view: 'basic', options: { url: 'http://printer.local:8080/s', allow_cookie: true } });
    const r = stripCameraSecrets(doc);
    expect(r.stripped).toBe(1);
    const cam = r.doc.tabs[0].panels.find((p) => p.id === 'c3')!;
    expect(cam.options).toEqual({ url: 'http://printer.local:8080/s' });
    // The layout no longer carries the choice: an old document's is not read.
    expect('allow_cookie' in cameraOptions({ allow_cookie: true })).toBe(false);
    expect('allow_cookie' in CAMERA_DEFAULTS).toBe(false);
  });
  it('the stored text exported as it is (unreadable or newer) loses credentials and choices', () => {
    const newer = JSON.stringify({ v: 9, tabs: [{ id: 'a', panels: [{ id: 'c', type: 'camera', options: { url: 'http://u:pw@cam.local:8080/s', allow_cookie: true } }] }], other: ['http://x:y@h/'] });
    const out = stripSecretsText(newer);
    expect(out).not.toMatch(/pw|allow_cookie|x:y/);
    expect(JSON.parse(out).tabs[0].panels[0].options.url).toBe('http://cam.local:8080/s');
    expect(JSON.parse(out).v).toBe(9);
    // Not JSON at all: the address pattern only.
    expect(stripSecretsText('{"url": "http://u:pw@cam/s", broken')).toBe('{"url": "http://cam/s", broken');
  });
  it('no address loads with cookies by default: anonymous, or ask on the page origin', () => {
    const page = new URL(BASE);
    expect(cookieReach(u('http://10.0.0.5:8080/'), page)).toBe('other-host');
    expect(cookieReach(u('http://cam.local/'), page)).toBe('other-host');
    expect(cookieReach(u('http://PRINTER.local:8080/'), page)).toBe('same-host');
    expect(cookieReach(u('https://printer.local:8795/'), page)).toBe('same-host');
    expect(cookieReach(u('/webcam/?action=stream'), page)).toBe('same-origin');
    // A login is needed (or not known yet): never a plain load by default,
    // not even another host (it may redirect to the printer's host).
    expect(loadRule(u('http://10.0.0.5:8080/'), page, true, false)).toBe('anonymous');
    expect(loadRule(u('http://10.0.0.5:8080/'), page, null, false)).toBe('anonymous');
    expect(loadRule(u('http://10.0.0.5:8080/'), page, true, true)).toBe('plain');
    expect(loadRule(u('http://printer.local:8080/'), page, true, false)).toBe('anonymous');
    expect(loadRule(u('http://printer.local:8080/'), page, null, false)).toBe('anonymous');
    expect(loadRule(u('/webcam/'), page, true, false)).toBe('ask');
    // The user's choice, or no login at all: plain.
    expect(loadRule(u('http://printer.local:8080/'), page, true, true)).toBe('plain');
    expect(loadRule(u('/webcam/'), page, true, true)).toBe('plain');
    expect(loadRule(u('/webcam/'), page, false, false)).toBe('plain');
  });
  it('the probe asks without cookies or referrer and tells an answer from none', async () => {
    const f = vi.fn<typeof fetch>().mockResolvedValueOnce(new Response(null)).mockRejectedValueOnce(new TypeError('failed'));
    expect(await probeCamera('http://printer.local:8080/s', f)).toBe('answers');
    expect(f.mock.calls[0][1]).toMatchObject({ mode: 'no-cors', credentials: 'omit', referrerPolicy: 'no-referrer' });
    expect(await probeCamera('http://printer.local:8080/s', f)).toBe('unreachable');
  });
  it('mixed content: an http camera on an https page only', () => {
    expect(mixedContent(u('http://c/'), 'https:')).toBe(true);
    expect(mixedContent(u('https://c/'), 'https:')).toBe(false);
    expect(mixedContent(u('http://c/'), 'http:')).toBe(false);
  });
  it('a snapshot address defeats the cache and keeps its own query', () => {
    expect(snapshotUrl(u('http://c/?action=snapshot'), 3)).toBe('http://c/?action=snapshot&_ks=3');
    expect(snapshotUrl(u('http://c/s.jpg?_ks=1'), 4)).toBe('http://c/s.jpg?_ks=4');
  });
  it('turns and mirrors', () => {
    expect(transformOf({ rotate: 0, flip_h: false, flip_v: false })).toBe('');
    expect(transformOf({ rotate: 90, flip_h: true, flip_v: false })).toBe('rotate(90deg) scale(-1, 1)');
    expect(transformOf({ rotate: 180, flip_h: false, flip_v: true })).toBe('rotate(180deg) scale(1, -1)');
  });
});
