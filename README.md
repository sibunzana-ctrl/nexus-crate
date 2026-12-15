# Nexus Crate

A lightweight Armoury Crate replacement for ASUS TUF laptops on Linux.
GTK4 + libadwaita. Not affiliated with ASUS.

![Nexus Crate](docs/screenshot.png)

## Quick install

```sh
git clone https://github.com/sibunzana-ctrl/nexus-crate.git
cd nexus-crate
sudo ./install.sh
```

`install.sh` checks for GTK4, libadwaita and pkexec, and tells you what to install if any are missing.

**Update:** `git pull && sudo ./install.sh` (from the `nexus-crate` folder).

**Uninstall:** `sudo ./uninstall.sh`. See [Uninstall](#uninstall).

## What it does

- **Fan profile:** Silent, Balanced or Turbo
- **Battery care limit:** stop charging at 60% or 80%, or switch it off to charge to 100%
- **Keyboard:** backlight level, plus RGB effect (Static, Breathing, Colour cycle, Strobe), colour and speed
- **Panel overdrive:** on or off
- **GPU mode:** Integrated, Hybrid, NVIDIA or Compute, through `system76-power`; takes effect after a reboot
- **Live sensors:** CPU temperature, fan speeds, and NVIDIA temperature, power and load
- **Re-apply my settings:** ASUS firmware resets the charge limit when the laptop restarts.
  A small systemd service puts your saved settings back at boot and after resume.

## How it works

The app runs as your normal user and reads sysfs directly. Every change goes
through one root helper, `nexus-crate-helper`, via `pkexec`. The helper accepts
a fixed list of commands and values, writes only to fixed sysfs files, and
reads each value back to confirm it. Your settings are saved in
`/etc/nexus-crate/state.json`.

The polkit policy lets the active local session run the helper without a
password. Remote and inactive sessions must give an admin password.

## Requirements

- An ASUS laptop using the `asus-nb-wmi` kernel driver
- `python3-gi`, `gir1.2-gtk-4.0`, `gir1.2-adw-1` and `pkexec`
- `system76-power` for GPU mode (optional; without it the GPU row is hidden)

Tested on an ASUS TUF Gaming F17 (FX706HC) running Pop!_OS 26.04 LTS with COSMIC.

## Install

```sh
sudo ./install.sh
```

Then start **Nexus Crate** from your app launcher, or run `nexus-crate`.
`install.sh` lists every file it installs at the top.

## Uninstall

```sh
sudo ./uninstall.sh           # keeps your saved settings
sudo ./uninstall.sh --purge   # also deletes /etc/nexus-crate
```

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
