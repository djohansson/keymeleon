//! The brain of Keymeleon. Pure Rust, no Windows calls, so it can be unit-tested anywhere.
//!
//! Rust notes for a C# developer:
//! * `struct` + `impl` is roughly a class; there is no inheritance.
//! * `Option<T>` replaces null: a value is either `Some(x)` or `None`, and the compiler makes you handle both.
//! * `&mut self` means "this method may modify the object"; `&self` is read-only access.

use std::collections::HashMap;

/// A keyboard layout handle (a Windows HKL) stored as a plain integer so it can be hashed and saved.
pub type Layout = isize;

/// How long after our own switch request we keep ignoring "unexpected" layout readings.
const PENDING_GRACE_MS: u64 = 1500;
/// After the taskbar or language flyout had focus, a layout change is treated as the user's choice.
const SHELL_GRACE_MS: u64 = 3000;
/// Device-arrival notifications right after startup are just Windows listing what is already there.
const STARTUP_QUIET_MS: u64 = 3000;
/// Injected keys (Parsec, RDP, but also password-manager autotype or AutoHotkey) only count as
/// "a remote keyboard" when no physical keyboard has been used for this long.
const INJECTED_IDLE_MS: u64 = 30_000;

/// Device key used for keystrokes that don't come from a physical keyboard.
pub const INJECTED: &str = "injected";

#[derive(Clone, Debug, PartialEq)]
pub struct Mapping {
    pub layout: Layout,
    /// Human-readable keyboard name, shown in the tray menu.
    pub name: String,
}

/// What the engine wants the Windows side to do. `#[derive(Debug, PartialEq)]` auto-generates
/// printing and equality (like a C# record), which the tests below rely on.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Switch the system keyboard layout.
    Switch(Layout),
    /// We learned (and should save) a new keyboard → layout mapping.
    Learned { device: String, layout: Layout },
}

pub struct Engine {
    pub mappings: HashMap<String, Mapping>,
    /// The keyboard that most recently produced a key press.
    pub current_device: Option<String>,
    /// The layout we want active right now.
    pub desired: Option<Layout>,
    pub paused: bool,
    last_seen: Option<Layout>,
    pending: Option<(Layout, u64)>,
    last_shell_ms: Option<u64>,
    last_physical_ms: Option<u64>,
    started_ms: u64,
}

impl Engine {
    pub fn new(mappings: HashMap<String, Mapping>, now_ms: u64) -> Self {
        Engine {
            mappings,
            current_device: None,
            desired: None,
            paused: false,
            last_seen: None,
            pending: None,
            last_shell_ms: None,
            last_physical_ms: None,
            started_ms: now_ms,
        }
    }

    fn shell_recent(&self, now_ms: u64) -> bool {
        // `matches!` checks a pattern; `if` guards let us add a condition.
        matches!(self.last_shell_ms, Some(t) if now_ms.saturating_sub(t) < SHELL_GRACE_MS)
    }

    /// Ask for a switch, unless that layout is already active.
    fn switch_to(&mut self, layout: Layout, now_ms: u64) -> Option<Action> {
        self.desired = Some(layout);
        if self.paused || self.last_seen == Some(layout) {
            return None;
        }
        self.pending = Some((layout, now_ms));
        Some(Action::Switch(layout))
    }

    /// A key was pressed on `device`.
    pub fn on_key(&mut self, device: &str, now_ms: u64) -> Option<Action> {
        if device == INJECTED {
            if matches!(self.last_physical_ms, Some(t) if now_ms.saturating_sub(t) < INJECTED_IDLE_MS) {
                return None; // someone is at this computer: probably autotype, not Parsec
            }
        } else {
            self.last_physical_ms = Some(now_ms);
        }
        // `as_deref` turns Option<String> into Option<&str> so we can compare without copying.
        if self.current_device.as_deref() == Some(device) {
            return None;
        }
        self.current_device = Some(device.to_string());
        let layout = self.mappings.get(device)?.layout; // `?` = "return None if missing"
        self.switch_to(layout, now_ms)
    }

    /// The user picked a layout for a keyboard explicitly from the tray menu.
    pub fn assign(&mut self, device: &str, name: String, layout: Layout, now_ms: u64) -> Option<Action> {
        self.mappings.insert(device.to_string(), Mapping { layout, name });
        self.current_device = Some(device.to_string());
        self.last_shell_ms = None;
        self.switch_to(layout, now_ms)
    }

    /// A keyboard was plugged in (for example when a KVM switch hands it over to this computer).
    pub fn on_device_arrival(&mut self, device: &str, now_ms: u64) -> Option<Action> {
        if now_ms.saturating_sub(self.started_ms) < STARTUP_QUIET_MS {
            return None;
        }
        let layout = self.mappings.get(device)?.layout;
        self.current_device = Some(device.to_string());
        self.switch_to(layout, now_ms)
    }

    /// A different window came to the foreground. `layout` is that window's current layout.
    /// Some apps remember their own layout, so we push ours back.
    pub fn on_foreground_changed(&mut self, is_shell: bool, layout: Layout, now_ms: u64) -> Option<Action> {
        if is_shell {
            self.last_shell_ms = Some(now_ms);
            return None;
        }
        if self.shell_recent(now_ms) {
            return None;
        }
        match self.desired {
            Some(d) if d != layout && !self.paused => {
                self.pending = Some((d, now_ms));
                Some(Action::Switch(d))
            }
            _ => None,
        }
    }

    /// Called on a timer with the foreground window's current layout.
    /// `fg_changed` = the foreground window is different from the previous poll.
    pub fn on_poll(&mut self, layout: Layout, fg_changed: bool, is_shell_fg: bool, now_ms: u64) -> Option<Action> {
        if is_shell_fg {
            self.last_shell_ms = Some(now_ms);
        }
        if self.last_seen == Some(layout) {
            return None;
        }
        let previous = self.last_seen.replace(layout);

        // Is this the switch we asked for ourselves?
        if let Some((target, at)) = self.pending {
            if target == layout {
                self.pending = None;
                return None;
            }
            if now_ms.saturating_sub(at) < PENDING_GRACE_MS {
                return None;
            }
            self.pending = None;
        }

        if previous.is_none() || self.paused {
            // First reading after startup, or paused: just accept whatever is active.
            if !self.paused {
                self.desired = Some(layout);
            }
            return None;
        }

        if fg_changed && !self.shell_recent(now_ms) {
            // An app brought back its own remembered layout: put ours back.
            if let Some(d) = self.desired {
                if d != layout {
                    self.pending = Some((d, now_ms));
                    return Some(Action::Switch(d));
                }
            }
            return None;
        }

        // The user switched layout by hand (Win+Space, Alt+Shift, taskbar).
        // Remember it as the right layout for the keyboard they are typing on.
        self.desired = Some(layout);
        let device = self.current_device.clone()?;
        match self.mappings.get_mut(&device) {
            Some(m) if m.layout == layout => None,
            Some(m) => {
                m.layout = layout;
                Some(Action::Learned { device, layout })
            }
            None => {
                self.mappings.insert(device.clone(), Mapping { layout, name: device.clone() });
                Some(Action::Learned { device, layout })
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tests: run with `cargo test`. `#[cfg(test)]` means this module only exists in test builds.
#[cfg(test)]
mod tests {
    use super::*;

    const SV: Layout = 0x041D041D;
    const EN: Layout = 0xF0010409u32 as i32 as isize;

    fn engine() -> Engine {
        let mut e = Engine::new(HashMap::new(), 0);
        e.on_poll(EN, false, false, 10_000); // first reading: EN active
        e
    }

    #[test]
    fn learns_from_manual_switch_and_reapplies() {
        let mut e = engine();
        assert_eq!(e.on_key("work-kbd", 10_100), None); // unknown keyboard: nothing to do
        // User presses Win+Space → Swedish.
        assert_eq!(
            e.on_poll(SV, false, false, 10_300),
            Some(Action::Learned { device: "work-kbd".into(), layout: SV })
        );
        // Typing on the home keyboard, user switches to EN.
        e.on_key("home-kbd", 11_000);
        assert_eq!(
            e.on_poll(EN, false, false, 11_200),
            Some(Action::Learned { device: "home-kbd".into(), layout: EN })
        );
        // Back on the work keyboard: we switch automatically.
        assert_eq!(e.on_key("work-kbd", 12_000), Some(Action::Switch(SV)));
        // Our own switch shows up in the next poll and is not mistaken for the user's.
        assert_eq!(e.on_poll(SV, false, false, 12_200), None);
        assert_eq!(e.mappings["work-kbd"].layout, SV);
    }

    #[test]
    fn app_with_remembered_layout_gets_corrected_not_learned() {
        let mut e = engine();
        e.mappings.insert("k".into(), Mapping { layout: EN, name: "k".into() });
        e.on_key("k", 10_100);
        // Switching to an app that remembered Swedish.
        assert_eq!(e.on_poll(SV, true, false, 20_000), Some(Action::Switch(EN)));
        assert_eq!(e.mappings["k"].layout, EN);
    }

    #[test]
    fn taskbar_language_pick_counts_as_user_choice() {
        let mut e = engine();
        e.mappings.insert("k".into(), Mapping { layout: EN, name: "k".into() });
        e.on_key("k", 10_100);
        assert_eq!(e.on_foreground_changed(true, EN, 20_000), None); // taskbar clicked
        assert_eq!(
            e.on_poll(SV, true, false, 21_000),
            Some(Action::Learned { device: "k".into(), layout: SV })
        );
    }

    #[test]
    fn arrival_switches_but_not_at_startup() {
        let mut e = Engine::new(HashMap::new(), 0);
        e.mappings.insert("kvm".into(), Mapping { layout: SV, name: "kvm".into() });
        e.on_poll(EN, false, false, 100);
        assert_eq!(e.on_device_arrival("kvm", 500), None);
        assert_eq!(e.on_device_arrival("kvm", 60_000), Some(Action::Switch(SV)));
    }

    #[test]
    fn injected_ignored_while_someone_is_typing_locally() {
        let mut e = engine();
        e.mappings.insert(INJECTED.into(), Mapping { layout: SV, name: "remote".into() });
        e.on_key("local", 10_100);
        assert_eq!(e.on_key(INJECTED, 15_000), None); // autotype right after a local key press
        assert_eq!(e.current_device.as_deref(), Some("local"));
        assert_eq!(e.on_key(INJECTED, 100_000), Some(Action::Switch(SV))); // Parsec session
    }

    #[test]
    fn paused_does_nothing() {
        let mut e = engine();
        e.mappings.insert("k".into(), Mapping { layout: SV, name: "k".into() });
        e.paused = true;
        assert_eq!(e.on_key("k", 10_100), None);
        assert_eq!(e.on_poll(SV, false, false, 10_300), None);
    }
}
