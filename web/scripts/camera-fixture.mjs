// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A camera for the browser checks of the Camera panel (stage 5): no
// dependencies, frames drawn here as PNG (a moving bar and the frame
// number in blocks). With CORS (`Access-Control-Allow-Origin: *`) unless
// the path starts with /nocors.
//   /stream          multipart/x-mixed-replace (an MJPEG-style stream), 5 fps
//   /snapshot.png    one frame, a new one each request
//   /stall/snapshot.png  frames for the first 3 requests, then none (hangs)
//   /nocors/stream, /nocors/snapshot.png   the same without a CORS header
//   /redir?to=URL, /nocors/redir?to=URL   a 302 to URL (a camera that
//                    redirects, e.g. to the printer's own host)
//   /flaky/snapshot.png  a snapshot that answers 500 while /_flaky?down=1
//                    (until /_flaky?down=0): a camera that drops out
//   /_log            the requests so far (JSON: path, cookie names, whether
//                    an Authorization or Referer header came); /_log?clear
//                    empties it and starts the stalling snapshot over
// It listens on 127.0.0.1 and on ::1, so a browser reaches it both as
// `127.0.0.1:PORT` and as `localhost:PORT`. The browser checks serve the
// page as `http://localhost:<daemon port>`: the camera as
// `localhost:PORT` is then the printer's own host (another port: the
// login cookie would go there), as `127.0.0.1:PORT` another host (a
// host-only cookie never does). That stands in for "a camera elsewhere
// on the network".
//   node scripts/camera-fixture.mjs [PORT]   (default 8899)
import { createServer } from 'node:http';
import { deflateSync } from 'node:zlib';

const port = Number(process.argv[2] ?? 8899);
const W = 160;
const H = 90;

const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
const crc = (b) => {
  let c = 0xffffffff;
  for (const x of b) c = crcTable[(c ^ x) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
};
const chunk = (type, data) => {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type), data]);
  const c = Buffer.alloc(4);
  c.writeUInt32BE(crc(td));
  return Buffer.concat([len, td, c]);
};

/** Frame n: a dark ground, a bar that moves, n's bits as blocks. */
function frame(n) {
  const raw = Buffer.alloc((W * 3 + 1) * H);
  for (let y = 0; y < H; y++) {
    const row = y * (W * 3 + 1);
    raw[row] = 0;
    for (let x = 0; x < W; x++) {
      const bar = Math.abs(x - ((n * 6) % W)) < 6;
      const bit = y > 70 && y < 84 && x < 16 * 10 && (n >> Math.floor(x / 16)) & 1;
      const [r, g, b] = bar ? [255, 154, 77] : bit ? [106, 165, 255] : [20 + (y >> 2), 26, 33];
      raw.set([r, g, b], row + 1 + x * 3);
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0);
  ihdr.writeUInt32BE(H, 4);
  ihdr.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

let n = 0;
let stallCount = 0;
let flakyDown = false;
const log = [];
const handler = (req, res) => {
  const path = (req.url ?? '/').split('?')[0];
  const cors = path.startsWith('/nocors') ? {} : { 'Access-Control-Allow-Origin': '*' };
  if (path === '/_log') {
    if ((req.url ?? '').includes('clear')) {
      log.length = 0;
      stallCount = 0;
    }
    res.writeHead(200, { 'Content-Type': 'application/json', 'Access-Control-Allow-Origin': '*', 'Cache-Control': 'no-store' });
    res.end(JSON.stringify(log));
    return;
  }
  if (path === '/_flaky') {
    flakyDown = (req.url ?? '').includes('down=1');
    res.writeHead(200, { 'Content-Type': 'text/plain', 'Access-Control-Allow-Origin': '*', 'Cache-Control': 'no-store' });
    res.end(flakyDown ? 'down' : 'up');
    return;
  }
  const cookies = (req.headers.cookie ?? '').split(';').map((c) => c.trim().split('=')[0]).filter(Boolean);
  log.push({ path, host: req.headers.host ?? '', cookies, authorization: !!req.headers.authorization, referer: !!req.headers.referer, at: Date.now() });
  if (log.length > 5000) log.splice(0, 1000);
  // A camera never needs the page's cookies: say when one came.
  if (cookies.length) console.log(`cookie received on ${path}: ${cookies.join(', ')}`);
  if (req.headers.referer) console.log(`referer received on ${path}`);
  if (path.endsWith('/stream')) {
    res.writeHead(200, { ...cors, 'Content-Type': 'multipart/x-mixed-replace; boundary=kframe', 'Cache-Control': 'no-store' });
    const send = () => {
      const f = frame(n++);
      res.write(`--kframe\r\nContent-Type: image/png\r\nContent-Length: ${f.length}\r\n\r\n`);
      res.write(f);
      res.write('\r\n');
    };
    send();
    const t = setInterval(send, 200);
    req.on('close', () => clearInterval(t));
    return;
  }
  if (path.endsWith('/redir')) {
    const to = new URL(req.url ?? '/', 'http://x').searchParams.get('to') ?? '/';
    res.writeHead(302, { ...cors, Location: to, 'Cache-Control': 'no-store' });
    res.end();
    return;
  }
  if (path === '/flaky/snapshot.png' && flakyDown) {
    res.writeHead(500, { ...cors, 'Cache-Control': 'no-store' });
    res.end('down');
    return;
  }
  if (path === '/stall/snapshot.png') {
    if (++stallCount > 3) return; // hangs: no answer
  }
  if (path.endsWith('/snapshot.png')) {
    const f = frame(n++);
    res.writeHead(200, { ...cors, 'Content-Type': 'image/png', 'Content-Length': f.length, 'Cache-Control': 'no-store' });
    res.end(f);
    return;
  }
  res.writeHead(404, cors);
  res.end('not found');
};
createServer(handler).listen(port, '127.0.0.1', () => console.log(`camera fixture on http://127.0.0.1:${port}/`));
createServer(handler)
  .on('error', (e) => console.log(`no ::1 (${e.code}): localhost:${port} only where it is 127.0.0.1`))
  .listen(port, '::1', () => console.log(`camera fixture on http://[::1]:${port}/`));
