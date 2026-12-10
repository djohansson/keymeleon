//! Saving and loading the learned keyboard → layout table, plus parsing device names.
//! Plain Rust (std only), so it is testable on any OS.
//!
//! The file is a simple tab-separated text file you can read or edit by hand:
//!     <device key> <TAB> <layout handle in hex> <TAB> <keyboard name>

use crate::engine::{Layout, Mapping};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn config_dir() -> PathBuf {
    // `unwrap_or_else` = use a fallback when APPDATA is unset (it is always set on Windows).
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Keymeleon")
}

fn config_file() -> PathBuf {
    config_dir().join("keyboards.tsv")
}

fn last_file() -> PathBuf {
    config_dir().join("last-keyboard.txt")
}

pub fn parse(text: &str) -> HashMap<String, Mapping> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            // Iterators are lazy and chainable, like LINQ.
            let mut parts = line.splitn(3, '\t');
            let key = parts.next()?.to_string();
            let layout = u64::from_str_radix(parts.next()?.trim(), 16).ok()? as Layout;
            let name = parts.next().unwrap_or(&key).to_string();
            Some((key, Mapping { layout, name }))
        })
        .collect() // collect() builds whatever collection the return type asks for: a HashMap here
}

pub fn format(map: &HashMap<String, Mapping>) -> String {
    let mut lines: Vec<String> = map
        .iter()
        .map(|(k, m)| format!("{}\t{:x}\t{}", k, m.layout as u64, m.name))
        .collect();
    lines.sort();
    format!("# Keymeleon: keyboard <TAB> layout (HKL, hex) <TAB> name\n{}\n", lines.join("\n"))
}

pub fn load() -> HashMap<String, Mapping> {
    std::fs::read_to_string(config_file()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(map: &HashMap<String, Mapping>) {
    // `let _ =` explicitly ignores the Result: failing to save is not worth crashing over.
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(config_file(), format(map));
}

/// The last keyboard used, as "<device key> <TAB> <name>", so the menu knows it after a restart.
pub fn parse_last(text: &str) -> Option<(String, String)> {
    let line = text.lines().next()?.trim_end();
    let (key, name) = line.split_once('\t').unwrap_or((line, line));
    (!key.is_empty()).then(|| (key.to_string(), name.to_string()))
}

pub fn load_last() -> Option<(String, String)> {
    parse_last(&std::fs::read_to_string(last_file()).ok()?)
}

pub fn save_last(key: &str, name: &str) {
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(last_file(), format!("{}\t{}\n", key, name));
}

/// Read the hex digits after e.g. "VID" in a device path. Handles both USB style "VID_046D"
/// and Bluetooth style "VID&02046D".
fn hex_after(upper: &str, tag: &str) -> Option<String> {
    let start = upper.find(tag)? + tag.len() + 1; // +1 skips the '_' or '&'
    let digits: String = upper[start..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if digits.is_empty() { None } else { Some(digits) }
}

/// Turn a raw-input device path into a stable key that survives replugging and KVM switching.
///   \\?\HID#VID_046D&PID_C31C&MI_00#7&2a1&0&0000#{884b...}  →  VID_046D&PID_C31C
///   \\?\ACPI#MSF0001#4&1c2&0#{884b...}                     →  ACPI#MSF0001
pub fn device_key(path: &str) -> String {
    let upper = path.to_uppercase();
    if let (Some(v), Some(p)) = (hex_after(&upper, "VID"), hex_after(&upper, "PID")) {
        // Keep the last 4 digits: Bluetooth adds a 2-digit source prefix we don't care about.
        let last4 = |s: &str| s[s.len().saturating_sub(4)..].to_string();
        return format!("VID_{}&PID_{}", last4(&v), last4(&p));
    }
    let trimmed = upper.trim_start_matches(r"\\?\");
    trimmed.split('#').take(2).collect::<Vec<_>>().join("#")
}

/// The keyboard interface path can't be queried for a product name, but the matching HID
/// interface can: swap the interface GUID and drop the "\KBD" suffix.
pub fn hid_path_for(path: &str) -> String {
    const KBD_GUID: &str = "{884b96c3-56ef-11d1-bc8c-00a0c91e6bf6}";
    const HID_GUID: &str = "{4d1e55b2-f16f-11cf-88cb-001111000030}";
    let lower = path.to_lowercase();
    match lower.find(KBD_GUID) {
        Some(i) => format!("{}{}", &path[..i], HID_GUID),
        None => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(
            device_key(r"\\?\HID#VID_046D&PID_C31C&MI_00#7&2a1&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91e6bf6}\KBD"),
            "VID_046D&PID_C31C"
        );
        assert_eq!(
            device_key(r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0205ac_PID&024f&Col01#8&1&0#{884b96c3-56ef-11d1-bc8c-00a0c91e6bf6}"),
            "VID_05AC&PID_024F"
        );
        assert_eq!(device_key(r"\\?\ACPI#MSF0001#4&1c2&0#{884b96c3-56ef-11d1-bc8c-00a0c91e6bf6}"), "ACPI#MSF0001");
    }

    #[test]
    fn hid_path() {
        assert_eq!(
            hid_path_for(r"\\?\HID#VID_1&PID_2#7&0#{884b96c3-56ef-11d1-bc8c-00a0c91e6bf6}\KBD"),
            r"\\?\HID#VID_1&PID_2#7&0#{4d1e55b2-f16f-11cf-88cb-001111000030}"
        );
    }

    #[test]
    fn roundtrip() {
        let mut m = HashMap::new();
        m.insert("VID_046D&PID_C31C".to_string(), Mapping { layout: 0xF0010409u32 as i32 as isize, name: "K120".into() });
        m.insert("injected".to_string(), Mapping { layout: 0x041D041D, name: "Remote".into() });
        assert_eq!(parse(&format(&m)), m);
    }

    #[test]
    fn last_keyboard() {
        assert_eq!(parse_last("VID_046D&PID_C31C\tK120\n"), Some(("VID_046D&PID_C31C".into(), "K120".into())));
        assert_eq!(parse_last("injected\n"), Some(("injected".into(), "injected".into())));
        assert_eq!(parse_last(""), None);
    }
}
