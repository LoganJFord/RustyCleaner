//! The list of installed programs, from the three places Windows keeps it.

use crate::matching::{folder_of_command, is_safe_install_dir, normalize_path};
use crate::model::App;
use crate::win::{self, Hive, HKCU, HKLM};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// Folders that are never one program's own: shared roots and the user's
/// personal folders. Normalized, lowercase.
pub fn protected_dirs() -> Vec<String> {
    let mut out = Vec::new();
    for name in [
        "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData", "SystemRoot", "SystemDrive",
        "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PUBLIC", "TEMP", "TMP", "CommonProgramFiles",
        "CommonProgramFiles(x86)",
    ] {
        if let Some(p) = win::env_path(name) {
            out.push(normalize_path(&p.to_string_lossy()));
        }
    }
    if let Some(home) = win::env_path("USERPROFILE") {
        for sub in ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos", "Saved Games", "OneDrive"] {
            out.push(normalize_path(&home.join(sub).to_string_lossy()));
        }
    }
    if let Some(local) = win::env_path("LOCALAPPDATA") {
        for sub in ["Programs", "Microsoft", "Packages", "Temp"] {
            out.push(normalize_path(&local.join(sub).to_string_lossy()));
        }
        if let Some(parent) = local.parent() {
            out.push(normalize_path(&parent.join("LocalLow").to_string_lossy()));
        }
    }
    if let Some(root) = win::env_path("SystemRoot") {
        for sub in ["System32", "SysWOW64", "Installer"] {
            out.push(normalize_path(&root.join(sub).to_string_lossy()));
        }
    }
    for drive in b'A'..=b'Z' {
        out.push(format!("{}:", drive as char).to_lowercase());
    }
    out.sort();
    out.dedup();
    out
}

fn read_entry(hive: Hive, wow64: bool, id: &str, protected: &[String]) -> Option<App> {
    let path = format!("{UNINSTALL}\\{id}");
    let key = win::open(hive, &path, wow64)?;
    let name = win::string(&key, "DisplayName")?;
    if win::dword(&key, "SystemComponent") == Some(1) {
        return None;
    }
    // Updates and patches are listed too; they are not programs to remove.
    if win::string(&key, "ParentKeyName").is_some() || win::dword(&key, "IsMinorUpgrade") == Some(1) {
        return None;
    }
    let uninstall = win::string(&key, "UninstallString").or_else(|| win::string(&key, "QuietUninstallString"));
    let icon = win::string(&key, "DisplayIcon");
    let location = win::string(&key, "InstallLocation").map(|s| win::expand(&s));

    let mut candidates: Vec<String> = Vec::new();
    candidates.extend(location);
    candidates.extend(icon.as_deref().and_then(folder_of_command).map(|s| win::expand(&s)));
    candidates.extend(uninstall.as_deref().and_then(folder_of_command).map(|s| win::expand(&s)));
    let install_dir = candidates.into_iter().find(|d| {
        is_safe_install_dir(d, protected) && std::path::Path::new(d.trim_matches('"')).is_dir()
    });

    let mut reg = win::join(hive, &path);
    if wow64 {
        reg = reg.replace("\\SOFTWARE\\", "\\SOFTWARE\\WOW6432Node\\");
    }
    Some(App {
        name,
        version: win::string(&key, "DisplayVersion").unwrap_or_default(),
        publisher: win::string(&key, "Publisher").unwrap_or_default(),
        install_dir: install_dir.map(|d| d.trim_matches('"').trim_end_matches('\\').to_string()),
        uninstall_command: uninstall.unwrap_or_default(),
        registry_key: reg,
    })
}

/// Every program Windows lists, sorted by name.
pub fn installed() -> Vec<App> {
    let protected = protected_dirs();
    let mut apps = Vec::new();
    for (hive, wow64) in [(HKLM, false), (HKLM, true), (HKCU, false)] {
        let Some(root) = win::open(hive, UNINSTALL, wow64) else { continue };
        for id in win::subkeys(&root) {
            if let Some(app) = read_entry(hive, wow64, &id, &protected) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| (a.name.to_lowercase(), a.registry_key.clone()));
    apps.dedup_by(|a, b| a.registry_key.eq_ignore_ascii_case(&b.registry_key));
    apps
}
