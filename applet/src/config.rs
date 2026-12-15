// SPDX-License-Identifier: GPL-3.0-or-later
// Nexus Crate applet - Copyright (C) 2026 Nexus Trading Systems
//! The applet's own settings, saved by cosmic-config in
//! ~/.config/cosmic/io.github.sibunzana_ctrl.NexusCrate.Applet/v1/ (no root).

use cosmic::cosmic_config::{self, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};
use serde::{Deserialize, Serialize};

pub const REFRESH_CHOICES_MS: [u32; 5] = [500, 1000, 2000, 3000, 5000];
pub const REFRESH_LABELS: [&str; 5] = ["0.5 s", "1 s", "2 s", "3 s", "5 s"];
/// Panel text size in px; 0 = Auto (the size COSMIC picks for the panel).
pub const SIZE_PX: [u16; 5] = [0, 12, 14, 16, 18];
pub const SIZE_LABELS: [&str; 5] = ["Auto", "Small", "Medium", "Large", "Extra large"];
pub const ICON_MODE_LABELS: [&str; 3] = ["Show", "Hide (text labels)", "Off (numbers only)"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconMode {
    /// Icon before each value.
    Show = 0,
    /// Short text labels (CPU, RAM, FAN...) instead of icons.
    Labels = 1,
    /// Values only, separated by "·".
    Off = 2,
}

#[derive(Debug, Clone, CosmicConfigEntry, PartialEq, Eq, Deserialize, Serialize)]
#[version = 1]
pub struct AppletConfig {
    pub show_cpu: bool,
    pub show_temp: bool,
    pub show_ram: bool,
    pub show_net: bool,
    pub show_disk: bool,
    pub show_fan: bool,
    pub show_gpu_fan: bool,
    pub show_profile: bool,
    pub show_gpu: bool,
    pub show_battery: bool,
    /// One of REFRESH_CHOICES_MS.
    pub refresh_ms: u32,
    /// Index into SIZE_PX.
    pub size: u8,
    /// IconMode as a number: 0 show, 1 text labels, 2 off.
    pub icons: u8,
    /// Empty: every physical interface. Otherwise one interface by name.
    pub net_iface: String,
}

impl Default for AppletConfig {
    fn default() -> Self {
        Self {
            show_cpu: true,
            show_temp: true,
            show_ram: true,
            show_net: true,
            show_disk: false,
            show_fan: true,
            show_gpu_fan: true,
            show_profile: true,
            show_gpu: false,
            show_battery: false,
            refresh_ms: 1000,
            size: 0,
            icons: 0,
            net_iface: String::new(),
        }
    }
}

impl AppletConfig {
    /// The refresh interval, snapped to an allowed choice in case the file was
    /// edited by hand.
    pub fn refresh_ms(&self) -> u32 {
        if REFRESH_CHOICES_MS.contains(&self.refresh_ms) { self.refresh_ms } else { 1000 }
    }

    pub fn size_index(&self) -> u8 {
        if usize::from(self.size) < SIZE_PX.len() { self.size } else { 0 }
    }

    pub fn icon_mode(&self) -> IconMode {
        match self.icons {
            1 => IconMode::Labels,
            2 => IconMode::Off,
            _ => IconMode::Show,
        }
    }

    /// None means Auto.
    pub fn size_px(&self) -> Option<u16> {
        Some(SIZE_PX[usize::from(self.size_index())]).filter(|&px| px > 0)
    }
}
