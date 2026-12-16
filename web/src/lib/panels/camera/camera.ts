// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Camera panel's rules (stage 5): the address the user gives, what
// kind of picture it is, the options, and what an exported layout keeps.
// The daemon serves no camera (proposal section 9): the browser loads the
// address itself, without a referrer, and without cookies
// (`crossorigin="anonymous"`) unless the user chose a plain load of this
// address in this browser (`loadRule`, `choice.svelte.ts`).

import { CONTROL_CHARS } from '../layout';

export type CameraKind = 'auto' | 'stream' | 'snapshot' | 'video';
export type CameraFit = 'contain' | 'cover';

export interface CameraOptions {
  url: string;
  kind: CameraKind;
  /** Seconds between snapshots. */
  refresh_s: number;
  rotate: 0 | 90 | 180 | 270;
  flip_h: boolean;
  flip_v: boolean;
  fit: CameraFit;
  label: string;
  /** No new frame for this long: "stalled". */
  stall_s: number;
}

export const CAMERA_DEFAULTS: CameraOptions = {
  url: '',
  kind: 'auto',
  refresh_s: 2,
  rotate: 0,
  flip_h: false,
  flip_v: false,
  fit: 'contain',
  label: '',
  stall_s: 10,
};

export const URL_MAX = 2048;
export const LABEL_MAX = 40;
export const REFRESH_MIN = 0.5;
export const REFRESH_MAX = 60;
export const STALL_MIN = 3;
export const STALL_MAX = 120;
/** The longest wait between snapshot tries after failures (s). */
export const RETRY_MAX_S = 30;

const num = (v: unknown, lo: number, hi: number, d: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : d);

/** The options as stored (any JSON) read with the defaults: an unknown
 *  or out-of-range value reads as the default or the nearest bound;
 *  nothing throws. */
export function cameraOptions(o: Record<string, unknown> | null | undefined): CameraOptions {
  const v = o ?? {};
  const pick = <T extends string>(x: unknown, all: readonly T[], d: T): T => (all.includes(x as T) ? (x as T) : d);
  return {
    url: typeof v.url === 'string' ? v.url.trim().slice(0, URL_MAX) : '',
    kind: pick(v.kind, ['auto', 'stream', 'snapshot', 'video'] as const, 'auto'),
    refresh_s: num(v.refresh_s, REFRESH_MIN, REFRESH_MAX, CAMERA_DEFAULTS.refresh_s),
    rotate: ([0, 90, 180, 270] as const).find((r) => r === v.rotate) ?? 0,
    flip_h: v.flip_h === true,
    flip_v: v.flip_v === true,
    fit: pick(v.fit, ['contain', 'cover'] as const, 'contain'),
    label: typeof v.label === 'string' ? v.label.replace(CONTROL_CHARS, '').trim().slice(0, LABEL_MAX) : '',
    stall_s: num(v.stall_s, STALL_MIN, STALL_MAX, CAMERA_DEFAULTS.stall_s),
  };
}

/** The address read against the page's: only `http:` and `https:` (no
 *  `javascript:`, `data:`, `blob:`, `file:`), at most URL_MAX characters.
 *  A relative address (`/webcam/?action=stream`) is the page's host. */
export function cameraUrl(raw: string, base: string): { ok: true; url: URL } | { ok: false; why: string } {
  const t = raw.trim();
  if (!t) return { ok: false, why: 'No camera address yet.' };
  if (t.length > URL_MAX) return { ok: false, why: `The address is longer than ${URL_MAX} characters.` };
  let u: URL;
  try {
    u = new URL(t, base);
  } catch {
    return { ok: false, why: 'Not an address (e.g. http://192.168.1.20:8080/?action=stream).' };
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') return { ok: false, why: `Only http: and https: addresses are shown, not ${u.protocol}` };
  return { ok: true, url: u };
}

/** What the address shows: the kind chosen, or for `auto` a video file by
 *  its ending, a still image by its ending or a `snapshot` in it, else a
 *  stream (MJPEG). */
export function kindOf(url: URL, kind: CameraKind): Exclude<CameraKind, 'auto'> {
  if (kind !== 'auto') return kind;
  const p = url.pathname.toLowerCase();
  if (/\.(mp4|webm|ogv|ogg|mov)$/.test(p)) return 'video';
  if (/\.(jpe?g|png|webp|gif)$/.test(p) || /snapshot/.test(p + url.search.toLowerCase())) return 'snapshot';
  return 'stream';
}

/** A snapshot address that defeats the cache: the address with `_ks=n`
 *  added (or replaced). */
export function snapshotUrl(url: URL, n: number): string {
  const u = new URL(url.href);
  u.searchParams.set('_ks', String(n));
  return u.href;
}

export const hasCredentials = (u: URL): boolean => u.username !== '' || u.password !== '';

/** An http camera on an https page: the browser refuses it (mixed
 *  content). */
export const mixedContent = (u: URL, pageProtocol: string): boolean => pageProtocol === 'https:' && u.protocol === 'http:';

/** The address without a user name or password in it (for a layout
 *  export): unchanged when it has none or does not parse. */
export function stripCredentials(raw: string): string {
  let u: URL;
  try {
    u = new URL(raw.trim());
  } catch {
    return raw;
  }
  if (!hasCredentials(u)) return raw;
  u.username = '';
  u.password = '';
  return u.href;
}

/** Where the printer's login cookie could go. The daemon's cookie
 *  (`kiseki_token_<port>`, set by `POST /api/login`) is `HttpOnly;
 *  SameSite=Strict; Path=/`, without `Domain` or `Secure`: a host-only
 *  cookie, so a browser attaches it to any request to the page's exact
 *  host name, on any port and either scheme, that the page itself starts
 *  (Strict: same site; a port is not part of a site). That includes a
 *  request that gets there through a redirect: a plain <img> of a camera
 *  on another host that answers with a redirect to the printer's host
 *  sends the cookie on that hop (Chromium does; the redirect does not
 *  make the hop cross-site for a subresource).
 *  - `other-host`: another host name: a plain load sends the cookie only
 *    if the camera redirects to the printer's host, which a page cannot
 *    find out beforehand (below).
 *  - `same-host`: the page's host on another port or scheme: a plain
 *    load sends the cookie.
 *  - `same-origin`: the page's own origin (a path behind the same
 *    server): the browser sends the cookie with every request there,
 *    `crossorigin` or not. */
export type CookieReach = 'other-host' | 'same-host' | 'same-origin';

export function cookieReach(url: URL, page: URL): CookieReach {
  if (url.hostname.toLowerCase() !== page.hostname.toLowerCase()) return 'other-host';
  return url.origin === page.origin ? 'same-origin' : 'same-host';
}

/** How the picture is loaded.
 *  - `anonymous`: `crossorigin="anonymous"`, the default for any address
 *    not on the page's own origin: the browser sends no cookie, also not
 *    after a redirect (the request was cross-origin once, so it stays
 *    without credentials even when redirected back to the page's host);
 *    the camera must answer with CORS. On a failure the panel asks why
 *    (`probeCamera`) and, when the camera answers without CORS, offers
 *    the plain load as the user's choice. A page cannot learn whether a
 *    camera without CORS redirects: `fetch` with `redirect: 'manual'`
 *    refuses `no-cors` and, in `cors` mode, fails on the missing header
 *    before the redirect is seen; so no plain load is made without that
 *    choice.
 *  - `ask`: the page's own origin: nothing is loaded until the user
 *    chooses (the cookie would go with any load).
 *  - `plain`: no `crossorigin`: the user chose it for this address in
 *    this browser (`choice.svelte.ts`), or the daemon asks for no login
 *    (`login === false`: no cookie to keep from the camera).
 *  `login` is whether the daemon asks for a login (`/api/auth`'s
 *  `required`; null before its first answer counts as required). */
export type LoadRule = 'plain' | 'anonymous' | 'ask';

export function loadRule(url: URL, page: URL, login: boolean | null, plainChosen: boolean): LoadRule {
  if (login === false || plainChosen) return 'plain';
  return cookieReach(url, page) === 'same-origin' ? 'ask' : 'anonymous';
}

/** Why an `anonymous` load failed, asked without the cookie: a `no-cors`
 *  request with `credentials: 'omit'` resolves when the camera answers at
 *  all (its body unread), and fails when it cannot be reached. Given up
 *  after `ms`. */
export async function probeCamera(href: string, fetchFn: typeof fetch = fetch, ms = 8000): Promise<'answers' | 'unreachable'> {
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), ms);
  try {
    await fetchFn(href, { mode: 'no-cors', credentials: 'omit', cache: 'no-store', referrerPolicy: 'no-referrer', signal: ctl.signal });
    return 'answers';
  } catch {
    return 'unreachable';
  } finally {
    clearTimeout(t);
    // A stream never ends: stop reading it once it answered.
    ctl.abort();
  }
}

/** A layout document's text for export with every Camera panel's address
 *  stripped of its user name and password (the export may be shared;
 *  the camera's own password is not the layout's) and its cookie choice
 *  dropped (a choice made for this printer's host, not the receiver's).
 *  Counts the panels changed. */
export function stripCameraSecrets<T extends { tabs: { panels: { type: string; options: Record<string, unknown> }[] }[] }>(doc: T): { doc: T; stripped: number } {
  let stripped = 0;
  const tabs = doc.tabs.map((t) => ({
    ...t,
    panels: t.panels.map((p) => {
      if (p.type !== 'camera' || !p.options) return p;
      const raw = p.options.url;
      const url = typeof raw === 'string' ? stripCredentials(raw) : raw;
      // `allow_cookie`: the cookie choice of earlier builds, kept in the
      // layout then (now in this browser only, and ignored if found).
      if (url === raw && !('allow_cookie' in p.options)) return p;
      stripped++;
      const rest = { ...p.options };
      delete rest.allow_cookie;
      return { ...p, options: { ...rest, ...(url === undefined ? {} : { url }) } };
    }),
  }));
  return { doc: { ...doc, tabs }, stripped };
}

/** The picture's CSS transform for the rotation and flips. */
export function transformOf(o: Pick<CameraOptions, 'rotate' | 'flip_h' | 'flip_v'>): string {
  const parts = [];
  if (o.rotate) parts.push(`rotate(${o.rotate}deg)`);
  if (o.flip_h || o.flip_v) parts.push(`scale(${o.flip_h ? -1 : 1}, ${o.flip_v ? -1 : 1})`);
  return parts.join(' ');
}

/** The layout text stored in this browser exported as it is (unreadable
 *  or newer than this page): every `http(s)://user:password@` in it
 *  loses its user name and password, and a readable one its cookie
 *  choices (`stripCameraSecrets` on whatever object says `type:
 *  "camera"`). Unreadable JSON is changed by the address pattern only. */
export function stripSecretsText(text: string): string {
  const walk = (v: unknown): unknown => {
    if (Array.isArray(v)) return v.map(walk);
    if (!v || typeof v !== 'object') return typeof v === 'string' ? stripCredentials(v) : v;
    const o = Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x)]));
    if (o.type === 'camera' && o.options && typeof o.options === 'object') delete (o.options as Record<string, unknown>).allow_cookie;
    return o;
  };
  try {
    const was = JSON.parse(text);
    const now = walk(was);
    // Nothing to strip: the text exactly as stored.
    return JSON.stringify(now) === JSON.stringify(was) ? text : JSON.stringify(now, null, 2);
  } catch {
    return text.replace(/(https?:\/\/)[^\s/?#@"'<>]*@/gi, '$1');
  }
}
