#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Nexus Crate - a lightweight Armoury Crate replacement for ASUS TUF laptops
# Copyright (C) 2026 Nexus Trading Systems
#
# This program is free software: you can redistribute it and/or modify it
# under the terms of the GNU General Public License as published by the Free
# Software Foundation, either version 3 of the License, or (at your option)
# any later version. It is distributed WITHOUT ANY WARRANTY. See the LICENSE
# file or <https://www.gnu.org/licenses/> for details.
"""Nexus Crate GUI (GTK4 + libadwaita).

It runs as your normal user. It reads sysfs directly and makes every change
through the root helper, via pkexec.
"""

import glob
import json
import os
import queue
import subprocess
import sys
import threading

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, Gtk  # noqa: E402

APP_ID = "io.github.sibunzana_ctrl.NexusCrate"
VERSION = "1.1.1"
HELPER = "/usr/local/libexec/nexus-crate/nexus-crate-helper"
PKEXEC = "/usr/bin/pkexec"
STATE_FILE = "/etc/nexus-crate/state.json"
SAVER_FILE = "/etc/nexus-crate/battery-saver.json"
SETTINGS_FILE = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"),
                             "nexus-crate", "settings.json")
POWER_SUPPLY = "/sys/class/power_supply"

PLATFORM_PROFILE = "/sys/firmware/acpi/platform_profile"
PLATFORM_CHOICES = "/sys/firmware/acpi/platform_profile_choices"
THERMAL_POLICY = "/sys/devices/platform/asus-nb-wmi/throttle_thermal_policy"
KBD_DIR = "/sys/class/leds/asus::kbd_backlight"
PANEL_OD_PATHS = (
    "/sys/class/firmware-attributes/asus-armoury/attributes/panel_overdrive/current_value",
    "/sys/devices/platform/asus-nb-wmi/panel_od",
)
S76_BUS = ("com.system76.PowerDaemon", "/com/system76/PowerDaemon", "com.system76.PowerDaemon")

FAN_LABELS = {"quiet": "Silent", "balanced": "Balanced", "performance": "Turbo"}
THERMAL_TO_FAN = {"0": "balanced", "1": "performance", "2": "quiet"}
S76_TO_FAN = {"Battery": "quiet", "Balanced": "balanced", "Performance": "performance"}
CHARGE_LIMITS = (60, 80)
RGB_MODES = (("static", "Static"), ("breathing", "Breathing"),
             ("cycle", "Colour cycle"), ("strobe", "Strobe"))
RGB_SPEEDS = (("slow", "Slow"), ("medium", "Medium"), ("fast", "Fast"))
GPU_MODES = (("integrated", "Integrated"), ("hybrid", "Hybrid"),
             ("nvidia", "NVIDIA"), ("compute", "Compute"))
# Battery saver options: (key, title, subtitle, on until changed). Same keys
# and defaults as BATTERY_OPTIONS in the helper.
SAVER_OPTIONS = (
    ("pci_pm", "Idle PCI devices sleep",
     "The NVMe drive, Wi-Fi, Ethernet and chipset parts that don't manage their own power", True),
    ("usb_autosuspend", "Idle USB devices sleep", "Never mice or keyboards", True),
    ("audio_ps", "Sound chip sleeps when silent", "After 1 second. Can cause a faint click", True),
    ("wifi_ps", "Wi-Fi power save", "Can add a little network delay", True),
    ("epp", "CPU prefers saving power", "Energy preference balance_power instead of "
     "balance_performance. Saved nothing at idle in testing", False),
    ("fan_silent", "Silent fan profile", "Runs a little warmer", True),
    ("kbd_off", "Keyboard light off", "", True),
    ("turbo_off", "CPU turbo off", "Slower bursts. The firmware already limits the CPU on battery",
     False),
    ("refresh_60", "Screen at 60 Hz", "Instead of the usual rate. Changes in your session, "
     "no root", True),
    ("applet_slow", "Panel applet refreshes every 5 seconds", "", False),
)

GPU_HELP = {
    "integrated": "Intel graphics only, NVIDIA powered off. Best battery life.",
    "hybrid": "Intel drives the screen and NVIDIA runs apps on demand.",
    "nvidia": "NVIDIA drives everything. Best performance, worst battery life.",
    "compute": "Intel drives the screen and NVIDIA is kept for CUDA and compute work only.",
}


def read(path):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return None


def read_int(path):
    try:
        return int(read(path))
    except (TypeError, ValueError):
        return None


def find_hwmon(name):
    for d in sorted(glob.glob("/sys/class/hwmon/hwmon*")):
        if read(d + "/name") == name:
            return d
    return None


def find_nvidia_gpu():
    for d in sorted(glob.glob("/sys/bus/pci/devices/*")):
        if read(d + "/vendor") == "0x10de" and (read(d + "/class") or "").startswith("0x03"):
            return d
    return None


def load_json(path):
    try:
        with open(path) as f:
            data = json.load(f)
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def load_state():
    return load_json(STATE_FILE)


def on_battery():
    """True when no mains supply is online."""
    mains = [read(d + "/online") == "1" for d in glob.glob(POWER_SUPPLY + "/*")
             if read(d + "/type") == "Mains"]
    return bool(mains) and not any(mains)


def saver_settings(state):
    cfg = state.get("battery_saver") if isinstance(state.get("battery_saver"), dict) else {}
    opts = cfg.get("options") if isinstance(cfg.get("options"), dict) else {}
    return (cfg.get("enabled") is True,
            {k: opts.get(k, default) is True for k, _, _, default in SAVER_OPTIONS})


def load_settings():
    return load_json(SETTINGS_FILE)


def save_settings(settings):
    os.makedirs(os.path.dirname(SETTINGS_FILE), exist_ok=True)
    tmp = SETTINGS_FILE + ".tmp"
    with open(tmp, "w") as f:
        json.dump(settings, f, indent=2)
    os.replace(tmp, SETTINGS_FILE)


class Hardware:
    """Detects which controls exist. Only those get a row in the window."""

    def __init__(self):
        if os.path.exists(PLATFORM_PROFILE):
            self.fan_choices = [c for c in (read(PLATFORM_CHOICES) or "").split() if c in FAN_LABELS]
        elif os.path.exists(THERMAL_POLICY):
            self.fan_choices = ["quiet", "balanced", "performance"]
        else:
            self.fan_choices = []
        self.battery = next(iter(sorted(glob.glob(
            "/sys/class/power_supply/BAT[0-9]/charge_control_end_threshold"))), None)
        self.kbd_max = read_int(KBD_DIR + "/max_brightness")
        self.kbd_rgb = os.path.exists(KBD_DIR + "/kbd_rgb_mode")
        self.panel_od = next((p for p in PANEL_OD_PATHS if os.path.exists(p)), None)
        self.s76 = os.access("/usr/bin/system76-power", os.X_OK)
        self.coretemp = find_hwmon("coretemp")
        self.asus_hwmon = find_hwmon("asus")
        self.nvidia = find_nvidia_gpu()
        self.nvidia_smi = "/usr/bin/nvidia-smi" if os.access("/usr/bin/nvidia-smi", os.X_OK) else None

    def fan_profile(self):
        if os.path.exists(PLATFORM_PROFILE):
            return read(PLATFORM_PROFILE)
        return THERMAL_TO_FAN.get(read(THERMAL_POLICY))


class Helper:
    """Runs helper commands one at a time, in order, off the UI thread."""

    def __init__(self):
        self.queue = queue.Queue()
        self.pending = 0
        threading.Thread(target=self._worker, daemon=True).start()

    @staticmethod
    def installed():
        return os.access(HELPER, os.X_OK)

    def run(self, args, done):
        self.pending += 1
        self.queue.put((args, done))

    def _worker(self):
        while True:
            args, done = self.queue.get()
            try:
                p = subprocess.run([PKEXEC, "--disable-internal-agent", HELPER, *args],
                                   capture_output=True, text=True, timeout=900)
                ok = p.returncode == 0
                msg = (p.stderr or p.stdout).strip()
                if p.returncode in (126, 127):
                    msg = "Not authorised by polkit"
            except (OSError, subprocess.SubprocessError) as e:
                ok, msg = False, str(e)
            GLib.idle_add(self._finish, done, ok, msg)

    def _finish(self, done, ok, msg):
        self.pending -= 1
        done(ok, msg)
        return False


class Window(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Nexus Crate",
                         default_width=560, default_height=860)
        self.hw = Hardware()
        self.helper = Helper()
        self.state = load_state()
        self.syncing = False
        self.gpu_mode = None
        self.smi_busy = False
        self.change_groups = []

        self.toasts = Adw.ToastOverlay()
        view = Adw.ToolbarView()
        header = Adw.HeaderBar()
        menu = Gio.Menu()
        menu.append("About Nexus Crate", "app.about")
        header.pack_end(Gtk.MenuButton(icon_name="open-menu-symbolic", menu_model=menu))
        view.add_top_bar(header)
        self.helper_banner = Adw.Banner(
            title="Root helper not installed. Run install.sh to enable changes.")
        self.reboot_banner = Adw.Banner(title="Graphics mode changed. Reboot to apply it.",
                                        button_label="Reboot")
        self.reboot_banner.connect("button-clicked", self.on_reboot)
        view.add_top_bar(self.helper_banner)
        view.add_top_bar(self.reboot_banner)

        self.page = Adw.PreferencesPage()
        view.set_content(self.page)
        self.toasts.set_child(view)
        self.set_content(self.toasts)

        self.settings = load_settings()
        self.build_performance()
        self.build_battery()
        self.build_battery_saver()
        self.build_keyboard()
        self.build_display()
        self.build_graphics()
        self.build_sensors()
        self.build_system()

        if not Helper.installed():
            self.helper_banner.set_revealed(True)
            for g in self.change_groups:
                g.set_sensitive(False)

        self.sync()
        self.tick()
        self.timer = GLib.timeout_add_seconds(2, self.tick)
        self.connect("close-request", self.on_close)
        self.connect("notify::is-active", lambda *_: self.is_active() and self.tick())

    def on_close(self, *_):
        GLib.source_remove(self.timer)
        return False

    # ------------------------------------------------------------ build ---

    def group(self, title, description=None, changes=True):
        g = Adw.PreferencesGroup(title=title, description=description)
        self.page.add(g)
        if changes:
            self.change_groups.append(g)
        return g

    def build_performance(self):
        self.fan_row = None
        if not self.hw.fan_choices:
            return
        g = self.group("Performance")
        self.fan_row = Adw.ComboRow(title="Fan profile",
                                    subtitle="COSMIC's power profile can also change this",
                                    model=Gtk.StringList.new(
                                        [FAN_LABELS[c] for c in self.hw.fan_choices]))
        self.fan_row.connect("notify::selected", self.on_fan)
        g.add(self.fan_row)
        self.fan_conflict = Adw.ActionRow(title="COSMIC power profile differs", visible=False)
        self.fan_conflict.add_prefix(Gtk.Image(icon_name="dialog-warning-symbolic"))
        g.add(self.fan_conflict)

    def build_battery(self):
        self.charge_switch = None
        if not self.hw.battery:
            return
        g = self.group("Battery")
        self.charge_switch = Adw.SwitchRow(
            title="Battery care limit",
            subtitle="Stop charging early to slow battery wear. Off means charge to 100%.")
        self.charge_switch.connect("notify::active", self.on_charge)
        self.charge_combo = Adw.ComboRow(
            title="Stop charging at",
            model=Gtk.StringList.new([f"{c}%" for c in CHARGE_LIMITS]))
        self.charge_combo.connect("notify::selected", self.on_charge)
        g.add(self.charge_switch)
        g.add(self.charge_combo)

    def build_battery_saver(self):
        self.saver_switch = None
        if not self.hw.battery:
            return
        g = self.group("Battery saver",
                       "Screen brightness is never changed, so your own brightness rules keep working")
        self.saver_switch = Adw.SwitchRow(
            title="Battery saver",
            subtitle="When the charger is unplugged, switch on the settings ticked below. "
                     "Everything goes back exactly when it's plugged in again.")
        self.saver_switch.connect("notify::active", self.on_saver)
        g.add(self.saver_switch)
        self.saver_status = Adw.ActionRow(title="Status", subtitle="—")
        self.saver_status.add_css_class("property")
        g.add(self.saver_status)
        self.saver_checks = {}
        for key, title, subtitle, _ in SAVER_OPTIONS:
            check = Gtk.CheckButton(valign=Gtk.Align.CENTER)
            row = Adw.ActionRow(title=title, subtitle=subtitle, activatable_widget=check)
            row.add_prefix(check)
            check.connect("toggled", self.on_saver_option, key)
            self.saver_checks[key] = (check, row, subtitle)
            g.add(row)

    def build_keyboard(self):
        self.kbd_switch = None
        self.rgb_mode = None
        if not self.hw.kbd_max:
            return
        g = self.group("Keyboard")
        self.kbd_switch = Adw.SwitchRow(title="Keyboard backlight")
        self.kbd_switch.connect("notify::active", self.on_kbd_brightness)
        self.kbd_level = Adw.SpinRow.new_with_range(1, self.hw.kbd_max, 1)
        self.kbd_level.set_title("Brightness level")
        self.kbd_level.set_subtitle(f"1 to {self.hw.kbd_max}")
        self.kbd_level.connect("notify::value", self.on_kbd_brightness)
        g.add(self.kbd_switch)
        g.add(self.kbd_level)
        if not self.hw.kbd_rgb:
            return
        rgb = self.state.get("kbd_rgb") or {}
        mode = rgb.get("mode", "static")
        color = rgb.get("color", "ffffff")
        speed = rgb.get("speed", "medium")
        self.rgb_mode = Adw.ComboRow(
            title="Lighting effect",
            subtitle="The keyboard can't report its current effect, so this shows "
                     "the last one set here",
            model=Gtk.StringList.new([label for _, label in RGB_MODES]))
        self.rgb_mode.set_selected(next((i for i, (k, _) in enumerate(RGB_MODES) if k == mode), 0))
        self.rgb_color = Gtk.ColorDialogButton(dialog=Gtk.ColorDialog(with_alpha=False),
                                               valign=Gtk.Align.CENTER)
        rgba = Gdk.RGBA()
        rgba.parse("#" + color)
        self.rgb_color.set_rgba(rgba)
        color_row = Adw.ActionRow(title="Colour", subtitle="Used by Static, Breathing and Strobe")
        color_row.add_suffix(self.rgb_color)
        self.rgb_speed = Adw.ComboRow(title="Effect speed",
                                      model=Gtk.StringList.new([label for _, label in RGB_SPEEDS]))
        self.rgb_speed.set_selected(next((i for i, (k, _) in enumerate(RGB_SPEEDS) if k == speed), 1))
        self.rgb_speed.set_sensitive(mode != "static")
        for widget, prop in ((self.rgb_mode, "selected"), (self.rgb_color, "rgba"),
                             (self.rgb_speed, "selected")):
            widget.connect(f"notify::{prop}", self.on_rgb)
        g.add(self.rgb_mode)
        g.add(color_row)
        g.add(self.rgb_speed)

    def build_display(self):
        self.od_switch = None
        if not self.hw.panel_od:
            return
        g = self.group("Display")
        self.od_switch = Adw.SwitchRow(
            title="Panel overdrive",
            subtitle="Faster pixel response, but can cause slight overshoot or ghosting")
        self.od_switch.connect("notify::active", self.on_panel_od)
        g.add(self.od_switch)

    def build_graphics(self):
        self.gpu_row = None
        if not self.hw.s76:
            return
        g = self.group("Graphics", "Switching modes takes effect after a reboot")
        self.gpu_row = Adw.ComboRow(title="GPU mode", subtitle="Reading…", sensitive=False,
                                    model=Gtk.StringList.new([label for _, label in GPU_MODES]))
        self.gpu_row.connect("notify::selected", self.on_gpu)
        g.add(self.gpu_row)
        threading.Thread(target=self.load_gpu_mode, daemon=True).start()

    def build_sensors(self):
        g = self.group("Sensors", changes=False)
        self.sensor_switch = Adw.SwitchRow(title="Live sensors", active=True)
        self.sensor_switch.connect("notify::active", lambda *_: self.tick())
        g.add(self.sensor_switch)
        self.sensor_rows = {}
        rows = []
        if self.hw.coretemp:
            rows.append(("cpu", "CPU temperature"))
        if self.hw.asus_hwmon:
            for n in (1, 2):
                label = read(f"{self.hw.asus_hwmon}/fan{n}_label")
                if label is not None or os.path.exists(f"{self.hw.asus_hwmon}/fan{n}_input"):
                    nice = {"cpu_fan": "CPU fan", "gpu_fan": "GPU fan"}.get(label, f"Fan {n}")
                    rows.append((f"fan{n}", nice))
        if self.hw.nvidia:
            rows.append(("nvidia", "NVIDIA GPU"))
        for key, title in rows:
            row = Adw.ActionRow(title=title, subtitle="—")
            row.add_css_class("property")
            self.sensor_rows[key] = row
            g.add(row)
        if self.hw.nvidia:
            self.gpu_battery_switch = Adw.SwitchRow(
                title="Read NVIDIA stats on battery",
                subtitle="Off saves power. Stats are only read while this window is in front.",
                active=self.settings.get("nvidia_stats_on_battery") is True)
            self.gpu_battery_switch.connect("notify::active", self.on_gpu_battery)
            g.add(self.gpu_battery_switch)

    def build_system(self):
        g = self.group("System")
        self.restore_switch = Adw.SwitchRow(
            title="Re-apply my settings at boot & after sleep", use_markup=False,
            subtitle="The firmware resets some settings, such as the charge limit, when it restarts")
        self.restore_switch.connect("notify::active", self.on_restore)
        g.add(self.restore_switch)

    # ------------------------------------------------------------- sync ---

    def sync(self):
        """Make every control show what the hardware reports right now."""
        if self.helper.pending:
            return
        self.syncing = True
        try:
            self.state = load_state()
            if self.fan_row:
                fan = self.hw.fan_profile()
                if fan in self.hw.fan_choices:
                    self.fan_row.set_selected(self.hw.fan_choices.index(fan))
            if self.charge_switch:
                limit = read_int(self.hw.battery)
                self.charge_switch.set_active(limit is not None and limit < 100)
                saved = self.state.get("charge")
                pick = limit if limit in CHARGE_LIMITS else saved if saved in CHARGE_LIMITS else 80
                self.charge_combo.set_selected(CHARGE_LIMITS.index(pick))
                self.charge_combo.set_sensitive(self.charge_switch.get_active())
                self.charge_combo.set_subtitle(
                    "" if limit in CHARGE_LIMITS or limit == 100 or limit is None
                    else f"Currently {limit}%, set by another tool")
            if self.kbd_switch:
                level = read_int(KBD_DIR + "/brightness") or 0
                self.kbd_switch.set_active(level > 0)
                if level > 0:
                    self.kbd_level.set_value(level)
                self.kbd_level.set_sensitive(level > 0)
            if self.od_switch:
                self.od_switch.set_active(read(self.hw.panel_od) == "1")
            self.restore_switch.set_active(self.state.get("restore", True) is True)
            if self.saver_switch:
                self.sync_saver()
        finally:
            self.syncing = False

    def sync_saver(self):
        enabled, options = saver_settings(self.state)
        self.saver_switch.set_active(enabled)
        active = load_json(SAVER_FILE).get("active") is True
        if not enabled:
            status = "Off. Nothing changes when you unplug."
        elif active:
            status = "Active: on battery, the ticked settings are applied"
        elif on_battery():
            status = "On battery, applying…"
        else:
            status = "Waiting: applies when the charger is unplugged"
        self.saver_status.set_subtitle(status)
        already = self.already_saving()
        for key, (check, row, subtitle) in self.saver_checks.items():
            check.set_active(options[key])
            note = "Already on all the time on this laptop" if key in already else ""
            row.set_subtitle(" · ".join(t for t in (subtitle, note) if t))

    def already_saving(self):
        """Options whose battery value is already set while on the charger (so
        they change nothing). Read only while battery saver is not active."""
        if load_json(SAVER_FILE).get("active") is True:
            return getattr(self, "_already", set())
        found = set()
        if (read("/sys/module/snd_hda_intel/parameters/power_save") == "1"
                and read("/sys/module/snd_hda_intel/parameters/power_save_controller") == "Y"):
            found.add("audio_ps")
        usb = []
        for d in glob.glob("/sys/bus/usb/devices/*"):
            if not os.path.exists(d + "/idVendor"):
                continue
            classes = {read(i) for i in glob.glob(d + "/*/bInterfaceClass")}
            if "03" not in classes:
                usb.append(read(d + "/power/control"))
        if usb and all(c == "auto" for c in usb):
            found.add("usb_autosuspend")
        if self._wifi_power_save_on():
            found.add("wifi_ps")
        self._already = found
        return found

    def _wifi_power_save_on(self):
        now = GLib.get_monotonic_time()
        cached = getattr(self, "_wifi_cache", None)
        if cached and now - cached[0] < 60_000_000:
            return cached[1]
        on = False
        names = [os.path.basename(os.path.dirname(w)) for w in glob.glob("/sys/class/net/*/wireless")]
        if names and os.access("/usr/sbin/iw", os.X_OK):
            try:
                out = [subprocess.run(["/usr/sbin/iw", "dev", n, "get", "power_save"],
                                      capture_output=True, text=True, timeout=3).stdout for n in names]
                on = all("Power save: on" in o for o in out)
            except (OSError, subprocess.SubprocessError):
                pass
        self._wifi_cache = (now, on)
        return on

    def tick(self):
        self.sync()
        self.check_profile_conflict()
        if self.sensor_switch.get_active():
            self.read_sensors()
        else:
            for row in self.sensor_rows.values():
                row.set_subtitle("Off")
        return True

    def check_profile_conflict(self):
        if not (self.fan_row and self.hw.s76):
            return
        try:
            bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
            reply = bus.call_sync(*S76_BUS, "GetProfile", None, GLib.VariantType("(s)"),
                                  Gio.DBusCallFlags.NONE, 500)
            s76 = reply.unpack()[0]
        except GLib.Error:
            return
        fan = self.hw.fan_profile()
        mapped = S76_TO_FAN.get(s76)
        differs = mapped is not None and mapped != fan
        self.fan_conflict.set_visible(differs)
        if differs:
            self.fan_conflict.set_subtitle(
                f"COSMIC is set to {s76}, which uses {FAN_LABELS[mapped]}. Changing COSMIC's "
                f"power profile will override the {FAN_LABELS.get(fan, fan)} fan profile set here.")

    def read_sensors(self):
        rows = self.sensor_rows
        if "cpu" in rows:
            t = read_int(self.hw.coretemp + "/temp1_input")
            rows["cpu"].set_subtitle(f"{t / 1000:.0f} °C" if t is not None else "unavailable")
        for n in (1, 2):
            if f"fan{n}" in rows:
                rpm = read_int(f"{self.hw.asus_hwmon}/fan{n}_input")
                rows[f"fan{n}"].set_subtitle(f"{rpm} RPM" if rpm is not None else "unavailable")
        if "nvidia" in rows:
            status = read(self.hw.nvidia + "/power/runtime_status")
            if status != "active":
                # Never wake a sleeping dGPU: nvidia-smi would power it up.
                rows["nvidia"].set_subtitle(f"Asleep ({status}). Not polled, to save battery")
            elif not self.is_active():
                # Polling a card that's awake can keep it awake: only while in front.
                rows["nvidia"].set_subtitle("Awake. Not polled while this window is in the background")
            elif on_battery() and not self.gpu_battery_switch.get_active():
                rows["nvidia"].set_subtitle("Awake. Not polled on battery (see the switch below)")
            elif not self.hw.nvidia_smi:
                rows["nvidia"].set_subtitle("Awake (nvidia-smi not installed)")
            elif not self.smi_busy:
                self.smi_busy = True
                threading.Thread(target=self.poll_nvidia, daemon=True).start()

    def poll_nvidia(self):
        text = "unavailable"
        try:
            p = subprocess.run([self.hw.nvidia_smi,
                                "--query-gpu=temperature.gpu,power.draw,utilization.gpu",
                                "--format=csv,noheader,nounits"],
                               capture_output=True, text=True, timeout=5)
            temp, watts, load = [v.strip() for v in p.stdout.splitlines()[0].split(",")]
            watts = f"{float(watts):.1f} W" if watts.replace(".", "", 1).isdigit() else "— W"
            text = f"{temp} °C · {watts} · {load}% load"
        except (OSError, subprocess.SubprocessError, ValueError, IndexError):
            pass

        def show():
            self.smi_busy = False
            if self.sensor_switch.get_active():
                self.sensor_rows["nvidia"].set_subtitle(text)
            return False
        GLib.idle_add(show)

    # -------------------------------------------------------- changes ---

    def change(self, args, what):
        def done(ok, msg):
            if not ok:
                self.toasts.add_toast(Adw.Toast(title=f"{what} failed: {msg or 'unknown error'}",
                                                timeout=6))
            self.sync()
        self.helper.run(args, done)

    def on_fan(self, *_):
        if self.syncing:
            return
        mode = self.hw.fan_choices[self.fan_row.get_selected()]
        self.change(["fan", mode], "Fan profile")

    def on_charge(self, *_):
        if self.syncing:
            return
        on = self.charge_switch.get_active()
        self.charge_combo.set_sensitive(on)
        limit = CHARGE_LIMITS[self.charge_combo.get_selected()] if on else 100
        self.change(["charge", str(limit)], "Battery limit")

    def on_kbd_brightness(self, *_):
        if self.syncing:
            return
        on = self.kbd_switch.get_active()
        self.kbd_level.set_sensitive(on)
        level = int(self.kbd_level.get_value()) if on else 0
        self.change(["kbd-brightness", str(level)], "Keyboard backlight")

    def on_rgb(self, *_):
        if self.syncing:
            return
        mode = RGB_MODES[self.rgb_mode.get_selected()][0]
        speed = RGB_SPEEDS[self.rgb_speed.get_selected()][0]
        self.rgb_speed.set_sensitive(mode != "static")
        c = self.rgb_color.get_rgba()
        color = "".join(f"{round(max(0.0, min(1.0, v)) * 255):02x}" for v in (c.red, c.green, c.blue))
        self.change(["kbd-rgb", mode, color, speed], "Keyboard lighting")

    def on_panel_od(self, *_):
        if self.syncing:
            return
        self.change(["panel-od", "1" if self.od_switch.get_active() else "0"], "Panel overdrive")

    def on_saver(self, *_):
        if self.syncing:
            return
        self.change(["battery-saver", "on" if self.saver_switch.get_active() else "off"],
                    "Battery saver")

    def on_saver_option(self, check, key):
        if self.syncing:
            return
        self.change(["battery-saver-option", key, "on" if check.get_active() else "off"],
                    "Battery saver option")

    def on_gpu_battery(self, row, _pspec):
        self.settings["nvidia_stats_on_battery"] = row.get_active()
        try:
            save_settings(self.settings)
        except OSError as e:
            self.toasts.add_toast(Adw.Toast(title=f"Couldn't save the setting: {e}", timeout=6))
        self.tick()

    def on_restore(self, *_):
        if self.syncing:
            return
        self.change(["restore-on-boot", "on" if self.restore_switch.get_active() else "off"],
                    "Restore setting")

    # ------------------------------------------------------------- GPU ---

    def load_gpu_mode(self):
        mode = None
        try:
            bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
            reply = bus.call_sync(*S76_BUS, "GetGraphics", None, GLib.VariantType("(s)"),
                                  Gio.DBusCallFlags.NONE, 5000)
            mode = reply.unpack()[0]
        except GLib.Error:
            pass
        GLib.idle_add(self.show_gpu_mode, mode)

    def show_gpu_mode(self, mode):
        keys = [k for k, _ in GPU_MODES]
        self.gpu_mode = mode
        self.syncing = True
        if mode in keys:
            self.gpu_row.set_selected(keys.index(mode))
            self.gpu_row.set_subtitle(GPU_HELP[mode])
            self.gpu_row.set_sensitive(Helper.installed())
        else:
            self.gpu_row.set_subtitle(f"Couldn't read the mode ({mode or 'system76-power not responding'})")
        self.syncing = False
        return False

    def on_gpu(self, *_):
        if self.syncing:
            return
        key, label = GPU_MODES[self.gpu_row.get_selected()]
        if key == self.gpu_mode:
            return
        dialog = Adw.AlertDialog(
            heading=f"Switch to {label} graphics?",
            body=f"{GPU_HELP[key]}\n\nThis can take a minute, and you need to reboot "
                 "before it takes effect.")
        dialog.add_response("cancel", "Cancel")
        dialog.add_response("switch", "Switch")
        dialog.set_response_appearance("switch", Adw.ResponseAppearance.SUGGESTED)
        dialog.set_close_response("cancel")
        dialog.connect("response", self.on_gpu_response, key, label)
        dialog.present(self)

    def on_gpu_response(self, _dialog, response, key, label):
        if response != "switch":
            self.show_gpu_mode(self.gpu_mode)
            return
        self.gpu_row.set_sensitive(False)
        self.gpu_row.set_subtitle(f"Switching to {label}…")

        def done(ok, msg):
            if ok:
                self.reboot_banner.set_revealed(True)
                self.show_gpu_mode(key)
                self.gpu_row.set_subtitle(f"{GPU_HELP[key]} Reboot needed.")
            else:
                self.toasts.add_toast(Adw.Toast(title=f"GPU switch failed: {msg}", timeout=8))
                self.show_gpu_mode(self.gpu_mode)
        self.helper.run(["gpu", key], done)

    def on_reboot(self, *_):
        bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
        bus.call("org.freedesktop.login1", "/org/freedesktop/login1",
                 "org.freedesktop.login1.Manager", "Reboot", GLib.Variant("(b)", (True,)),
                 None, Gio.DBusCallFlags.NONE, -1, None, None)


class App(Adw.Application):
    def __init__(self):
        super().__init__(application_id=APP_ID, flags=Gio.ApplicationFlags.DEFAULT_FLAGS)
        about = Gio.SimpleAction(name="about")
        about.connect("activate", self.on_about)
        self.add_action(about)

    def do_activate(self):
        win = self.get_active_window() or Window(self)
        win.present()

    def on_about(self, *_):
        Adw.AboutDialog(
            application_name="Nexus Crate", application_icon=APP_ID, version=VERSION,
            developer_name="Nexus Trading Systems",
            comments="A lightweight Armoury Crate replacement for ASUS TUF laptops on Linux.\n"
                     "Not affiliated with ASUS.",
            license_type=Gtk.License.GPL_3_0,
            website="https://github.com/sibunzana-ctrl/nexus-crate",
        ).present(self.get_active_window())


def main():
    if os.geteuid() == 0:
        print("Don't run Nexus Crate as root. Changes go through its pkexec helper.",
              file=sys.stderr)
        return 1
    return App().run(sys.argv)


if __name__ == "__main__":
    sys.exit(main())
