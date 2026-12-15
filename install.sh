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
#   /etc/nexus-crate/                                   saved settings (state.json)
#   /usr/local/share/nexus-crate/nexus_crate.py         GUI
#   /usr/local/bin/nexus-crate                          launcher
#   /usr/local/share/applications/io.github.sibunzana_ctrl.NexusCrate.desktop
#   /usr/local/share/icons/hicolor/scalable/apps/io.github.sibunzana_ctrl.NexusCrate.svg
# polkit only reads actions from /usr/share/polkit-1/actions, so the policy goes there.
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
install -d -o root -g root -m 0755 /etc/nexus-crate
install -D -o root -g root -m 0644 "$SRC/nexus_crate.py"             /usr/local/share/nexus-crate/nexus_crate.py
install -D -o root -g root -m 0755 "$SRC/data/nexus-crate"           /usr/local/bin/nexus-crate
install -D -o root -g root -m 0644 "$SRC/data/$APP_ID.desktop"       /usr/local/share/applications/$APP_ID.desktop
install -D -o root -g root -m 0644 "$SRC/data/$APP_ID.svg"           /usr/local/share/icons/hicolor/scalable/apps/$APP_ID.svg

echo "Enabling the restore service (runs at boot and after resume)..."
systemctl daemon-reload
systemctl enable nexus-crate-restore.service

command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/local/share/applications || true
command -v gtk-update-icon-cache  >/dev/null && gtk-update-icon-cache -q -t /usr/local/share/icons/hicolor || true

echo "Done. Start \"Nexus Crate\" from your app launcher, or run: nexus-crate"
