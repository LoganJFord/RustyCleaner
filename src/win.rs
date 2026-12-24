//! Small helpers around Windows: environment folders and registry reads.
//! Everything here opens keys read-only.

use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::{RegKey, HKEY};

pub fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Expands %NAME% in a registry string.
pub fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy)]
pub struct Hive {
    pub key: HKEY,
    pub name: &'static str,
}

pub const HKLM: Hive = Hive { key: HKEY_LOCAL_MACHINE, name: "HKEY_LOCAL_MACHINE" };
pub const HKCU: Hive = Hive { key: HKEY_CURRENT_USER, name: "HKEY_CURRENT_USER" };
pub const HKCR: Hive = Hive { key: HKEY_CLASSES_ROOT, name: "HKEY_CLASSES_ROOT" };

/// Opens a key for reading; `wow64` picks the 64-bit or 32-bit view.
pub fn open(hive: Hive, path: &str, wow64: bool) -> Option<RegKey> {
    let view = if wow64 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    RegKey::predef(hive.key).open_subkey_with_flags(path, KEY_READ | view).ok()
}

pub fn string(key: &RegKey, name: &str) -> Option<String> {
    let v: String = key.get_value(name).ok()?;
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

pub fn dword(key: &RegKey, name: &str) -> Option<u32> {
    key.get_value::<u32, _>(name).ok()
}

pub fn subkeys(key: &RegKey) -> Vec<String> {
    key.enum_keys().filter_map(Result::ok).collect()
}

/// Names and string data of a key's values.
pub fn string_values(key: &RegKey) -> Vec<(String, String)> {
    key.enum_values()
        .filter_map(Result::ok)
        .filter_map(|(name, v)| {
            let s = match v.vtype {
                REG_SZ | REG_EXPAND_SZ => String::from_reg_value(&v).ok()?,
                _ => return None,
            };
            Some((name, s))
        })
        .collect()
}

use winreg::types::FromRegValue;

pub fn join(hive: Hive, path: &str) -> String {
    format!("{}\\{}", hive.name, path)
}

/// Total size and entry count of a folder, stopping after `max_entries`
/// so a huge folder cannot stall the scan. Returns (bytes, complete).
pub fn folder_size(dir: &Path, max_entries: usize) -> (u64, bool) {
    let mut total = 0;
    let mut seen = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > max_entries {
                return (total, false);
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (total, true)
}
