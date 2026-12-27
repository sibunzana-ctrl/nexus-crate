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
- **Battery saver:** battery settings of your choice while the charger is out, put back exactly
  when it's plugged in. See [Battery saver](#battery-saver).
- **Top-bar applet (COSMIC):** live sensors in the panel. See [Top-bar applet](#top-bar-applet).

## Battery saver

When the charger is unplugged, Nexus Crate switches on the battery settings
you've ticked. When it's plugged in again, it puts back exactly what was there
before. It is off until you switch it on in the app's **Battery saver**
section, and each setting has its own checkbox:

| Setting | Default |
|---|---|
| Idle PCI devices sleep (only those that don't manage their own power; never the NVIDIA card) | on |
| Idle USB devices sleep (never mice or keyboards) | on |
| Sound chip sleeps when silent | on |
| Wi-Fi power save | on |
| Silent fan profile | on |
| Keyboard light off | on |
| Screen at 60 Hz (built-in screen only) | on |
| CPU energy preference `balance_power` | off |
| CPU turbo off | off |
| Panel applet refreshes every 5 seconds | off |

Screen brightness is never changed, so your own brightness rules keep working.
If you change the fan profile or keyboard light yourself while on battery,
your choice is kept, also after you plug in. The app shows "Already on all the
time on this laptop" for settings your system already uses on the charger.

**What it saves:** on the test laptop (below), keeping the NVIDIA card asleep
is the biggest saving: about 10 W with it asleep against about 15 W awake, on
battery at idle. Nexus Crate never wakes it. Total idle draw also fell over
the test from 16 W to 9 W, but part of that drift isn't explained. At idle,
no single setting above saved a measurable amount on its own, and the CPU
energy preference read slightly worse. Silent
lowers the CPU power limits (from 80/105 W to 35/65 W on the test laptop), so
it may save power under load, but that hasn't been measured.

Switching the fan profile goes through the laptop's firmware, which wakes the
NVIDIA card for about 20 seconds. With Silent ticked that happens once at
unplug and once when you plug in.

It works at boot, after resume, and after a reboot on battery: the values to
put back are saved, with the boot they belong to, in
`/etc/nexus-crate/battery-saver.json`.

## Top-bar applet

![Nexus Crate Sensors popup](docs/applet.png)

**For the COSMIC desktop only.** The main Nexus Crate app works on any desktop.

A native COSMIC panel applet, **Nexus Crate Sensors**, built with libcosmic. It
replaces a general system monitor: CPU, memory, network and disk, plus what
those don't show on an ASUS laptop, which is both fans, the fan profile and the
NVIDIA GPU.

**In the panel**, in the same font and colour as the clock and the other stock
applets, with numbers that keep a steady width so the panel doesn't jump. The
**Icons** setting picks the style: **Show** (a small icon, a little dimmer than
the number), **Hide** (short text labels such as CPU, RAM, FAN) or **Off**
(numbers only, separated by ·). Each item can be switched on or off:

| Item | Default |
|---|---|
| CPU usage %, CPU temperature, memory % | on |
| Network download/upload (e.g. `↓ 4.2 ↑ 0.8 MB/s`) | on |
| CPU fan RPM, GPU fan RPM, fan profile | on |
| Disk read/write | off |
| GPU temperature (shows "asleep" instead of waking the GPU) | off |
| Battery % | off |

**The popup** has two views. **Sensors** shows CPU, memory (used/total),
network, disk, both fans, the fan profile, NVIDIA temperature, power and load,
battery, charge limit and battery saver status, and an **Open Nexus Crate** button. **Settings** has
the icon style, the text size (Auto, Small, Medium, Large, Extra large), the refresh interval
(0.5 to 5 s, default 1 s), the network interface (default: every physical
interface; loopback and virtual ones are left out), and the panel switches.
Settings are saved per user with cosmic-config, in
`~/.config/cosmic/io.github.sibunzana_ctrl.NexusCrate.Applet/`.

It is read-only: it reads sysfs, hwmon and `/proc`, needs no root, and changes
nothing. It never wakes a sleeping NVIDIA GPU, or keeps an awake one busy:
`nvidia-smi` runs only when the GPU is already awake, at most every 3 seconds,
and only while the GPU temperature item is shown, or while the popup is open
on the charger. The main app reads NVIDIA stats only while its window is in
front, and on battery only if you switch that on in its Sensors section.

**Add it to the panel:** COSMIC Settings > Desktop > Panel > Applets >
**Add applet** > **Nexus Crate Sensors**, then drag it where you want it.

**Building:** `install.sh` builds the applet with `cargo` as your own user,
never as root. It needs Rust 1.93 or newer and these packages:

```sh
sudo apt install cargo build-essential pkg-config libxkbcommon-dev
```

apt's `cargo` is new enough on Pop!_OS 26.04. Older releases ship a Rust older
than 1.93, so install Rust with [rustup](https://rustup.rs) there instead (and
leave `cargo` out of the apt command). `install.sh` finds rustup's
`~/.cargo/bin` too. The first build takes a few minutes.

If cargo is missing or the build fails, the applet is skipped and the rest of
Nexus Crate still installs. To skip it on purpose:
`sudo NEXUS_SKIP_APPLET=1 ./install.sh`. After an update, restart it with
`pkill -f ^/usr/local/bin/nexus-crate-applet` (the panel starts the new one).

For a bug report on another model, `nexus-crate-applet --dump` prints one set
of readings (it never wakes the GPU).

## How it works

The app runs as your normal user and reads sysfs directly. Every change goes
through one root helper, `nexus-crate-helper`, via `pkexec`. The helper accepts
a fixed list of commands and values, writes only to fixed sysfs files, and
reads each value back to confirm it. Your settings are saved in
`/etc/nexus-crate/state.json`.

The polkit policy lets the active local session run the helper without a
password. Remote and inactive sessions must give an admin password.

Battery saver runs the same helper from `nexus-crate-power.service`, which a
udev rule starts whenever the charger is plugged in or out, and which also
runs at boot and after resume. The 60 Hz setting is changed in your own
session by a small user service, `nexus-crate-session`, without root.

## Requirements

- An ASUS laptop using the `asus-nb-wmi` kernel driver
- `python3-gi`, `gir1.2-gtk-4.0`, `gir1.2-adw-1` and `pkexec`
- `system76-power` for GPU mode (optional; without it the GPU row is hidden)
- For the COSMIC top-bar applet only (optional; skipped without them): Rust 1.93 or newer,
  `build-essential`, `pkg-config` and `libxkbcommon-dev`. See [Top-bar applet](#top-bar-applet)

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
sudo ./uninstall.sh --purge   # also deletes /etc/nexus-crate and your applet, window and display settings
```

If battery saver is active, `uninstall.sh` puts the saved settings back first.

Remove **Nexus Crate Sensors** from your panel first (COSMIC Settings > Desktop >
Panel > Applets), or the panel keeps an empty slot for it.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
