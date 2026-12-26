// SPDX-License-Identifier: GPL-3.0-or-later
// Nexus Crate applet - battery saver status (read-only)
//
// Reads what the root helper writes: /etc/nexus-crate/state.json (the switch
// and its options) and /etc/nexus-crate/battery-saver.json (whether the
// battery settings are applied right now). Both are small, world-readable
// JSON files. Nothing is ever written.

use std::fs;

const STATE_FILE: &str = "/etc/nexus-crate/state.json";
const SAVER_FILE: &str = "/etc/nexus-crate/battery-saver.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saver {
    /// The Battery saver switch in Nexus Crate.
    pub enabled: bool,
    /// The battery settings are applied (on battery, switch on).
    pub active: bool,
    /// The "Panel applet refreshes every 5 seconds" option.
    pub applet_slow: bool,
}

fn json(path: &str) -> serde_json::Value {
    fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

impl Saver {
    pub fn read() -> Self {
        Self::from_values(&json(STATE_FILE), &json(SAVER_FILE))
    }

    fn from_values(state: &serde_json::Value, saver: &serde_json::Value) -> Self {
        let cfg = &state["battery_saver"];
        let enabled = cfg["enabled"].as_bool() == Some(true);
        Self {
            enabled,
            active: enabled && saver["active"].as_bool() == Some(true),
            // Off until switched on, as in the helper.
            applet_slow: cfg["options"]["applet_slow"].as_bool() == Some(true),
        }
    }

    pub fn label(&self) -> &'static str {
        match (self.enabled, self.active) {
            (false, _) => "Off",
            (true, true) => "Active",
            (true, false) => "On, applies on battery",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_helper_files() {
        let none = Saver::from_values(&serde_json::Value::Null, &serde_json::Value::Null);
        assert_eq!(none, Saver::default());
        assert_eq!(none.label(), "Off");

        let state = json!({"battery_saver": {"enabled": true, "options": {"applet_slow": true}}});
        let waiting = Saver::from_values(&state, &json!({"active": false}));
        assert_eq!(waiting, Saver { enabled: true, active: false, applet_slow: true });
        assert_eq!(waiting.label(), "On, applies on battery");

        let active = Saver::from_values(&state, &json!({"active": true}));
        assert!(active.active);
        assert_eq!(active.label(), "Active");

        // A stale "active" with the switch off counts as off.
        let off = Saver::from_values(&json!({"battery_saver": {"enabled": false}}), &json!({"active": true}));
        assert!(!off.active);
    }
}
