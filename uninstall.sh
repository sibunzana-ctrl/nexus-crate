#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Nexus Crate uninstaller - Copyright (C) 2026 Nexus Trading Systems
#
# Usage: sudo ./uninstall.sh           remove the app and panel applet, keep settings
#        sudo ./uninstall.sh --purge   also delete the saved settings (/etc/nexus-crate,
#                                      and the applet, window and display settings of the
#                                      user running sudo)
#
# Remove "Nexus Crate Sensors" from your panel first (COSMIC Settings > Desktop >
# Panel > Applets), or the panel keeps an empty slot for it.
#
# Your hardware keeps whatever was last set (the firmware resets the
# charge limit to its own default on the next reboot).
set -eu

APP_ID=io.github.sibunzana_ctrl.NexusCrate

if [ "$(id -u)" -ne 0 ]; then
    echo "Run this with sudo: sudo $0 $*" >&2
    exit 1
fi

# Put back anything battery saver changed (the display part follows within a second).
if grep -q '"active": true' /etc/nexus-crate/battery-saver.json 2>/dev/null; then
    echo "Battery saver is active: putting the saved settings back first..."
    /usr/local/libexec/nexus-crate/nexus-crate-helper battery-saver off || true
    sleep 2
fi
systemctl --global disable nexus-crate-session.service 2>/dev/null || true
if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    systemctl --user --machine="$SUDO_USER@" stop nexus-crate-session.service 2>/dev/null || true
fi
rm -f /usr/local/lib/systemd/user/nexus-crate-session.service
rm -f /etc/udev/rules.d/90-nexus-crate-power.rules
udevadm control --reload 2>/dev/null || true
systemctl disable nexus-crate-restore.service nexus-crate-power.service 2>/dev/null || true
rm -f /etc/systemd/system/nexus-crate-restore.service /etc/systemd/system/nexus-crate-power.service
systemctl daemon-reload

rm -f  /usr/share/polkit-1/actions/$APP_ID.policy
rm -rf /usr/local/libexec/nexus-crate
rm -rf /usr/local/share/nexus-crate
rm -f  /usr/local/bin/nexus-crate
rm -f  /usr/local/share/applications/$APP_ID.desktop
rm -f  /usr/local/share/icons/hicolor/scalable/apps/$APP_ID.svg
rm -f  /run/nexus-crate.lock
rm -f  /usr/local/bin/nexus-crate-applet
rm -f  /usr/local/share/applications/$APP_ID.Applet.desktop
pkill -f "^/usr/local/bin/nexus-crate-applet" 2>/dev/null || true

command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/local/share/applications || true
command -v gtk-update-icon-cache  >/dev/null && gtk-update-icon-cache -q -t /usr/local/share/icons/hicolor || true

if [ "${1:-}" = "--purge" ]; then
    rm -rf /etc/nexus-crate
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
        USER_HOME=$(getent passwd "$SUDO_USER" | cut -d: -f6)
        [ -n "$USER_HOME" ] && rm -rf "$USER_HOME/.config/cosmic/$APP_ID.Applet" \
            "$USER_HOME/.config/nexus-crate" "$USER_HOME/.local/state/nexus-crate"
    fi
    echo "Nexus Crate removed, saved settings deleted."
else
    echo "Nexus Crate removed. Saved settings kept in /etc/nexus-crate (use --purge to delete)."
fi
