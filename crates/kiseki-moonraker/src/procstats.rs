// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `machine.system_info` and `machine.proc_stats`: what the host the
//! daemon runs on is, and how hard it is working. A front end's "system"
//! panel shows these.
//!
//! Everything here is read from `/proc` and `/sys` with no new
//! dependency: the load average, this process's CPU time and resident
//! size, the per-CPU busy fraction, the network counters, the host's
//! uptime, the distribution, and a Pi's `device-tree` model. What needs
//! a library or a privilege — the list of systemd services and their
//! state, a Pi's throttling flags, the host's IP addresses — is left
//! empty rather than guessed (`docs/moonraker-shim-proposal.md`
//! section 6).
//!
//! The ring of [`SAMPLES`] samples is filled by one thread, once a
//! second ([`poll`]), for as long as the shim runs; the
//! `notify_proc_stat_update` notification only goes out while a client
//! is connected, so an idle shim says nothing.

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

/// Samples kept (Moonraker keeps 30, one a second).
pub const SAMPLES: usize = 30;
/// How often a sample is taken.
pub const INTERVAL: Duration = Duration::from_secs(1);
/// Clock ticks a second on Linux (`sysconf(_SC_CLK_TCK)`; 100 on every
/// kernel build Kiseki runs on, and reading it needs libc).
const TICKS_PER_S: f64 = 100.0;

/// A field of `/proc/meminfo`, in kB.
pub fn meminfo(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find(|l| l.starts_with(key) && l[key.len()..].starts_with(':'))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

/// One `cpu`/`cpuN` line of `/proc/stat`: its name, busy ticks and total
/// ticks (`idle` and `iowait` are the idle ones).
pub fn cpu_line(line: &str) -> Option<(String, u64, u64)> {
    let mut parts = line.split_whitespace();
    let name = parts.next()?;
    if !name.starts_with("cpu") {
        return None;
    }
    let values: Vec<u64> = parts.filter_map(|v| v.parse().ok()).collect();
    if values.len() < 5 {
        return None;
    }
    // Saturating: a crafted line must not panic the sampler thread.
    let total = values.iter().fold(0u64, |a, v| a.saturating_add(*v));
    let idle = values[3].saturating_add(values[4]);
    Some((name.to_string(), total.saturating_sub(idle), total))
}

/// This process's CPU time, seconds, from `/proc/self/stat`.
pub fn self_cputime(stat: &str) -> Option<f64> {
    // The name is in brackets and may hold spaces: count from after it.
    let after = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    // After the name, index 11 is `utime` and 12 `stime` (field 14 and
    // 15 of the whole line; `state` is index 0 here).
    let tick = |i: usize| -> f64 {
        fields
            .get(i)
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    Some((tick(11) + tick(12)) / TICKS_PER_S)
}

/// This process's resident size, kB, from `/proc/self/status`.
pub fn self_rss(status: &str) -> Option<u64> {
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

/// The host's uptime, seconds, from `/proc/uptime`.
pub fn uptime_of(text: &str) -> Option<f64> {
    text.split_whitespace().next().and_then(|v| v.parse().ok())
}

/// Every interface of `/proc/net/dev` with its received and transmitted
/// bytes.
pub fn net_dev(text: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let values: Vec<u64> = rest
            .split_whitespace()
            .map(|v| v.parse().unwrap_or(0))
            .collect();
        // Received bytes is the first column, transmitted the ninth.
        if values.len() >= 9 {
            out.push((name.trim().to_string(), values[0], values[8]));
        }
    }
    out
}

/// `/etc/os-release` as Moonraker's `distribution`.
pub fn distribution(text: &str) -> Value {
    let field = |key: &str| -> Option<String> {
        text.lines()
            .find(|l| l.starts_with(key) && l[key.len()..].starts_with('='))
            .map(|l| l[key.len() + 1..].trim_matches('"').to_string())
    };
    let version = field("VERSION_ID").unwrap_or_default();
    // Moonraker's `version_parts` is an object of three strings.
    let mut parts = version.splitn(3, '.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    let build = parts.next().unwrap_or("");
    json!({
        "name": field("PRETTY_NAME").unwrap_or_default(),
        "id": field("ID").unwrap_or_default(),
        "version": version,
        "version_parts": {"major": major, "minor": minor, "build_number": build},
        "like": field("ID_LIKE").unwrap_or_default(),
        "codename": field("VERSION_CODENAME").unwrap_or_default(),
    })
}

/// A field of `/proc/cpuinfo` (the first processor's).
pub fn cpuinfo(text: &str, key: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
}

/// Read a file, or an empty string.
fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// One CAN interface as Moonraker's `canbus` has it, from the contents
/// of its `tx_queue_len` and `can_bittiming/bitrate` files and the
/// target of its `device/driver` link (its last component is the driver).
/// A number that does not parse is 0.
pub fn can_entry(tx_queue_len: &str, bitrate: &str, driver_link: &str) -> Value {
    json!({
        "tx_queue_len": tx_queue_len.trim().parse::<u64>().unwrap_or(0),
        "bitrate": bitrate.trim().parse::<u64>().unwrap_or(0),
        "driver": driver_link.trim_end_matches('/').rsplit('/').next().unwrap_or(""),
    })
}

/// The host's network interfaces: the MAC each has, and whether it is a
/// CAN interface (`ARPHRD_CAN`, 280). The addresses on them need
/// `getifaddrs`, so `ip_addresses` is always empty here.
fn interfaces() -> (Map<String, Value>, Map<String, Value>) {
    let mut net = Map::new();
    let mut can = Map::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return (net, can);
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if name == "lo" {
            continue;
        }
        let mac = read(&format!("/sys/class/net/{name}/address"))
            .trim()
            .to_string();
        let kind = read(&format!("/sys/class/net/{name}/type"));
        if kind.trim() == "280" {
            let driver = std::fs::read_link(format!("/sys/class/net/{name}/device/driver"))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            can.insert(
                name.clone(),
                can_entry(
                    &read(&format!("/sys/class/net/{name}/tx_queue_len")),
                    &read(&format!("/sys/class/net/{name}/can_bittiming/bitrate")),
                    &driver,
                ),
            );
            continue;
        }
        net.insert(
            name,
            json!({"mac_address": mac, "ip_addresses": Vec::<Value>::new()}),
        );
    }
    (net, can)
}

/// `machine.system_info`.
pub fn system_info() -> Value {
    let cpuinfo_text = read("/proc/cpuinfo");
    let (network, canbus) = interfaces();
    let model = read("/proc/device-tree/model")
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string();
    json!({
        "system_info": {
            "provider": "ks-moonraker",
            "cpu_info": {
                "cpu_count": std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
                "bits": if cfg!(target_pointer_width = "64") { "64bit" } else { "32bit" },
                "processor": std::env::consts::ARCH,
                "cpu_desc": cpuinfo(&cpuinfo_text, "model name").unwrap_or_default(),
                "serial_number": cpuinfo(&cpuinfo_text, "Serial").unwrap_or_default(),
                "hardware_desc": cpuinfo(&cpuinfo_text, "Hardware").unwrap_or_default(),
                "model": model,
                "total_memory": meminfo(&read("/proc/meminfo"), "MemTotal").unwrap_or(0),
                "memory_units": "kB",
            },
            "sd_info": {},
            "distribution": distribution(&read("/etc/os-release")),
            // These need systemd and a privilege the shim has not got:
            // it does not manage services (the host does).
            "available_services": Vec::<Value>::new(),
            "service_state": {},
            "instance_ids": {},
            "virtualization": {},
            // Not a Python program.
            "python": {},
            "network": network,
            "canbus": canbus,
        },
    })
}

/// The ring and the deltas the figures are worked out from.
#[derive(Debug, Default)]
struct State {
    samples: VecDeque<Value>,
    /// The last `(cpu seconds, wall seconds)` of this process.
    last_self: Option<(f64, f64)>,
    /// The last `(busy, total)` ticks per CPU.
    last_cpu: BTreeMap<String, (u64, u64)>,
    /// The busy fraction per CPU, as of the last sample.
    cpu_usage: BTreeMap<String, f64>,
    /// The last `(received, transmitted, at)` per interface.
    last_net: BTreeMap<String, (u64, u64, f64)>,
    /// The counters and bandwidth per interface.
    net: Map<String, Value>,
    /// The host's uptime at the last sample.
    uptime: f64,
    /// The host's memory at the last sample, kB: `(total, available)`.
    memory: (u64, u64),
}

/// The host's figures, sampled once a second.
#[derive(Debug, Default)]
pub struct ProcStats {
    state: Mutex<State>,
}

impl ProcStats {
    /// A ring with nothing in it.
    pub fn new() -> ProcStats {
        ProcStats::default()
    }

    /// Take one sample. `now` is the shim's own clock (seconds since it
    /// started), which the deltas are worked out in; the sample itself
    /// is stamped with the Unix time.
    pub fn sample(&self, now: f64) {
        self.sample_at(now, crate::shim::unix_now());
    }

    /// [`ProcStats::sample`] with the Unix time given (for the tests).
    pub fn sample_at(&self, now: f64, unix: f64) {
        let meminfo_text = read("/proc/meminfo");
        let cpu = self_cputime(&read("/proc/self/stat")).unwrap_or(0.0);
        let rss = self_rss(&read("/proc/self/status")).unwrap_or(0);
        let stat = read("/proc/stat");
        let net = net_dev(&read("/proc/net/dev"));
        let uptime = uptime_of(&read("/proc/uptime")).unwrap_or(0.0);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // This process's share of one CPU since the last sample.
        let usage = match s.last_self {
            Some((last_cpu, last_at)) if now > last_at => {
                ((cpu - last_cpu) / (now - last_at) * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        s.last_self = Some((cpu, now));
        if s.samples.len() >= SAMPLES {
            s.samples.pop_front();
        }
        s.samples.push_back(json!({
            "time": unix,
            "cpu_usage": usage,
            "memory": rss,
            "mem_units": "kB",
        }));
        for line in stat.lines() {
            let Some((name, busy, total)) = cpu_line(line) else {
                continue;
            };
            if let Some((last_busy, last_total)) = s.last_cpu.get(&name).copied()
                && total > last_total
            {
                let share =
                    (busy.saturating_sub(last_busy)) as f64 / (total - last_total) as f64 * 100.0;
                s.cpu_usage.insert(name.clone(), share.clamp(0.0, 100.0));
            }
            s.last_cpu.insert(name, (busy, total));
        }
        for (name, rx, tx) in net {
            let bandwidth = match s.last_net.get(&name).copied() {
                Some((last_rx, last_tx, at)) if now > at => {
                    (rx.saturating_sub(last_rx) + tx.saturating_sub(last_tx)) as f64 / (now - at)
                }
                _ => 0.0,
            };
            s.last_net.insert(name.clone(), (rx, tx, now));
            s.net.insert(
                name,
                json!({"rx_bytes": rx, "tx_bytes": tx, "bandwidth": bandwidth}),
            );
        }
        s.uptime = uptime;
        let total = meminfo(&meminfo_text, "MemTotal").unwrap_or(0);
        s.memory = (total, meminfo(&meminfo_text, "MemAvailable").unwrap_or(0));
    }

    /// The payload of `machine.proc_stats` and of
    /// `notify_proc_stat_update` (the notification carries the last
    /// sample only, as Moonraker's does).
    fn figures(&self, websockets: usize, all_samples: bool) -> Value {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let samples: Vec<Value> = if all_samples {
            s.samples.iter().cloned().collect()
        } else {
            s.samples.back().cloned().into_iter().collect()
        };
        let cpu_usage: Map<String, Value> = s
            .cpu_usage
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    serde_json::Number::from_f64(*v).map_or(Value::Null, Value::Number),
                )
            })
            .collect();
        json!({
            "moonraker_stats": samples,
            // A Pi's throttling flags need its mailbox interface; the
            // shim does not read it.
            "throttled_state": Value::Null,
            "cpu_temp": cpu_temp(),
            "network": s.net.clone(),
            "system_cpu_usage": cpu_usage,
            "system_uptime": s.uptime,
            "system_memory": {
                "total": s.memory.0,
                "available": s.memory.1,
                "used": s.memory.0.saturating_sub(s.memory.1),
                "memory_units": "kB",
            },
            "websocket_connections": websockets,
        })
    }

    /// `machine.proc_stats`: the whole ring.
    pub fn answer(&self, websockets: usize) -> Value {
        self.figures(websockets, true)
    }

    /// What `notify_proc_stat_update` carries.
    pub fn update(&self, websockets: usize) -> Value {
        let mut v = self.figures(websockets, false);
        if let Some(o) = v.as_object_mut() {
            // The notification carries one sample, not an array of one.
            let last = o
                .get("moonraker_stats")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or(Value::Null);
            o.insert("moonraker_stats".into(), last);
        }
        v
    }

    /// Samples in the ring (for the tests).
    pub fn len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .samples
            .len()
    }

    /// Has nothing been sampled yet?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The host's CPU temperature, °C, if the kernel reports one.
fn cpu_temp() -> Value {
    for zone in 0..4 {
        let dir = format!("/sys/class/thermal/thermal_zone{zone}");
        let kind = read(&format!("{dir}/type"));
        let kind = kind.trim();
        if !matches!(
            kind,
            "cpu-thermal" | "cpu_thermal" | "soc_thermal" | "x86_pkg_temp"
        ) {
            continue;
        }
        if let Ok(milli) = read(&format!("{dir}/temp")).trim().parse::<f64>() {
            return serde_json::Number::from_f64(milli / 1000.0).map_or(Value::Null, Value::Number);
        }
    }
    Value::Null
}

/// Sample once a second for as long as the shim runs, and tell the
/// clients — only while there are any.
pub fn poll(shim: std::sync::Arc<crate::Shim>) {
    while !shim.stopping() {
        shim.sleep(INTERVAL);
        if shim.stopping() {
            return;
        }
        shim.proc.sample(shim.uptime());
        let clients = shim.clients();
        if clients.is_empty() {
            continue;
        }
        shim.broadcast(
            "notify_proc_stat_update",
            vec![shim.proc.update(clients.len())],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proc_files_are_read_as_they_are_written() {
        assert_eq!(
            meminfo("MemTotal:    8167848 kB\nMemFree: 12 kB\n", "MemTotal"),
            Some(8_167_848)
        );
        assert_eq!(meminfo("MemTotalish: 1 kB\n", "MemTotal"), None);
        assert_eq!(
            cpu_line("cpu  100 0 50 800 50 0 0 0 0 0"),
            Some(("cpu".into(), 150, 1000)),
            "busy is everything but idle and iowait"
        );
        assert_eq!(cpu_line("intr 1 2 3"), None);
        assert_eq!(cpu_line("cpu 1 2"), None, "too few columns");
        // A process name with a space and a bracket in it.
        let stat = "7 (ks moon(raker)) S 1 7 7 0 -1 4194304 100 0 0 0 250 50 0 0 20";
        assert_eq!(self_cputime(stat), Some(3.0));
        assert_eq!(self_rss("Name:\tx\nVmRSS:\t   12345 kB\n"), Some(12345));
        assert_eq!(uptime_of("1234.56 9876.54\n"), Some(1234.56));
        let dev = "Inter-|   Receive\n face |bytes packets\n\
                   lo: 100 1 0 0 0 0 0 0 200 2 0 0 0 0 0 0\n\
                   eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        assert_eq!(
            net_dev(dev),
            vec![("lo".into(), 100, 200), ("eth0".into(), 1000, 2000)]
        );
        let os = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\n\
                  VERSION_ID=\"12\"\nVERSION_CODENAME=bookworm\n";
        let d = distribution(os);
        assert_eq!(d["name"], json!("Debian GNU/Linux 12 (bookworm)"));
        assert_eq!(d["id"], json!("debian"));
        assert_eq!(d["version"], json!("12"));
        assert_eq!(
            d["version_parts"],
            json!({"major": "12", "minor": "", "build_number": ""})
        );
        let two = distribution("VERSION_ID=\"22.04\"\n");
        assert_eq!(
            two["version_parts"],
            json!({"major": "22", "minor": "04", "build_number": ""})
        );
        assert_eq!(
            can_entry(
                "10\n",
                "500000\n",
                "../../../../bus/platform/drivers/mcp251xfd"
            ),
            json!({"tx_queue_len": 10, "bitrate": 500_000, "driver": "mcp251xfd"})
        );
        assert_eq!(
            can_entry("", "x", ""),
            json!({"tx_queue_len": 0, "bitrate": 0, "driver": ""})
        );
        // Counters that overflow are summed without a panic.
        let big = format!("cpu {m} {m} 0 0 0", m = u64::MAX);
        assert!(cpu_line(&big).is_some());
        assert_eq!(d["codename"], json!("bookworm"));
        assert_eq!(d["like"], json!(""));
        assert_eq!(
            cpuinfo("processor\t: 0\nmodel name\t: ARMv8\n", "model name"),
            Some("ARMv8".into())
        );
    }

    /// The ring is bounded and the CPU share comes from the deltas.
    #[test]
    fn the_ring_is_bounded_and_carries_the_figures() {
        let p = ProcStats::new();
        assert!(p.is_empty());
        for i in 0..SAMPLES + 5 {
            p.sample(i as f64);
        }
        assert_eq!(p.len(), SAMPLES, "the ring is bounded");
        let a = p.answer(3);
        assert_eq!(a["moonraker_stats"].as_array().map(Vec::len), Some(SAMPLES));
        assert_eq!(a["websocket_connections"], json!(3));
        assert!(a["system_uptime"].as_f64().is_some());
        assert!(a["moonraker_stats"][0]["memory"].as_u64().is_some());
        assert_eq!(a["moonraker_stats"][0]["mem_units"], json!("kB"));
        assert!(
            a["moonraker_stats"][SAMPLES - 1]["cpu_usage"]
                .as_f64()
                .is_some_and(|u| (0.0..=100.0).contains(&u)),
            "a share of one CPU: {a}"
        );
        assert!(
            a["system_cpu_usage"]["cpu"]
                .as_f64()
                .is_some_and(|u| (0.0..=100.0).contains(&u)),
            "the host's own, from /proc/stat: {a}"
        );
        // The host's memory is in both.
        for v in [&a, &p.update(1)] {
            let m = &v["system_memory"];
            assert!(m["total"].as_u64().is_some_and(|t| t > 0), "{v}");
            assert!(m["available"].as_u64().is_some());
            assert!(m["used"].as_u64().is_some());
            assert_eq!(m["memory_units"], json!("kB"));
        }
        // The notification carries one sample, not an array.
        let u = p.update(1);
        assert!(u["moonraker_stats"]["time"].as_f64().is_some(), "{u}");
    }

    /// A sample is stamped with the Unix time, not the shim's uptime.
    #[test]
    fn a_sample_carries_a_unix_time() {
        let p = ProcStats::new();
        p.sample(12.5);
        let t = p.answer(0)["moonraker_stats"][0]["time"].as_f64().unwrap();
        assert!(t > 1.6e9, "{t}");
        let p = ProcStats::new();
        p.sample_at(1.0, 1.7e9);
        assert_eq!(p.answer(0)["moonraker_stats"][0]["time"], json!(1.7e9));
    }

    /// `machine.system_info` answers in the right shape on this host.
    #[test]
    fn the_system_info_is_whole() {
        let v = system_info();
        let info = &v["system_info"];
        for key in [
            "provider",
            "cpu_info",
            "sd_info",
            "distribution",
            "available_services",
            "service_state",
            "instance_ids",
            "virtualization",
            "python",
            "network",
            "canbus",
        ] {
            assert!(info.get(key).is_some(), "{key} is missing");
        }
        assert!(
            info["cpu_info"]["cpu_count"]
                .as_u64()
                .is_some_and(|c| c > 0)
        );
        assert!(info["cpu_info"]["total_memory"].as_u64().is_some());
        assert_eq!(info["cpu_info"]["memory_units"], json!("kB"));
        assert!(info["cpu_info"]["bits"].as_str().is_some());
        assert!(info["network"].is_object());
    }
}
