#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Nexus Crate uninstaller - Copyright (C) 2026 Nexus Trading Systems
#
# Usage: sudo ./uninstall.sh           remove the app, keep /etc/nexus-crate/state.json
#        sudo ./uninstall.sh --purge   also delete the saved settings
#
# Your hardware keeps whatever was last set (the firmware resets the
# charge limit to its own default on the next reboot).
set -eu

APP_ID=io.github.sibunzana_ctrl.NexusCrate

if [ "$(id -u)" -ne 0 ]; then
    echo "Run this with sudo: sudo $0 $*" >&2
    exit 1
fi

systemctl disable nexus-crate-restore.service 2>/dev/null || true
rm -f /etc/systemd/system/nexus-crate-restore.service
systemctl daemon-reload

rm -f  /usr/share/polkit-1/actions/$APP_ID.policy
rm -rf /usr/local/libexec/nexus-crate
rm -rf /usr/local/share/nexus-crate
rm -f  /usr/local/bin/nexus-crate
rm -f  /usr/local/share/applications/$APP_ID.desktop
rm -f  /usr/local/share/icons/hicolor/scalable/apps/$APP_ID.svg
rm -f  /run/nexus-crate.lock

command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/local/share/applications || true
command -v gtk-update-icon-cache  >/dev/null && gtk-update-icon-cache -q -t /usr/local/share/icons/hicolor || true

if [ "${1:-}" = "--purge" ]; then
    rm -rf /etc/nexus-crate
    echo "Nexus Crate removed, saved settings deleted."
else
    echo "Nexus Crate removed. Saved settings kept in /etc/nexus-crate (use --purge to delete)."
fi
