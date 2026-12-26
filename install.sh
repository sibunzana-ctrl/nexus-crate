#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Nexus Crate installer - Copyright (C) 2026 Nexus Trading Systems
#
# Usage: sudo ./install.sh
#
# Installs (and nothing else):
#   /usr/local/libexec/nexus-crate/nexus-crate-helper   root helper (root:root 0755)
#   /usr/share/polkit-1/actions/io.github.sibunzana_ctrl.NexusCrate.policy
#   /etc/systemd/system/nexus-crate-restore.service     (enabled, not started)
#   /etc/systemd/system/nexus-crate-power.service       battery saver (enabled)
#   /etc/udev/rules.d/90-nexus-crate-power.rules        runs it on charger changes
#   /usr/local/libexec/nexus-crate/nexus-crate-session  battery saver, display part
#   /usr/local/lib/systemd/user/nexus-crate-session.service  (enabled for all users)
#   /etc/nexus-crate/                                   saved settings (state.json)
#   /usr/local/share/nexus-crate/nexus_crate.py         GUI
#   /usr/local/bin/nexus-crate                          launcher
#   /usr/local/share/applications/io.github.sibunzana_ctrl.NexusCrate.desktop
#   /usr/local/share/icons/hicolor/scalable/apps/io.github.sibunzana_ctrl.NexusCrate.svg
# and, if Rust's cargo is available, the COSMIC panel applet:
#   /usr/local/bin/nexus-crate-applet
#   /usr/local/share/applications/io.github.sibunzana_ctrl.NexusCrate.Applet.desktop
# polkit only reads actions from /usr/share/polkit-1/actions, so the policy goes there.
#
# The applet is built with cargo as the user who ran sudo, never as root. It is
# skipped (and the rest still installs) when cargo is missing, the build fails,
# or NEXUS_SKIP_APPLET=1 is set: sudo NEXUS_SKIP_APPLET=1 ./install.sh
set -eu

APP_ID=io.github.sibunzana_ctrl.NexusCrate
SRC=$(dirname "$(readlink -f "$0")")

if [ "$(id -u)" -ne 0 ]; then
    echo "Run this with sudo: sudo $0" >&2
    exit 1
fi

echo "Checking requirements..."
[ -x /usr/bin/pkexec ] || { echo "pkexec is missing: sudo apt install pkexec" >&2; exit 1; }
if ! /usr/bin/python3 -c "import gi; gi.require_version('Gtk','4.0'); gi.require_version('Adw','1'); from gi.repository import Gtk, Adw" 2>/dev/null; then
    echo "GTK4/libadwaita for Python are missing:" >&2
    echo "  sudo apt install python3-gi gir1.2-gtk-4.0 gir1.2-adw-1" >&2
    exit 1
fi

echo "Installing files..."
install -D -o root -g root -m 0755 "$SRC/helper/nexus-crate-helper" /usr/local/libexec/nexus-crate/nexus-crate-helper
install -D -o root -g root -m 0644 "$SRC/data/$APP_ID.policy"        /usr/share/polkit-1/actions/$APP_ID.policy
install -D -o root -g root -m 0644 "$SRC/data/nexus-crate-restore.service" /etc/systemd/system/nexus-crate-restore.service
install -D -o root -g root -m 0644 "$SRC/data/nexus-crate-power.service" /etc/systemd/system/nexus-crate-power.service
install -D -o root -g root -m 0644 "$SRC/data/90-nexus-crate-power.rules" /etc/udev/rules.d/90-nexus-crate-power.rules
install -D -o root -g root -m 0755 "$SRC/data/nexus-crate-session"   /usr/local/libexec/nexus-crate/nexus-crate-session
install -D -o root -g root -m 0644 "$SRC/data/nexus-crate-session.service" /usr/local/lib/systemd/user/nexus-crate-session.service
install -d -o root -g root -m 0755 /etc/nexus-crate
install -D -o root -g root -m 0644 "$SRC/nexus_crate.py"             /usr/local/share/nexus-crate/nexus_crate.py
install -D -o root -g root -m 0755 "$SRC/data/nexus-crate"           /usr/local/bin/nexus-crate
install -D -o root -g root -m 0644 "$SRC/data/$APP_ID.desktop"       /usr/local/share/applications/$APP_ID.desktop
install -D -o root -g root -m 0644 "$SRC/data/$APP_ID.svg"           /usr/local/share/icons/hicolor/scalable/apps/$APP_ID.svg

echo "Enabling the restore and battery saver services (run at boot and after resume)..."
systemctl daemon-reload
systemctl enable nexus-crate-restore.service nexus-crate-power.service
udevadm control --reload
# Battery saver does nothing until it's switched on in the app; this just
# brings it in line if it is.
systemctl start nexus-crate-power.service || true
systemctl --global enable nexus-crate-session.service
if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    systemctl --user --machine="$SUDO_USER@" daemon-reload 2>/dev/null || true
    systemctl --user --machine="$SUDO_USER@" restart nexus-crate-session.service 2>/dev/null \
        || echo "The battery saver display part starts at your next log-in."
fi

command -v gtk-update-icon-cache  >/dev/null && gtk-update-icon-cache -q -t /usr/local/share/icons/hicolor || true

# ---------------------------------------------------------- COSMIC applet ---
APPLET=0
install_applet() {
    if [ "${NEXUS_SKIP_APPLET:-0}" = 1 ]; then
        echo "Skipping the COSMIC applet (NEXUS_SKIP_APPLET=1)."
        return 0
    fi
    BUILD_USER=${SUDO_USER:-}
    if [ -z "$BUILD_USER" ] || [ "$BUILD_USER" = root ]; then
        echo "Skipping the COSMIC applet: run install.sh with sudo from your own account to build it."
        return 0
    fi
    # runuser sets HOME to the user's; ~/.cargo/bin covers rustup even when it
    # didn't add itself to ~/.profile.
    if ! runuser -u "$BUILD_USER" -- sh -lc 'PATH="$HOME/.cargo/bin:$PATH"; command -v cargo' >/dev/null 2>&1; then
        echo "Skipping the COSMIC applet: cargo not found. To build it, see \"Top-bar applet\" in README.md:"
        echo "  sudo apt install cargo build-essential pkg-config libxkbcommon-dev   (Pop!_OS 26.04)"
        echo "  or Rust from https://rustup.rs on older releases. Then run install.sh again."
        return 0
    fi
    echo "Building the COSMIC applet as $BUILD_USER (the first build takes a few minutes)..."
    if ! runuser -u "$BUILD_USER" -- sh -lc 'PATH="$HOME/.cargo/bin:$PATH"; cd "$1" && cargo build --release --locked' sh "$SRC/applet"; then
        echo "The applet build failed, so the applet was skipped. Nexus Crate itself is installed." >&2
        return 0
    fi
    install -D -o root -g root -m 0755 "$SRC/applet/target/release/nexus-crate-applet" /usr/local/bin/nexus-crate-applet
    install -D -o root -g root -m 0644 "$SRC/applet/data/$APP_ID.Applet.desktop" /usr/local/share/applications/$APP_ID.Applet.desktop
    APPLET=1
}
install_applet

command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/local/share/applications || true

echo "Done. Start \"Nexus Crate\" from your app launcher, or run: nexus-crate"
if [ "$APPLET" = 1 ]; then
    echo "Panel applet: COSMIC Settings > Desktop > Panel > Applets > Add applet > \"Nexus Crate Sensors\"."
    echo "If it is already in your panel, run: pkill -f ^/usr/local/bin/nexus-crate-applet  (the panel starts the new one)."
fi
