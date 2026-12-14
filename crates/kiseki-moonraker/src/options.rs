// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-moonraker`'s options, and who is allowed to talk to it. Pure:
//! arguments in, an [`Options`] (or a message) out.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// The usage text (`--help`).
pub const USAGE: &str = "\
ks-moonraker [OPTIONS]: a Moonraker-compatible API in front of ks-printer

  --listen ADDR:PORT        serve here (default 127.0.0.1:7125)
  --socket PATH             the daemon's Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock)
  --daemon-http ADDR:PORT   the daemon's TCP port, for uploads (default 127.0.0.1:8780)
  --daemon-token-file PATH  a file holding one API token of the daemon
  --trusted CIDR            a client address or range allowed to use the API
                            (repeatable; at least one is required to listen
                            on anything but loopback)
  --cors ORIGIN             a browser origin allowed to use the API (repeatable)
  --static DIR              serve a front-end build (Fluidd, Mainsail) from DIR
  --data DIR                the shim's own data directory (default
                            $XDG_DATA_HOME/kiseki-moonraker/<printer>)
  --help, --version

Everything the printer does is done by the daemon; this program only
translates. It has no authentication of its own in this stage: a request
from outside the trusted ranges is answered 401.
";

/// Where the shim listens by default.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7125";

/// An address or a range of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    /// The network address.
    pub addr: IpAddr,
    /// How many leading bits must match.
    pub bits: u8,
}

impl Cidr {
    /// Parse `10.0.0.0/8`, `::1/128` or a plain address (the whole
    /// address must match).
    pub fn parse(text: &str) -> Result<Cidr, String> {
        let (host, bits) = match text.split_once('/') {
            Some((h, b)) => (
                h,
                Some(
                    b.parse::<u8>()
                        .map_err(|_| format!("{text}: the prefix length is not a number"))?,
                ),
            ),
            None => (text, None),
        };
        let addr: IpAddr = host
            .parse()
            .map_err(|_| format!("{text}: not an IP address"))?;
        let full = if addr.is_ipv4() { 32 } else { 128 };
        let bits = bits.unwrap_or(full);
        if bits > full {
            return Err(format!("{text}: at most /{full} for this kind of address"));
        }
        Ok(Cidr { addr, bits })
    }

    /// Is `ip` inside?
    pub fn contains(&self, ip: IpAddr) -> bool {
        // An IPv4-mapped IPv6 address (`::ffff:10.0.0.1`, what a
        // dual-stack listener reports) counts as its IPv4 address.
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
            v4 => v4,
        };
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => prefix_eq(&net.octets(), &ip.octets(), self.bits),
            (IpAddr::V6(net), IpAddr::V6(ip)) => prefix_eq(&net.octets(), &ip.octets(), self.bits),
            _ => false,
        }
    }
}

/// Do `a` and `b` agree on their first `bits` bits?
fn prefix_eq(a: &[u8], b: &[u8], bits: u8) -> bool {
    let whole = (bits / 8) as usize;
    if a.get(..whole) != b.get(..whole) {
        return false;
    }
    let rest = bits % 8;
    if rest == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - rest);
    match (a.get(whole), b.get(whole)) {
        (Some(x), Some(y)) => x & mask == y & mask,
        _ => true,
    }
}

/// What `ks-moonraker` was told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Where to serve.
    pub listen: String,
    /// The daemon's Unix socket.
    pub socket: Option<PathBuf>,
    /// The daemon's TCP address (uploads go through its HTTP port).
    pub daemon_http: String,
    /// A file holding one API token of the daemon.
    pub daemon_token_file: Option<PathBuf>,
    /// Client addresses allowed (loopback is always allowed).
    pub trusted: Vec<Cidr>,
    /// Browser origins allowed.
    pub cors: Vec<String>,
    /// A front-end build to serve.
    pub static_dir: Option<PathBuf>,
    /// The shim's data directory, when it was given.
    pub data: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            listen: DEFAULT_LISTEN.into(),
            socket: kiseki_api::default_socket(),
            daemon_http: kiseki_api::DEFAULT_ADDR.into(),
            daemon_token_file: None,
            trusted: Vec::new(),
            cors: Vec::new(),
            static_dir: None,
            data: None,
        }
    }
}

/// What `parse` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// Run with these.
    Run(Box<Options>),
    /// Print this and exit 0.
    Print(String),
}

impl Options {
    /// Parse the arguments (without the program name).
    pub fn parse(args: &[String]) -> Result<Parsed, String> {
        let mut o = Options::default();
        let mut it = args.iter();
        let need = |v: Option<&String>, what: &str| -> Result<String, String> {
            v.cloned().ok_or_else(|| format!("{what} needs a value"))
        };
        while let Some(a) = it.next() {
            match a.as_str() {
                "--help" | "-h" => return Ok(Parsed::Print(USAGE.into())),
                "--version" | "-V" => {
                    return Ok(Parsed::Print(format!("{}\n", crate::version())));
                }
                "--listen" => o.listen = need(it.next(), "--listen")?,
                "--socket" => o.socket = Some(PathBuf::from(need(it.next(), "--socket")?)),
                "--daemon-http" => o.daemon_http = need(it.next(), "--daemon-http")?,
                "--daemon-token-file" => {
                    o.daemon_token_file =
                        Some(PathBuf::from(need(it.next(), "--daemon-token-file")?));
                }
                "--trusted" => o.trusted.push(Cidr::parse(&need(it.next(), "--trusted")?)?),
                "--cors" => o.cors.push(need(it.next(), "--cors")?),
                "--static" => o.static_dir = Some(PathBuf::from(need(it.next(), "--static")?)),
                "--data" => o.data = Some(PathBuf::from(need(it.next(), "--data")?)),
                other => {
                    return Err(format!("unknown option {other} (--help for the options)"));
                }
            }
        }
        o.check()?;
        Ok(Parsed::Run(Box::new(o)))
    }

    /// Refusals that do not depend on anything outside the options.
    fn check(&self) -> Result<(), String> {
        let addr: SocketAddr = self
            .listen
            .parse()
            .map_err(|_| format!("--listen {}: not ADDR:PORT", self.listen))?;
        if !addr.ip().is_loopback() && self.trusted.is_empty() {
            return Err(format!(
                "--listen {} is not loopback: name at least one --trusted CIDR, \
                 or the printer would answer anyone who can reach this port",
                self.listen
            ));
        }
        if self.socket.is_none() {
            return Err(format!(
                "{}: pass --socket PATH",
                kiseki_api::NO_DEFAULT_SOCKET
            ));
        }
        Ok(())
    }

    /// May a client at `ip` use the API? Loopback always may; anything
    /// else must be in a `--trusted` range.
    pub fn allows(&self, ip: IpAddr) -> bool {
        let mapped = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
            v4 => v4,
        };
        mapped.is_loopback() || self.trusted.iter().any(|c| c.contains(ip))
    }

    /// Is `origin` allowed to be a browser page's origin? Without
    /// `--cors` only requests without an `Origin` (a program, not a page)
    /// are served.
    ///
    /// A `*.suffix` entry matches the origin's **host**, and the dot is
    /// required: `*.example.com` allows `https://a.example.com` and
    /// `https://example.com`, never `https://notexample.com`.
    pub fn allows_origin(&self, origin: Option<&str>) -> bool {
        let Some(origin) = origin else { return true };
        let host = origin_host(origin);
        self.cors.iter().any(|allowed| {
            allowed == "*"
                || allowed.eq_ignore_ascii_case(origin)
                || allowed.strip_prefix("*.").is_some_and(|suffix| {
                    let suffix = suffix.to_ascii_lowercase();
                    host == suffix || host.ends_with(&format!(".{suffix}"))
                })
        })
    }

    /// May a browser page with this `Origin` use the API? A page the
    /// shim served itself (`--static`) always may, whatever `--cors`
    /// says; any other page must be in the `--cors` list. `own` is
    /// [`own_origins`] of the address **this connection** arrived on.
    pub fn allows_page(&self, origin: Option<&str>, own: &[String]) -> bool {
        match origin {
            // Not a browser (a program sends no `Origin`).
            None => true,
            Some(o) => is_own_origin(o, own) || self.allows_origin(Some(o)),
        }
    }

    /// May a request with this `Sec-Fetch-Site` be served? A browser sets
    /// it on every request it makes; `cross-site` means a page on another
    /// origin caused it, and such a page is only served when it is one
    /// [`Options::allows_page`] allows. This closes the requests a
    /// browser makes *without* an `Origin` header at all (`<img>`,
    /// `<script>`, `<iframe>`, a top-level navigation, a `GET` form),
    /// which the `Origin` check cannot see. A program sends no
    /// `Sec-Fetch-*`.
    pub fn allows_fetch_site(
        &self,
        site: Option<&str>,
        origin: Option<&str>,
        own: &[String],
    ) -> bool {
        match site {
            Some(s) if s.trim().eq_ignore_ascii_case("cross-site") => {
                origin.is_some_and(|o| self.allows_page(Some(o), own))
            }
            _ => true,
        }
    }
}

/// The origins a browser page has when the shim served it itself
/// (`--static`), through the local address `addr` of a connection: the
/// address itself and, on loopback, the other spellings of it. An IPv4
/// connection to an IPv6 wildcard socket counts as its IPv4 address.
/// The same rule, and the same reasoning, as the daemon's own front door
/// (`kiseki_printer::server::own_origins`).
pub fn own_origins(addr: &SocketAddr) -> Vec<String> {
    let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
    let port = addr.port();
    let mut v = vec![format!("http://{addr}")];
    if addr.ip().is_loopback() {
        for h in ["localhost", "127.0.0.1", "[::1]"] {
            v.push(format!("http://{h}:{port}"));
        }
    }
    v.dedup();
    v
}

/// Is `origin` a page this shim served itself? It is when the origin is
/// the address and port this connection reached (or a loopback spelling
/// of it).
///
/// Why this and not "the `Origin` equals the request's `Host`": a page's
/// origin is where the browser loaded it from, and a hostile page
/// reaching the shim by DNS rebinding arrives under **its own** host
/// name, which it also puts in `Host` — so comparing the two would admit
/// it. An address literal equal to the address this connection arrived
/// on cannot be rebound to. The cost is that a host name for the printer
/// (`printer.local`) is not known here and needs `--cors`, exactly as
/// the daemon needs `--allow-origin` for it.
pub fn is_own_origin(origin: &str, own: &[String]) -> bool {
    let origin = origin.trim().trim_end_matches('/');
    !origin.is_empty()
        && own
            .iter()
            .any(|o| o.trim_end_matches('/').eq_ignore_ascii_case(origin))
}

/// The host of an `Origin` (`https://a.example.com:8080` -> `a.example.com`),
/// lower case and without the port. An address literal keeps its
/// brackets stripped (`[::1]:7125` -> `::1`).
fn origin_host(origin: &str) -> String {
    let after_scheme = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host = match authority.strip_prefix('[') {
        // An IPv6 literal: everything up to the closing bracket.
        Some(rest) => rest.split(']').next().unwrap_or(rest),
        None => match authority.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => authority,
        },
    };
    host.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn the_defaults_are_loopback_and_the_daemons_own_addresses() {
        // The default socket needs XDG_RUNTIME_DIR; pass one.
        let Parsed::Run(o) = Options::parse(&args(&["--socket", "/run/k.sock"])).unwrap() else {
            panic!("runs");
        };
        assert_eq!(o.listen, "127.0.0.1:7125");
        assert_eq!(o.daemon_http, kiseki_api::DEFAULT_ADDR);
        assert_eq!(o.socket, Some(PathBuf::from("/run/k.sock")));
        assert!(o.trusted.is_empty() && o.cors.is_empty());
    }

    #[test]
    fn a_public_port_needs_a_trusted_range() {
        let e = Options::parse(&args(&[
            "--socket",
            "/run/k.sock",
            "--listen",
            "0.0.0.0:7125",
        ]))
        .unwrap_err();
        assert!(e.contains("--trusted"), "{e}");
        assert!(
            Options::parse(&args(&[
                "--socket",
                "/run/k.sock",
                "--listen",
                "0.0.0.0:7125",
                "--trusted",
                "192.168.1.0/24",
            ]))
            .is_ok()
        );
    }

    #[test]
    fn bad_arguments_are_named() {
        assert!(
            Options::parse(&args(&["--nope"]))
                .unwrap_err()
                .contains("--nope")
        );
        assert!(
            Options::parse(&args(&["--listen"]))
                .unwrap_err()
                .contains("needs a value")
        );
        assert!(
            Options::parse(&args(&["--socket", "/s", "--listen", "nope"]))
                .unwrap_err()
                .contains("ADDR:PORT")
        );
        assert!(
            Options::parse(&args(&["--socket", "/s", "--trusted", "10.0.0.0/40"]))
                .unwrap_err()
                .contains("at most /32")
        );
        assert!(matches!(
            Options::parse(&args(&["--help"])),
            Ok(Parsed::Print(_))
        ));
    }

    #[test]
    fn ranges_match_addresses() {
        let c = Cidr::parse("192.168.1.0/24").unwrap();
        assert!(c.contains("192.168.1.7".parse().unwrap()));
        assert!(!c.contains("192.168.2.7".parse().unwrap()));
        let c = Cidr::parse("10.0.0.0/9").unwrap();
        assert!(c.contains("10.127.0.1".parse().unwrap()));
        assert!(!c.contains("10.128.0.1".parse().unwrap()));
        let one = Cidr::parse("10.0.0.5").unwrap();
        assert!(one.contains("10.0.0.5".parse().unwrap()));
        assert!(!one.contains("10.0.0.6".parse().unwrap()));
        let v6 = Cidr::parse("fd00::/8").unwrap();
        assert!(v6.contains("fd00::1".parse().unwrap()));
        assert!(!v6.contains("fe00::1".parse().unwrap()));
        // A dual-stack listener reports IPv4 peers as ::ffff:a.b.c.d.
        assert!(
            Cidr::parse("192.168.1.0/24")
                .unwrap()
                .contains("::ffff:192.168.1.9".parse().unwrap())
        );
    }

    #[test]
    fn loopback_is_always_allowed_and_the_rest_is_not() {
        let o = Options {
            trusted: vec![Cidr::parse("192.168.1.0/24").unwrap()],
            ..Options::default()
        };
        assert!(o.allows("127.0.0.1".parse().unwrap()));
        assert!(o.allows("::1".parse().unwrap()));
        assert!(o.allows("192.168.1.4".parse().unwrap()));
        assert!(!o.allows("10.1.1.1".parse().unwrap()));
        let shut = Options::default();
        assert!(!shut.allows("192.168.1.4".parse().unwrap()));
    }

    #[test]
    fn origins_follow_the_cors_list() {
        let o = Options {
            cors: vec!["http://printer.local".into(), "*.example.com".into()],
            ..Options::default()
        };
        assert!(o.allows_origin(None), "a program sends no Origin");
        assert!(o.allows_origin(Some("http://printer.local")));
        assert!(o.allows_origin(Some("https://a.example.com")));
        assert!(!o.allows_origin(Some("http://evil.test")));
        assert!(!Options::default().allows_origin(Some("http://any.test")));
        let any = Options {
            cors: vec!["*".into()],
            ..Options::default()
        };
        assert!(any.allows_origin(Some("http://any.test")));
    }

    #[test]
    fn a_wildcard_matches_the_host_and_needs_the_dot() {
        let o = Options {
            cors: vec!["*.example.com".into()],
            ..Options::default()
        };
        assert!(o.allows_origin(Some("https://a.example.com")));
        assert!(o.allows_origin(Some("https://a.b.example.com:8443")));
        assert!(
            o.allows_origin(Some("https://example.com")),
            "the domain itself is in its own suffix"
        );
        assert!(
            !o.allows_origin(Some("https://notexample.com")),
            "a different domain ending in the suffix must not match"
        );
        assert!(
            !o.allows_origin(Some("https://example.com.evil.test")),
            "the suffix must end the host"
        );
        assert!(!o.allows_origin(Some("https://evil.test/#https://a.example.com")));
        assert_eq!(origin_host("https://A.Example.com:8080"), "a.example.com");
        assert_eq!(origin_host("http://[::1]:7125"), "::1");
        assert_eq!(origin_host("http://printer.local"), "printer.local");
    }

    #[test]
    fn a_cross_site_request_needs_an_allowed_origin() {
        let o = Options {
            cors: vec!["http://pi.local".into()],
            ..Options::default()
        };
        let own = own_origins(&"127.0.0.1:7125".parse().unwrap());
        // A program, or a browser's own address bar: no Sec-Fetch-Site,
        // or `none`/`same-origin`/`same-site`.
        assert!(o.allows_fetch_site(None, None, &own));
        assert!(o.allows_fetch_site(Some("none"), None, &own));
        assert!(o.allows_fetch_site(Some("same-origin"), None, &own));
        assert!(o.allows_fetch_site(Some("same-site"), None, &own));
        // A tag on someone else's page: cross-site, and no Origin at all.
        assert!(!o.allows_fetch_site(Some("cross-site"), None, &own));
        assert!(!o.allows_fetch_site(Some("Cross-Site"), None, &own));
        assert!(!o.allows_fetch_site(Some("cross-site"), Some("http://evil.test"), &own));
        // A front end served from an allowed origin is still served.
        assert!(o.allows_fetch_site(Some("cross-site"), Some("http://pi.local"), &own));
    }

    /// A front end the shim served itself (`--static`) is allowed with no
    /// `--cors` at all: a browser sends `Origin` on every `POST` and on
    /// every WebSocket handshake, same-origin included (delta review
    /// finding 1).
    #[test]
    fn the_shims_own_page_is_allowed_without_cors() {
        let shut = Options::default();
        let own = own_origins(&"127.0.0.1:7125".parse().unwrap());
        for mine in [
            "http://127.0.0.1:7125",
            "http://localhost:7125",
            "http://LOCALHOST:7125/",
            "http://[::1]:7125",
        ] {
            assert!(shut.allows_page(Some(mine), &own), "{mine}");
            assert!(
                shut.allows_fetch_site(Some("same-origin"), Some(mine), &own),
                "{mine}"
            );
        }
        for other in [
            "http://evil.test",
            "http://evil.test:7125",
            "http://127.0.0.1:7126",
            "https://127.0.0.1:7125",
            "null",
            "",
        ] {
            assert!(!shut.allows_page(Some(other), &own), "{other}");
        }
        assert!(shut.allows_page(None, &own), "a program sends no Origin");
        // A LAN address: that address only (an IPv4 client of an IPv6
        // wildcard socket by its IPv4 address).
        let lan = own_origins(&"192.168.1.20:7125".parse().unwrap());
        assert_eq!(lan, ["http://192.168.1.20:7125"]);
        assert!(shut.allows_page(Some("http://192.168.1.20:7125"), &lan));
        assert!(!shut.allows_page(Some("http://192.168.1.20:7125"), &own));
        assert_eq!(
            own_origins(&"[::ffff:127.0.0.1]:7125".parse().unwrap())[0],
            "http://127.0.0.1:7125",
            "an IPv4-mapped address is its IPv4 self"
        );
        // A page the user reached by name still needs --cors, as the
        // daemon's own door needs --allow-origin for it.
        let named = Options {
            cors: vec!["http://printer.local:7125".into()],
            ..Options::default()
        };
        assert!(named.allows_page(Some("http://printer.local:7125"), &lan));
        assert!(!shut.allows_page(Some("http://printer.local:7125"), &lan));
    }
}
