// SPDX-License-Identifier: GPL-3.0-or-later
// Nexus Crate applet - Copyright (C) 2026 Nexus Trading Systems
//! Read-only sensor access: sysfs, hwmon and /proc. Nothing here writes,
//! needs root, or touches the NVIDIA GPU. The one exception, `nvidia_smi`,
//! is only called by the app after `gpu_status` reports the GPU awake.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PLATFORM_PROFILE: &str = "/sys/firmware/acpi/platform_profile";
const THERMAL_POLICY: &str = "/sys/devices/platform/asus-nb-wmi/throttle_thermal_policy";
const NVIDIA_SMI: &str = "/usr/bin/nvidia-smi";
/// Re-scan network interfaces and disks this often (USB, VPNs, docking).
const RESCAN_EVERY: Duration = Duration::from_secs(10);

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn read_num<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
    read(path)?.parse().ok()
}

fn find_hwmon(names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    dirs.sort();
    names
        .iter()
        .find_map(|n| dirs.iter().find(|d| read(d.join("name")).as_deref() == Some(*n)))
        .cloned()
}

fn find_nvidia_gpu() -> Option<PathBuf> {
    let mut devs: Vec<PathBuf> = fs::read_dir("/sys/bus/pci/devices")
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    devs.sort();
    devs.into_iter().find(|d| {
        read(d.join("vendor")).as_deref() == Some("0x10de")
            && read(d.join("class")).is_some_and(|c| c.starts_with("0x03"))
    })
}

// ------------------------------------------------------------ hardware ---

/// The files to read, found once at start-up.
pub struct Hardware {
    cpu_temp: Option<PathBuf>,
    pub fans: Vec<(String, PathBuf)>,
    nvidia: Option<PathBuf>,
    pub has_nvidia_smi: bool,
    battery: Option<PathBuf>,
    /// `online` files of the mains (charger) supplies.
    mains: Vec<PathBuf>,
}

impl Hardware {
    pub fn detect() -> Self {
        let cpu_temp = find_hwmon(&["coretemp", "k10temp", "zenpower"]).map(|d| d.join("temp1_input"));
        let mut fans = Vec::new();
        if let Some(asus) = find_hwmon(&["asus"]) {
            for n in 1..=3 {
                let input = asus.join(format!("fan{n}_input"));
                if input.exists() {
                    let label = match read(asus.join(format!("fan{n}_label"))).as_deref() {
                        Some("cpu_fan") => "CPU fan".to_owned(),
                        Some("gpu_fan") => "GPU fan".to_owned(),
                        Some("mid_fan") => "Middle fan".to_owned(),
                        _ => format!("Fan {n}"),
                    };
                    fans.push((label, input));
                }
            }
        }
        let mut bats: Vec<PathBuf> = fs::read_dir("/sys/class/power_supply")
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        bats.sort();
        let mains = bats.iter().filter(|p| read(p.join("type")).as_deref() == Some("Mains")).map(|p| p.join("online")).collect();
        let battery = bats.into_iter().find(|p| read(p.join("type")).as_deref() == Some("Battery"));
        Self {
            cpu_temp,
            fans,
            nvidia: find_nvidia_gpu(),
            has_nvidia_smi: Path::new(NVIDIA_SMI).is_file(),
            battery,
            mains,
        }
    }

    /// True when no charger is plugged in. False if there is no way to tell.
    pub fn on_battery(&self) -> bool {
        !self.mains.is_empty() && self.mains.iter().all(|p| read(p).as_deref() != Some("1"))
    }

    /// Index into `fans` of the CPU fan: the one labelled so, else the first.
    pub fn cpu_fan(&self) -> Option<usize> {
        self.fans.iter().position(|(l, _)| l == "CPU fan").or(if self.fans.is_empty() { None } else { Some(0) })
    }

    /// Index into `fans` of the GPU fan: the one labelled so, else the second.
    pub fn gpu_fan(&self) -> Option<usize> {
        self.fans.iter().position(|(l, _)| l == "GPU fan").or(if self.fans.len() > 1 { Some(1) } else { None })
    }

    pub fn has_cpu_temp(&self) -> bool {
        self.cpu_temp.is_some()
    }

    pub fn has_battery(&self) -> bool {
        self.battery.is_some()
    }

    pub fn has_nvidia(&self) -> bool {
        self.nvidia.is_some()
    }

    /// The dGPU's runtime power state ("active", "suspended", ...). Reading it
    /// does not wake the GPU.
    pub fn gpu_status(&self) -> Option<String> {
        read(self.nvidia.as_ref()?.join("power/runtime_status"))
    }
}

// ------------------------------------------------------------ readings ---

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub down: f64,
    pub up: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub status: String,
    pub limit: Option<u8>,
}

impl Battery {
    pub fn charging(&self) -> bool {
        self.status == "Charging"
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    pub cpu_percent: Option<f64>,
    pub cpu_temp: Option<f64>,
    /// (used, total) in bytes
    pub ram: Option<(u64, u64)>,
    /// bytes per second
    pub net: Option<Rate>,
    /// bytes per second, `down` = read, `up` = write
    pub disk: Option<Rate>,
    pub fans: Vec<(String, Option<u32>)>,
    /// quiet | balanced | performance (or what the firmware reports)
    pub profile: Option<String>,
    pub battery: Option<Battery>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NvidiaStats {
    pub temp: Option<u32>,
    pub watts: Option<f64>,
    pub load: Option<u32>,
}

// ------------------------------------------------------------- sampler ---

struct Counters {
    at: Instant,
    values: HashMap<String, (u64, u64)>,
}

/// Holds the previous counters, so rates and CPU % come from the difference.
pub struct Sampler {
    cpu_prev: Option<(u64, u64)>,
    net_prev: Option<Counters>,
    disk_prev: Option<Counters>,
    scanned: Option<Instant>,
    pub interfaces: Vec<Interface>,
    disks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    /// Backed by real hardware (has /sys/class/net/<name>/device).
    pub physical: bool,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            cpu_prev: None,
            net_prev: None,
            disk_prev: None,
            scanned: None,
            interfaces: Vec::new(),
            disks: Vec::new(),
        }
    }

    fn rescan(&mut self) {
        if self.scanned.is_some_and(|t| t.elapsed() < RESCAN_EVERY) {
            return;
        }
        self.scanned = Some(Instant::now());
        let mut ifs: Vec<Interface> = fs::read_dir("/sys/class/net")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n != "lo")
                    .map(|n| Interface {
                        physical: Path::new("/sys/class/net").join(&n).join("device").exists(),
                        name: n,
                    })
                    .collect()
            })
            .unwrap_or_default();
        ifs.sort_by(|a, b| b.physical.cmp(&a.physical).then(a.name.cmp(&b.name)));
        self.interfaces = ifs;
        // Whole physical disks only: no partitions, loop, zram or device-mapper.
        let mut disks: Vec<String> = fs::read_dir("/sys/block")
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.path().join("device").exists())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        disks.sort();
        self.disks = disks;
    }

    /// One refresh. `net_iface` empty means every physical interface.
    pub fn sample(&mut self, hw: &Hardware, want: &Want, net_iface: &str) -> Readings {
        self.rescan();
        let mut r = Readings::default();
        if want.cpu {
            r.cpu_percent = read("/proc/stat").and_then(|s| {
                let now = parse_cpu_line(&s)?;
                let pct = self.cpu_prev.and_then(|prev| cpu_percent(prev, now));
                self.cpu_prev = Some(now);
                pct
            });
        }
        if want.temp {
            r.cpu_temp = hw.cpu_temp.as_ref().and_then(read_num::<f64>).map(|m| m / 1000.0);
        }
        if want.ram {
            r.ram = read("/proc/meminfo").and_then(|s| parse_meminfo(&s));
        }
        if want.net {
            let names: Vec<&str> = if net_iface.is_empty() {
                self.interfaces.iter().filter(|i| i.physical).map(|i| i.name.as_str()).collect()
            } else {
                vec![net_iface]
            };
            r.net = read("/proc/net/dev").and_then(|s| {
                let now = Counters { at: Instant::now(), values: parse_net_dev(&s, &names) };
                let rate = self.net_prev.as_ref().map(|p| rate(p, &now));
                self.net_prev = Some(now);
                rate
            });
        }
        if want.disk {
            let names: Vec<&str> = self.disks.iter().map(String::as_str).collect();
            r.disk = read("/proc/diskstats").and_then(|s| {
                let now = Counters { at: Instant::now(), values: parse_diskstats(&s, &names) };
                let rate = self.disk_prev.as_ref().map(|p| rate(p, &now));
                self.disk_prev = Some(now);
                rate
            });
        }
        if want.fans {
            r.fans = hw.fans.iter().map(|(l, p)| (l.clone(), read_num(p))).collect();
        }
        if want.profile {
            r.profile = read(PLATFORM_PROFILE).or_else(|| {
                read(THERMAL_POLICY).map(|v| {
                    match v.as_str() {
                        "0" => "balanced",
                        "1" => "performance",
                        "2" => "quiet",
                        _ => "unknown",
                    }
                    .to_owned()
                })
            });
        }
        if want.battery {
            r.battery = hw.battery.as_ref().and_then(|b| {
                Some(Battery {
                    percent: read_num(b.join("capacity"))?,
                    status: read(b.join("status")).unwrap_or_default(),
                    limit: read_num(b.join("charge_control_end_threshold")),
                })
            });
        }
        r
    }

    /// Forget counters for readings that were switched off, so turning one
    /// back on doesn't show a rate averaged over the whole gap.
    pub fn reset_unwanted(&mut self, want: &Want) {
        if !want.cpu {
            self.cpu_prev = None;
        }
        if !want.net {
            self.net_prev = None;
        }
        if !want.disk {
            self.disk_prev = None;
        }
    }

    pub fn reset_net(&mut self) {
        self.net_prev = None;
    }
}

/// Which readings are needed right now (panel items, or everything while the
/// popup is open). Skipping the rest keeps each refresh cheap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Want {
    pub cpu: bool,
    pub temp: bool,
    pub ram: bool,
    pub net: bool,
    pub disk: bool,
    pub fans: bool,
    pub profile: bool,
    pub battery: bool,
}

impl Want {
    pub fn all() -> Self {
        Self { cpu: true, temp: true, ram: true, net: true, disk: true, fans: true, profile: true, battery: true }
    }
}

// ------------------------------------------------------------- parsing ---

/// (idle, total) jiffies from the aggregate "cpu" line of /proc/stat.
pub fn parse_cpu_line(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal [guest guest_nice]
    // guest time is already counted in user/nice, so leave it out of the total.
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let total: u64 = v.iter().take(8).sum();
    Some((idle, total))
}

pub fn cpu_percent(prev: (u64, u64), now: (u64, u64)) -> Option<f64> {
    let total = now.1.checked_sub(prev.1)?;
    let idle = now.0.checked_sub(prev.0)?;
    if total == 0 {
        return None;
    }
    Some((total.saturating_sub(idle) as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

/// (used, total) bytes, where used = MemTotal - MemAvailable (what `free` calls used).
pub fn parse_meminfo(s: &str) -> Option<(u64, u64)> {
    let field = |key: &str| -> Option<u64> {
        let line = s.lines().find(|l| l.starts_with(key))?;
        line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kib| kib * 1024)
    };
    let total = field("MemTotal:")?;
    let avail = field("MemAvailable:")?;
    Some((total.saturating_sub(avail), total))
}

/// name -> (rx bytes, tx bytes) for the named interfaces.
pub fn parse_net_dev(s: &str, names: &[&str]) -> HashMap<String, (u64, u64)> {
    s.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let name = name.trim();
            if !names.contains(&name) {
                return None;
            }
            let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            Some((name.to_owned(), (*f.first()?, *f.get(8)?)))
        })
        .collect()
}

/// name -> (bytes read, bytes written) for the named disks.
pub fn parse_diskstats(s: &str, names: &[&str]) -> HashMap<String, (u64, u64)> {
    s.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let name = *f.get(2)?;
            if !names.contains(&name) {
                return None;
            }
            // Sectors are always 512 bytes in /proc/diskstats.
            let read: u64 = f.get(5)?.parse().ok()?;
            let written: u64 = f.get(9)?.parse().ok()?;
            Some((name.to_owned(), (read * 512, written * 512)))
        })
        .collect()
}

fn rate(prev: &Counters, now: &Counters) -> Rate {
    let secs = now.at.duration_since(prev.at).as_secs_f64();
    if secs <= 0.0 {
        return Rate::default();
    }
    let (mut a, mut b) = (0u64, 0u64);
    for (name, (x, y)) in &now.values {
        // Only names present both times: a new or reset counter isn't a burst.
        if let Some((px, py)) = prev.values.get(name) {
            a += x.saturating_sub(*px);
            b += y.saturating_sub(*py);
        }
    }
    Rate { down: a as f64 / secs, up: b as f64 / secs }
}

/// Parses `nvidia-smi --query-gpu=temperature.gpu,power.draw,utilization.gpu
/// --format=csv,noheader,nounits`. Fields can be "[N/A]".
pub fn parse_nvidia_smi(out: &str) -> Option<NvidiaStats> {
    let line = out.lines().next()?;
    let f: Vec<&str> = line.split(',').map(str::trim).collect();
    if f.len() < 3 {
        return None;
    }
    Some(NvidiaStats {
        temp: f[0].parse().ok(),
        watts: f[1].parse().ok(),
        load: f[2].parse().ok(),
    })
}

pub async fn nvidia_smi() -> Option<NvidiaStats> {
    let child = tokio::process::Command::new(NVIDIA_SMI)
        .args([
            "--query-gpu=temperature.gpu,power.draw,utilization.gpu",
            "--format=csv,noheader,nounits",
        ])
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(5), child).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    parse_nvidia_smi(&String::from_utf8_lossy(&out.stdout))
}

// ---------------------------------------------------------- formatting ---

/// Splits a byte rate into a number and a unit (SI: 1 kB = 1000 B). Moves
/// up a unit before the number would print as 1000.
pub fn rate_unit(bytes_per_s: f64) -> (f64, &'static str) {
    const UNITS: [&str; 4] = ["B/s", "kB/s", "MB/s", "GB/s"];
    let mut v = bytes_per_s.max(0.0);
    let mut i = 0;
    while i < UNITS.len() - 1 && v >= if i == 0 { 999.5 } else { 999.95 } {
        v /= 1000.0;
        i += 1;
    }
    (v, UNITS[i])
}

/// Plain bytes have no decimals ("95 B/s"); kB/s and up have one ("4.2 MB/s").
fn number(v: f64, unit: &str, width: usize) -> String {
    // Padded with figure spaces (U+2007), as wide as a digit in the panel font.
    if unit == "B/s" { format!("{v:\u{2007}>width$.0}") } else { format!("{v:\u{2007}>width$.1}") }
}

/// A single rate for the popup: "95 B/s", "73.7 kB/s", "512.0 kB/s".
pub fn fmt_rate(bytes_per_s: f64) -> String {
    let (v, unit) = rate_unit(bytes_per_s);
    format!("{} {unit}", number(v, unit, 0))
}

/// "↓   4.2 ↑   0.8 MB/s" for the panel: both numbers in the unit of the larger
/// one so they compare at a glance, and always the same width (5 characters
/// per number, 4 for the unit) so the panel doesn't jump.
pub fn fmt_pair(rate: Rate, down: &str, up: &str) -> String {
    let (_, unit) = rate_unit(rate.down.max(rate.up));
    let div = match unit {
        "kB/s" => 1e3,
        "MB/s" => 1e6,
        "GB/s" => 1e9,
        _ => 1.0,
    };
    // Always a space after the label: "W 883.3", never "W883.3".
    format!("{down} {} {up} {} {unit:\u{2007}>4}", number(rate.down / div, unit, 5), number(rate.up / div, unit, 5))
}

/// Same width as `fmt_pair`, before the first rate is known.
pub fn placeholder_pair(down: &str, up: &str) -> String {
    format!("{down} {:\u{2007}>5} {up} {:\u{2007}>5} {:\u{2007}>4}", "--", "--", "B/s")
}

pub fn fmt_bytes(b: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!("{:.1} GiB", b as f64 / GIB)
}

pub fn profile_label(p: &str) -> String {
    match p {
        "quiet" | "low-power" => "Silent".to_owned(),
        "balanced" => "Balanced".to_owned(),
        "performance" => "Turbo".to_owned(),
        other => other.to_owned(),
    }
}

/// Pop and Adwaita name battery icons in steps of 10%.
pub fn battery_icon(b: &Battery) -> String {
    let level = ((u32::from(b.percent.min(100)) + 5) / 10) * 10;
    if b.status == "Full" || (level == 100 && !b.charging()) {
        "battery-level-100-charged-symbolic".to_owned()
    } else if b.charging() {
        format!("battery-level-{level}-charging-symbolic")
    } else {
        format!("battery-level-{level}-symbolic")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_line_and_percent() {
        let a = parse_cpu_line("cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        let b = parse_cpu_line("cpu  150 0 150 900 0 0 0 0 0 0\n").unwrap();
        assert_eq!(a, (800, 1000));
        assert_eq!(cpu_percent(a, b), Some(50.0));
        assert_eq!(cpu_percent(b, a), None); // counter went backwards
        assert_eq!(cpu_percent(a, a), None); // no time passed
    }

    #[test]
    fn meminfo_used_is_total_minus_available() {
        let s = "MemTotal:       16000000 kB\nMemFree:  1000 kB\nMemAvailable:   12000000 kB\n";
        assert_eq!(parse_meminfo(s), Some((4_000_000 * 1024, 16_000_000 * 1024)));
    }

    #[test]
    fn net_dev_picks_named_interfaces() {
        let s = "Inter-|   Receive |  Transmit\n face |bytes packets|bytes\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n wlp0s20f3: 5000 10 0 0 0 0 0 0 700 9 0 0 0 0 0 0\ndocker0: 1 1 0 0 0 0 0 0 2 1 0 0 0 0 0 0\n";
        let m = parse_net_dev(s, &["wlp0s20f3"]);
        assert_eq!(m.len(), 1);
        assert_eq!(m["wlp0s20f3"], (5000, 700));
    }

    #[test]
    fn diskstats_whole_disks_in_bytes() {
        let s = " 259       0 nvme0n1 100 0 2000 0 50 0 4000 0 0 0 0\n 259       1 nvme0n1p1 1 0 10 0 1 0 10 0 0 0 0\n   7       0 loop0 5 0 50 0 0 0 0 0 0 0 0\n";
        let m = parse_diskstats(s, &["nvme0n1"]);
        assert_eq!(m.len(), 1);
        assert_eq!(m["nvme0n1"], (2000 * 512, 4000 * 512));
    }

    #[test]
    fn rates_ignore_new_and_reset_counters() {
        let t = Instant::now();
        let prev = Counters { at: t, values: HashMap::from([("a".into(), (100, 100)), ("b".into(), (500, 500))]) };
        let now = Counters {
            at: t + Duration::from_secs(2),
            values: HashMap::from([("a".into(), (300, 140)), ("b".into(), (10, 10)), ("c".into(), (9999, 9999))]),
        };
        assert_eq!(rate(&prev, &now), Rate { down: 100.0, up: 20.0 });
    }

    #[test]
    fn nvidia_smi_output() {
        assert_eq!(
            parse_nvidia_smi("52, 12.34, 7\n"),
            Some(NvidiaStats { temp: Some(52), watts: Some(12.34), load: Some(7) })
        );
        assert_eq!(
            parse_nvidia_smi("52, [N/A], 0\n"),
            Some(NvidiaStats { temp: Some(52), watts: None, load: Some(0) })
        );
        assert_eq!(parse_nvidia_smi(""), None);
    }

    #[test]
    fn rates() {
        // Popup: no decimals on plain bytes, one from kB/s up.
        assert_eq!(fmt_rate(95.0), "95 B/s");
        assert_eq!(fmt_rate(0.0), "0 B/s");
        assert_eq!(fmt_rate(999.0), "999 B/s");
        assert_eq!(fmt_rate(999.6), "1.0 kB/s");
        assert_eq!(fmt_rate(73_700.0), "73.7 kB/s");
        assert_eq!(fmt_rate(512_000.0), "512.0 kB/s");
        assert_eq!(fmt_rate(999_960.0), "1.0 MB/s");
        assert_eq!(fmt_rate(4_200_000.0), "4.2 MB/s");
        // Panel: same rules, fixed width.
        let sp = |s: String| s.replace('\u{2007}', " ");
        let mb = sp(fmt_pair(Rate { down: 4_200_000.0, up: 800_000.0 }, "↓", "↑"));
        assert_eq!(mb, "↓   4.2 ↑   0.8 MB/s");
        let b = sp(fmt_pair(Rate { down: 95.0, up: 0.0 }, "↓", "↑"));
        assert_eq!(b, "↓    95 ↑     0  B/s");
        let big = sp(fmt_pair(Rate { down: 512_000.0, up: 1_000.0 }, "↓", "↑"));
        assert_eq!(big, "↓ 512.0 ↑   1.0 kB/s");
        let disk = sp(fmt_pair(Rate { down: 0.0, up: 883_300.0 }, "R", "W"));
        assert_eq!(disk, "R   0.0 W 883.3 kB/s");
        let w = mb.chars().count();
        assert_eq!(b.chars().count(), w);
        assert_eq!(big.chars().count(), w);
        assert_eq!(placeholder_pair("↓", "↑").chars().count(), w);
        // Padding is figure spaces, never plain spaces (those are narrower).
        let raw = fmt_pair(Rate { down: 95.0, up: 0.0 }, "↓", "↑");
        assert!(raw.contains('\u{2007}'));
        assert_eq!(raw.matches(' ').count(), 4); // only the 4 separators
    }

    #[test]
    fn labels() {
        assert_eq!(profile_label("quiet"), "Silent");
        assert_eq!(profile_label("performance"), "Turbo");
        let b = Battery { percent: 80, status: "Not charging".into(), limit: Some(80) };
        assert_eq!(battery_icon(&b), "battery-level-80-symbolic");
        let c = Battery { percent: 47, status: "Charging".into(), limit: None };
        assert_eq!(battery_icon(&c), "battery-level-50-charging-symbolic");
    }
}
