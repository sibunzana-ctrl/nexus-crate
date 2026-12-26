// SPDX-License-Identifier: GPL-3.0-or-later
// Nexus Crate applet - Copyright (C) 2026 Nexus Trading Systems
//! COSMIC panel applet: CPU, RAM, network, disk, fans, fan profile, NVIDIA
//! and battery at a glance. Read-only: no root, no writes, and the NVIDIA GPU
//! is only queried when it is already awake.

mod app;
mod config;
mod saver;
mod sensors;

fn main() -> cosmic::iced::Result {
    if std::env::args().nth(1).as_deref() == Some("--dump") {
        dump();
        return Ok(());
    }
    cosmic::applet::run::<app::NexusApplet>(())
}

/// `nexus-crate-applet --dump`: print one set of readings and exit. For
/// checking a new laptop model, and for bug reports. Never wakes the GPU.
fn dump() {
    use sensors::*;
    let hw = Hardware::detect();
    let mut s = Sampler::new();
    let want = Want::all();
    s.sample(&hw, &want, "");
    std::thread::sleep(std::time::Duration::from_secs(1));
    let r = s.sample(&hw, &want, "");
    println!("nexus-crate-applet {}", env!("CARGO_PKG_VERSION"));
    println!("cpu_percent  {:?}", r.cpu_percent.map(|v| (v * 10.0).round() / 10.0));
    println!("cpu_temp     {:?}", r.cpu_temp);
    println!("ram          {:?}", r.ram.map(|(u, t)| format!("{} / {}", fmt_bytes(u), fmt_bytes(t))));
    // Figure spaces (the panel's digit-wide padding) print as plain spaces here.
    let plain = |s: String| s.replace('\u{2007}', " ");
    println!("net          {:?}", r.net.map(|n| plain(fmt_pair(n, "↓", "↑"))));
    println!(
        "interfaces   {:?}",
        s.interfaces.iter().map(|i| format!("{}{}", i.name, if i.physical { "" } else { " (virtual)" })).collect::<Vec<_>>()
    );
    println!("disk         {:?}", r.disk.map(|d| plain(fmt_pair(d, "R", "W"))));
    println!("fans         {:?}", r.fans);
    println!("profile      {:?}", r.profile);
    println!("battery      {:?}", r.battery);
    let status = hw.gpu_status();
    println!("nvidia       {}", match &status {
        None => "none".to_owned(),
        Some(s) => format!("runtime_status={s} (not queried by --dump)"),
    });
}
