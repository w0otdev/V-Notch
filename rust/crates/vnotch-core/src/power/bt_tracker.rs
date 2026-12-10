//! Pure safe Bluetooth AEP connected-device tracker and restart backoff state machine.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::battery::{
    BluetoothDeviceType, MAX_BT_CONSECUTIVE_RESTARTS, compute_bt_restart_delay_ms,
    detect_bluetooth_device_type, extract_bluetooth_name_start_utf8,
};

/// Snapshot of one connected AEP Bluetooth device tracked by [`BluetoothWatcherTracker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedBtDevice {
    /// WinRT AEP device identifier.
    pub id: String,
    /// Resolved friendly display name.
    pub name: String,
    /// Classified peripheral category (`0..=6`).
    pub device_type: BluetoothDeviceType,
}

/// Pure safe state machine replacing C# `BluetoothMonitorService` device & enumeration tracking.
#[derive(Debug, Default)]
pub struct BluetoothWatcherTracker {
    known_devices: HashMap<String, ConnectedBtDevice>,
    initial_enumeration_complete: bool,
    consecutive_restarts: u32,
}

impl BluetoothWatcherTracker {
    /// Creates an empty, un-enumerated Bluetooth watcher tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears tracked devices and initial enumeration flag, optionally resetting restart backoff.
    pub fn reset(&mut self, reset_restarts: bool) {
        self.known_devices.clear();
        self.initial_enumeration_complete = false;
        if reset_restarts {
            self.consecutive_restarts = 0;
        }
    }

    /// Returns `true` once the initial WinRT enumeration pass has completed.
    #[must_use]
    pub const fn is_initial_enumeration_complete(&self) -> bool {
        self.initial_enumeration_complete
    }

    /// Marks initial enumeration complete and resets consecutive restart count to `0`.
    pub const fn on_enumeration_completed(&mut self) {
        self.initial_enumeration_complete = true;
        self.consecutive_restarts = 0;
    }

    /// Records a newly added connected device; returns `Some` only after initial enumeration.
    pub fn on_added(&mut self, id: &str, raw_name: &str) -> Option<ConnectedBtDevice> {
        if id.is_empty() || raw_name.trim().is_empty() || self.known_devices.contains_key(id) {
            return None;
        }
        let dev = ConnectedBtDevice {
            id: id.to_owned(),
            name: raw_name.to_owned(),
            device_type: detect_bluetooth_device_type(raw_name),
        };
        self.known_devices.insert(dev.id.clone(), dev.clone());
        self.initial_enumeration_complete.then_some(dev)
    }

    /// Removes a disconnected device; returns `Some` only after initial enumeration.
    pub fn on_removed(&mut self, id: &str) -> Option<ConnectedBtDevice> {
        let removed = self.known_devices.remove(id)?;
        self.initial_enumeration_complete.then_some(removed)
    }

    /// Applies a `DeviceInformationUpdate` (`IsConnected` transition), returning `(connected, device)` when publishable.
    pub fn on_updated(
        &mut self,
        id: &str,
        is_connected: Option<bool>,
        display_name: Option<&str>,
    ) -> Option<(bool, ConnectedBtDevice)> {
        let connected = is_connected?;
        if !connected {
            return self.on_removed(id).map(|d| (false, d));
        }
        if self.known_devices.contains_key(id) {
            return None;
        }
        let fallback = id
            .get(extract_bluetooth_name_start_utf8(id)..)
            .unwrap_or(id);
        let resolved_name = display_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback);
        let name = if resolved_name.trim().is_empty() {
            id
        } else {
            resolved_name
        };
        self.on_added(id, name).map(|d| (true, d))
    }

    /// Computes and consumes the next exponential backoff restart delay in milliseconds, or `None` at cap.
    pub fn next_restart_delay_ms(&mut self) -> Option<u64> {
        if self.consecutive_restarts >= MAX_BT_CONSECUTIVE_RESTARTS {
            return None;
        }
        let attempt = i32::try_from(self.consecutive_restarts).unwrap_or(i32::MAX);
        self.consecutive_restarts += 1;
        Some(compute_bt_restart_delay_ms(attempt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_initial_enumeration_and_emits_transitions_after_completion() {
        let mut t = BluetoothWatcherTracker::new();
        assert!(t.on_added("A", "Sony WH-1000XM5").is_none());
        t.on_enumeration_completed();
        let removed_a = t.on_removed("A");
        assert!(removed_a.is_some());
        let added_b = t.on_added("B", "JBL Flip 6");
        assert!(added_b.is_some());
        assert!(t.on_added("B", "Duplicate").is_none());
        assert!(t.on_removed("B").is_some());
        assert!(t.on_removed("B").is_none());
    }

    #[test]
    fn exponential_restart_backoff_caps_and_resets_on_enumeration_complete() {
        let mut t = BluetoothWatcherTracker::new();
        let delays: Vec<u64> = (0..MAX_BT_CONSECUTIVE_RESTARTS)
            .filter_map(|_| t.next_restart_delay_ms())
            .collect();
        assert_eq!(delays, vec![500, 1000, 2000, 4000, 8000]);
        assert!(t.next_restart_delay_ms().is_none());
        t.on_enumeration_completed();
        assert_eq!(t.next_restart_delay_ms(), Some(500));
    }
}
