// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The preview back end, for development on a computer without a
//! framebuffer: a page on loopback shows the frame, and mouse presses on
//! it are touches.
//!
//! * `GET /` the page; `GET /frame.png` the frame; `GET /seq` the number
//!   of the last frame drawn (the page polls it every 100 ms and fetches
//!   the picture when it moves).
//! * `POST /touch?kind=down|move|up&x=X&y=Y` with the header
//!   `X-Ks-Touch: 1`: a touch in display pixels. A header no web page can
//!   add to a cross-site request without a pre-flight (which is refused).
//!
//! Every request must carry `Host` equal to the bound address (or
//! `localhost` with its port) and, when it has an `Origin`, one that is
//! `http://` plus that host. A web page open in the developer's browser
//! can then neither drive the preview nor read its frame, not even by
//! DNS rebinding.
#![forbid(unsafe_code)]

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use kiseki_httpd as httpd;

use crate::backend::Backend;
use crate::frame::{ChannelOrder, Frame, PixelFormat, Rect};
#[cfg(test)]
use crate::platform::Inbox;
use crate::platform::{Input, TouchIn};

#[derive(Debug, Default)]
struct Picture {
    seq: u64,
    rgb: Vec<u8>,
    /// The PNG of `rgb`, made on the first request after a frame and
    /// shared by the requests after it.
    png: Option<Arc<Vec<u8>>>,
}

/// The back end: keeps the last frame as RGB for the page.
#[derive(Debug)]
pub struct Preview {
    size: (u32, u32),
    format: PixelFormat,
    order: ChannelOrder,
    picture: Arc<Mutex<Picture>>,
}

/// The server side of a [`Preview`].
#[derive(Debug)]
pub struct Server {
    size: (u32, u32),
    picture: Arc<Mutex<Picture>>,
}

impl Preview {
    /// A preview of `width` x `height`, drawn in `format` (as a display
    /// of that format would be).
    pub fn new(width: u32, height: u32, format: PixelFormat) -> (Preview, Server) {
        let picture = Arc::new(Mutex::new(Picture::default()));
        (
            Preview {
                size: (width, height),
                format,
                order: ChannelOrder::Rgb,
                picture: picture.clone(),
            },
            Server {
                size: (width, height),
                picture,
            },
        )
    }
}

impl Preview {
    /// Show what a display would be sent with the channels in `order`:
    /// with BGR the page's red and blue are swapped, as an RGB panel
    /// would show the framebuffer (and a BGR panel would not).
    #[must_use]
    pub fn with_order(mut self, order: ChannelOrder) -> Preview {
        self.order = order;
        self
    }
}

impl Backend for Preview {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn format(&self) -> PixelFormat {
        self.format
    }

    fn present(&mut self, frame: &Frame, _rects: &[Rect]) -> io::Result<()> {
        let mut rgb = frame.to_rgb8();
        if self.order == ChannelOrder::Bgr {
            // Red and blue have the same width in both formats, so this
            // is what the swapped framebuffer bytes read as.
            rgb.as_chunks_mut::<3>()
                .0
                .iter_mut()
                .for_each(|p| p.swap(0, 2));
        }
        if let Ok(mut p) = self.picture.lock() {
            p.seq += 1;
            p.rgb = rgb;
            p.png = None;
        }
        Ok(())
    }
}

/// Resolve `addr` and refuse anything but a loopback address: the
/// preview has no login.
pub fn loopback(addr: &str) -> io::Result<SocketAddr> {
    let all: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
    match all.first() {
        Some(a) if all.iter().all(|a| a.ip().is_loopback()) => Ok(*a),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{addr}: the preview listens on loopback only (127.0.0.1 or [::1])"),
        )),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{addr}: no address"),
        )),
    }
}

impl Server {
    /// Serve on `addr` (loopback only), handing touches to `inbox` (the
    /// touch thread, which takes the stop's and hands the rest to the
    /// screens). Returns the bound address.
    pub fn serve(self, addr: &str, inbox: Arc<dyn TouchIn>) -> io::Result<SocketAddr> {
        let at = loopback(addr)?;
        let Server { size, picture } = self;
        let bound = Arc::new(OnceLock::new());
        let seen = bound.clone();
        let got = httpd::serve(&at.to_string(), "ks-gui-preview", move |s| {
            handle(s, size, &picture, &inbox, &seen)
        })?;
        let _ = bound.set(got);
        Ok(got)
    }
}

/// Whether the request's `Host` and `Origin` are the preview's own.
fn own_origin(head: &httpd::PeekedHead, bound: SocketAddr) -> bool {
    let own = bound.to_string();
    let local = format!("localhost:{}", bound.port());
    let host_ok = |h: &str| h.eq_ignore_ascii_case(&own) || h.eq_ignore_ascii_case(&local);
    let mut hosts = head.all("host");
    let host = match (hosts.next(), hosts.next()) {
        (Some(h), None) => h,
        _ => return false,
    };
    if !host_ok(host) {
        return false;
    }
    head.all("origin")
        .all(|o| o.strip_prefix("http://").is_some_and(host_ok))
}

fn handle(
    mut s: TcpStream,
    (w, h): (u32, u32),
    picture: &Mutex<Picture>,
    inbox: &Arc<dyn TouchIn>,
    bound: &OnceLock<SocketAddr>,
) -> io::Result<()> {
    let head = httpd::PeekedHead::peek(&s, Duration::from_secs(2))?;
    httpd::consume_request(&mut s, Duration::from_secs(2));
    let req = &head.request;
    let m = req.method.as_str();
    let refuse =
        |s: &mut TcpStream, code: &str, why: &[u8]| httpd::reply(s, m, code, "text/plain", why);
    if !bound.get().is_some_and(|b| own_origin(&head, *b)) {
        return refuse(&mut s, "403 Forbidden", b"wrong Host or Origin\n");
    }
    if req.path == "/touch" {
        if m != "POST" {
            return refuse(&mut s, "405 Method Not Allowed", b"POST only\n");
        }
        if head.get("x-ks-touch") != Some("1") {
            return refuse(&mut s, "403 Forbidden", b"X-Ks-Touch: 1 needed\n");
        }
        return match touch(&req.query(), w, h) {
            Some(i) => {
                inbox.input(i);
                refuse(&mut s, "204 No Content", b"")
            }
            None => refuse(&mut s, "400 Bad Request", b"kind=down|move|up&x=&y=\n"),
        };
    }
    if httpd::refuse_non_get(&mut s, m)? {
        return Ok(());
    }
    match req.path.as_str() {
        "/" => httpd::reply(
            &mut s,
            m,
            "200 OK",
            "text/html; charset=utf-8",
            page(w, h).as_bytes(),
        ),
        "/seq" => {
            let seq = picture.lock().map(|p| p.seq).unwrap_or(0);
            httpd::reply(
                &mut s,
                m,
                "200 OK",
                "text/plain",
                seq.to_string().as_bytes(),
            )
        }
        "/frame.png" => {
            let png = picture.lock().ok().and_then(|mut p| {
                if p.rgb.len() != w as usize * h as usize * 3 {
                    return None;
                }
                if p.png.is_none() {
                    p.png = Some(Arc::new(crate::png::encode(w, h, &p.rgb, true)));
                }
                p.png.clone()
            });
            match png {
                Some(png) => httpd::reply(&mut s, m, "200 OK", "image/png", &png),
                None => refuse(&mut s, "503 Service Unavailable", b"no frame yet\n"),
            }
        }
        _ => refuse(&mut s, "404 Not Found", b"not found\n"),
    }
}

/// A touch from the query, inside the display.
fn touch(q: &httpd::Query<'_>, w: u32, h: u32) -> Option<Input> {
    let x = q.num("x")?;
    let y = q.num("y")?;
    if !(0.0..w as f64).contains(&x) || !(0.0..h as f64).contains(&y) {
        return None;
    }
    let (x, y) = (x as f32, y as f32);
    match q.raw("kind")? {
        "down" => Some(Input::Press { x, y }),
        "move" => Some(Input::Move { x, y }),
        "up" => Some(Input::Release { x, y }),
        _ => None,
    }
}

fn page(w: u32, h: u32) -> String {
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>ks-gui preview</title>
<style>body{{margin:0;background:#333;display:grid;place-items:center;min-height:100vh}}
img{{image-rendering:pixelated;cursor:crosshair;user-select:none}}</style></head>
<body><img id="f" width="{w}" height="{h}" alt="ks-gui" draggable="false">
<script>
const f = document.getElementById('f');
let seq = -1, down = false;
async function poll() {{
  try {{
    const s = +(await (await fetch('/seq')).text());
    if (s !== seq) {{ seq = s; f.src = '/frame.png?' + s; }}
  }} catch (e) {{}}
  setTimeout(poll, 100);
}}
function send(kind, e) {{
  const r = f.getBoundingClientRect();
  const x = Math.floor((e.clientX - r.left) * {w} / r.width);
  const y = Math.floor((e.clientY - r.top) * {h} / r.height);
  fetch(`/touch?kind=${{kind}}&x=${{x}}&y=${{y}}`, {{ method: 'POST', headers: {{ 'X-Ks-Touch': '1' }} }});
}}
f.addEventListener('mousedown', e => {{ e.preventDefault(); down = true; send('down', e); }});
f.addEventListener('mousemove', e => {{ if (down) send('move', e); }});
window.addEventListener('mouseup', e => {{ if (down) {{ down = false; send('up', e); }} }});
poll();
</script></body></html>
"#
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback() {
        assert!(loopback("127.0.0.1:0").is_ok());
        assert!(loopback("[::1]:0").is_ok());
        let e = loopback("0.0.0.0:8080").unwrap_err().to_string();
        assert!(e.contains("loopback only"), "{e}");
        assert!(loopback("192.168.1.2:80").is_err());
    }

    fn serve_test() -> (SocketAddr, Arc<Inbox>, Preview) {
        let clock = kiseki_time::Clock::real();
        let inbox = Inbox::new(&clock);
        let (mut pv, server) = Preview::new(8, 8, PixelFormat::Xrgb8888);
        let at = server.serve("127.0.0.1:0", inbox.clone()).unwrap();
        let fr = Frame::new(8, 8, PixelFormat::Xrgb8888);
        pv.present(&fr, &[]).unwrap();
        (at, inbox, pv)
    }

    /// One raw request; the status line of the answer.
    fn ask(at: SocketAddr, req: &str) -> String {
        use std::io::{Read, Write};
        let mut c = TcpStream::connect(at).unwrap();
        c.write_all(req.as_bytes()).unwrap();
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        String::from_utf8_lossy(&out)
            .lines()
            .next()
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn touches_only_by_post_with_the_header_from_the_own_host() {
        let (at, inbox, _pv) = serve_test();
        let q = "/touch?kind=down&x=1&y=2";
        let own = format!("Host: {at}\r\n");
        // A cross-site GET (an <img> tag) moves nothing.
        let r = ask(at, &format!("GET {q} HTTP/1.1\r\n{own}\r\n"));
        assert!(r.contains("405"), "{r}");
        // A form POST has no custom header.
        let r = ask(
            at,
            &format!("POST {q} HTTP/1.1\r\n{own}Origin: http://evil.example\r\n\r\n"),
        );
        assert!(r.contains("403"), "{r}");
        let r = ask(at, &format!("POST {q} HTTP/1.1\r\n{own}\r\n"));
        assert!(r.contains("403"), "{r}");
        // A wrong Host (DNS rebinding) or Origin, with the header.
        let h = "X-Ks-Touch: 1\r\n";
        for bad in [
            format!("Host: evil.example\r\n{h}"),
            format!("Host: evil.example:{}\r\n{h}", at.port()),
            format!("{own}Origin: http://evil.example\r\n{h}"),
            format!("{own}Origin: null\r\n{h}"),
            format!("{own}{own}{h}"),
            h.to_string(),
        ] {
            let r = ask(at, &format!("POST {q} HTTP/1.1\r\n{bad}\r\n"));
            assert!(r.contains("403"), "{bad:?}: {r}");
        }
        assert_eq!(inbox.pending_inputs(), vec![]);
        // The page's own request.
        let r = ask(
            at,
            &format!("POST {q} HTTP/1.1\r\n{own}Origin: http://{at}\r\n{h}\r\n"),
        );
        assert!(r.contains("204"), "{r}");
        let r = ask(
            at,
            &format!(
                "POST {q} HTTP/1.1\r\nHost: localhost:{}\r\n{h}\r\n",
                at.port()
            ),
        );
        assert!(r.contains("204"), "{r}");
        assert_eq!(
            inbox.pending_inputs(),
            vec![Input::Press { x: 1.0, y: 2.0 }; 2]
        );
    }

    #[test]
    fn the_frame_is_not_given_to_a_wrong_host_or_origin() {
        let (at, _inbox, _pv) = serve_test();
        let own = format!("Host: {at}\r\n");
        let r = ask(at, &format!("GET /frame.png HTTP/1.1\r\n{own}\r\n"));
        assert!(r.contains("200"), "{r}");
        for bad in [
            "Host: evil.example\r\n".to_string(),
            format!("{own}Origin: http://evil.example\r\n"),
            String::new(),
        ] {
            for path in ["/frame.png", "/seq", "/"] {
                let r = ask(at, &format!("GET {path} HTTP/1.1\r\n{bad}\r\n"));
                assert!(r.contains("403"), "{path} {bad:?}: {r}");
            }
        }
    }

    #[test]
    fn the_channel_order_reaches_the_picture() {
        let mut fr = Frame::new(1, 1, PixelFormat::Xrgb8888);
        if let crate::frame::Pixels::Xrgb8888(p) = fr.pixels_mut() {
            p[0] = crate::frame::Xrgb8888(0x00112233);
        }
        for (order, want) in [
            (ChannelOrder::Rgb, [0x11, 0x22, 0x33]),
            (ChannelOrder::Bgr, [0x33, 0x22, 0x11]),
        ] {
            let (pv, _server) = Preview::new(1, 1, PixelFormat::Xrgb8888);
            let mut pv = pv.with_order(order);
            pv.present(&fr, &[]).unwrap();
            assert_eq!(pv.picture.lock().unwrap().rgb, want);
        }
    }

    #[test]
    fn touches_from_the_query() {
        let q = httpd::Query("kind=down&x=10&y=20");
        assert_eq!(touch(&q, 800, 480), Some(Input::Press { x: 10.0, y: 20.0 }));
        let q = httpd::Query("kind=up&x=799&y=479");
        assert_eq!(
            touch(&q, 800, 480),
            Some(Input::Release { x: 799.0, y: 479.0 })
        );
        for bad in [
            "kind=down&x=800&y=0",
            "kind=tap&x=1&y=1",
            "x=1&y=1",
            "kind=up&x=-1&y=0",
        ] {
            assert_eq!(touch(&httpd::Query(bad), 800, 480), None, "{bad}");
        }
    }
}
