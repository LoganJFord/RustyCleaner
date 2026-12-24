//! The registry cleaner: entries that point at programs and files that are
//! no longer there. Conservative on purpose: only entries whose target can
//! be checked on the disk, each with the reason it was flagged. Reads only;
//! removal goes through `clean::Cleaner`, which backs every key up first.

use crate::model::{Confidence, Finding, Kind};
use std::path::Path;

/// File types a command line or icon reference can end in.
const EXTS: [&str; 16] = [".exe", ".dll", ".cpl", ".ocx", ".ax", ".sys", ".scr", ".com", ".bat", ".cmd", ".ico", ".wsf", ".vbs", ".js", ".ps1", ".msi"];

/// Programs that run what their first argument names.
const HOSTS: [&str; 9] = ["rundll32", "regsvr32", "cmd", "powershell", "pwsh", "wscript", "cscript", "mshta", "explorer"];

/// A command line's first token and what follows it. A quoted token ends at the closing quote. An unquoted one ends where
/// a known extension is followed by a space, a comma, a quote or the end (so `.scr` inside `Microsoft.ScreenSketch` does
/// not count), else at the first space or comma.
fn first_token(c: &str) -> (String, &str) {
    if let Some(rest) = c.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((token, after)) => (token.to_string(), after),
            None => (rest.to_string(), ""),
        };
    }
    let lower = c.to_ascii_lowercase();
    let delimited = |end: usize| c[end..].chars().next().is_none_or(|ch| matches!(ch, ' ' | ',' | '"'));
    let mut best: Option<usize> = None;
    for e in EXTS {
        let mut from = 0;
        while let Some(i) = lower[from..].find(e) {
            let end = from + i + e.len();
            if delimited(end) {
                best = Some(best.map_or(end, |b| b.min(end)));
                break;
            }
            from = end;
        }
    }
    let end = best.unwrap_or_else(|| c.find([' ', ',']).unwrap_or(c.len()));
    (c[..end].to_string(), &c[end..])
}

/// The files a command line or icon reference may name, the way Windows reads it; the entry is dead only if none exists.
/// `"C:\A\b.exe" /x` → `C:\A\b.exe`; `C:\A\b.exe,0` → `C:\A\b.exe`; `rundll32.exe C:\A\c.dll,Fn` → `C:\A\c.dll`.
/// Without an extension Windows adds `.exe`, and an unquoted path with spaces is read as far as it takes to find a file:
/// `C:\P F\a b` → `C:\P`, `C:\P.exe`, `C:\P F\a`, …, `C:\P F\a b.exe`.
pub fn targets_of(command: &str) -> Vec<String> {
    let c = command.trim();
    if c.is_empty() {
        return Vec::new();
    }
    let quoted = c.starts_with('"');
    let (first, rest) = first_token(c);
    let first = first.trim().trim_end_matches(',').to_string();
    if first.is_empty() {
        return Vec::new();
    }
    let lower = first.to_ascii_lowercase();
    let stem = lower.rsplit(['\\', '/']).next().unwrap_or("").trim_end_matches(".exe");
    if HOSTS.contains(&stem) {
        // The real target is the first argument.
        let mut rest = rest.trim_start_matches([' ', ',']);
        while rest.starts_with(['/', '-']) {
            rest = rest.split_once(' ').map(|(_, r)| r).unwrap_or("").trim_start();
        }
        if rest.is_empty() {
            return Vec::new();
        }
        // Only a real file reference counts: cmd /c echo, powershell -Command ... name nothing on the disk.
        let inner = targets_of(rest);
        let path_like = inner.first().is_some_and(|t| t.to_ascii_lowercase() != lower && (t.contains(['\\', ':']) || Path::new(t).extension().is_some()));
        return if path_like { inner } else { Vec::new() };
    }
    if first.contains('%') && !first.contains(':') {
        return Vec::new(); // a placeholder like %1 or %SystemRoot% that was not expanded
    }
    let mut out = vec![first.clone()];
    if Path::new(&first).extension().is_none() {
        out.push(format!("{first}.exe"));
        if !quoted {
            let mut cut = first.len();
            while let Some(i) = c[cut..].find(' ') {
                cut += i + 1;
                let next = c[cut..].find(' ').map_or(c.len(), |j| cut + j);
                let p = c[..next].trim_end_matches(',');
                if p.contains('"') || out.len() > 16 {
                    break;
                }
                out.push(p.to_string());
                if Path::new(p).extension().is_none() {
                    out.push(format!("{p}.exe"));
                }
                cut = next;
            }
        }
    }
    out
}

/// The program file a command line or icon reference names, if any: the first of `targets_of`.
pub fn target_of(command: &str) -> Option<String> {
    targets_of(command).into_iter().next()
}

/// Whether a path names a specific file this scan can judge: absolute, on a
/// drive letter, no wildcards or placeholders.
pub fn is_checkable(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') && !path.contains(['*', '?', '%'])
}

/// How to read one registry area into findings; the Windows side fills it.
pub struct Found {
    pub key: String,
    pub value: Option<String>,
    pub target: String,
    pub what: &'static str,
}

/// Turns a reference to a missing target into a finding. `drive_present`
/// says whether the drive letter is mounted now: an unplugged drive makes
/// a weaker match.
pub fn finding(f: Found, drive_present: bool, weak: bool) -> Finding {
    let confidence = if !drive_present || weak { Confidence::Check } else { Confidence::Likely };
    let mut reason = format!("{}: {} is gone", f.what, f.target);
    if !drive_present {
        reason.push_str(" (its drive is not connected right now)");
    }
    Finding {
        kind: if f.value.is_some() { Kind::RegistryValue } else { Kind::RegistryKey },
        confidence,
        location: f.key,
        value: f.value,
        reason,
        size_bytes: None,
    }
}

#[cfg(windows)]
pub use windows_impl::scan;

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use crate::win::{self, Hive, HKCR, HKCU, HKLM};
    use std::collections::BTreeSet;
    use std::path::Path;

    struct Ctx {
        findings: Vec<Finding>,
        seen: BTreeSet<String>,
        drives: BTreeSet<char>,
        system_dirs: Vec<std::path::PathBuf>,
    }

    impl Ctx {
        fn exists(&self, target: &str) -> Option<bool> {
            let t = win::expand(target);
            if is_checkable(&t) {
                return Some(Path::new(&t).exists());
            }
            // A bare file name: the shell finds it on the system folders and PATH.
            if !t.contains(['\\', '/']) && !t.is_empty() {
                let found = self.system_dirs.iter().any(|d| d.join(&t).exists());
                return Some(found);
            }
            None
        }

        fn drive_present(&self, target: &str) -> bool {
            let t = win::expand(target);
            t.chars().next().map(|c| self.drives.contains(&c.to_ascii_uppercase())).unwrap_or(true)
        }

        fn check(&mut self, key: String, value: Option<String>, reference: &str, what: &'static str, weak: bool) {
            let targets = targets_of(reference);
            let Some(target) = targets.first().cloned() else { return };
            if targets.iter().any(|t| self.exists(t) != Some(false)) {
                return;
            }
            let id = format!("{}|{}", key.to_lowercase(), value.as_deref().unwrap_or("").to_lowercase());
            if !self.seen.insert(id) {
                return;
            }
            let present = self.drive_present(&target);
            self.findings.push(finding(Found { key, value, target, what }, present, weak));
        }
    }

    fn reg_path(hive: Hive, wow64: bool, path: &str) -> String {
        let p = if wow64 { path.replacen("SOFTWARE\\", "SOFTWARE\\WOW6432Node\\", 1) } else { path.to_string() };
        win::join(hive, &p)
    }

    pub fn scan() -> Vec<Finding> {
        let mut drives = BTreeSet::new();
        for d in b'A'..=b'Z' {
            if Path::new(&format!("{}:\\", d as char)).exists() {
                drives.insert(d as char);
            }
        }
        let mut system_dirs = Vec::new();
        if let Some(root) = win::env_path("SystemRoot") {
            system_dirs.push(root.join("System32"));
            system_dirs.push(root.join("SysWOW64"));
            system_dirs.push(root);
        }
        if let Some(path) = std::env::var_os("PATH") {
            system_dirs.extend(std::env::split_paths(&path));
        }
        let mut cx = Ctx { findings: Vec::new(), seen: BTreeSet::new(), drives, system_dirs };

        for (hive, wow64) in [(HKLM, false), (HKLM, true), (HKCU, false)] {
            uninstall_entries(&mut cx, hive, wow64);
            run_entries(&mut cx, hive, wow64);
            app_paths(&mut cx, hive, wow64);
        }
        shared_dlls(&mut cx);
        mui_cache(&mut cx);
        file_types(&mut cx);
        firewall_rules(&mut cx);
        cx.findings.sort_by_key(|f| (f.confidence, f.reason.split(':').next().unwrap_or("").to_string(), f.location.to_lowercase()));
        cx.findings
    }

    /// Uninstall entries whose program folder and uninstaller are both gone.
    fn uninstall_entries(cx: &mut Ctx, hive: Hive, wow64: bool) {
        let path = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
        let Some(root) = win::open(hive, path, wow64) else { return };
        for id in win::subkeys(&root) {
            let Some(k) = win::open(hive, &format!("{path}\\{id}"), wow64) else { continue };
            let Some(name) = win::string(&k, "DisplayName") else { continue };
            let uninstall = win::string(&k, "UninstallString").unwrap_or_default();
            if uninstall.to_ascii_lowercase().contains("msiexec") {
                continue; // Windows Installer keeps its own records; leave those to it
            }
            let location = win::string(&k, "InstallLocation").map(|s| win::expand(&s)).unwrap_or_default();
            let location_gone = is_checkable(&location) && !Path::new(&location).exists();
            let targets: Vec<String> = targets_of(&uninstall).iter().map(|t| win::expand(t)).collect();
            let uninstaller_gone = !targets.is_empty() && targets.iter().all(|t| is_checkable(t) && !Path::new(t).exists());
            let key = reg_path(hive, wow64, &format!("{path}\\{id}"));
            if uninstaller_gone && (location.is_empty() || location_gone) {
                let target = target_of(&uninstall).unwrap_or_default();
                let present = cx.drive_present(&target);
                if cx.seen.insert(key.to_lowercase()) {
                    cx.findings.push(finding(
                        Found { key, value: None, target: format!("the uninstaller of \"{name}\", {target}"), what: "Uninstall entry" },
                        present,
                        false,
                    ));
                }
            } else if location_gone && uninstall.is_empty() {
                let present = cx.drive_present(&location);
                if cx.seen.insert(key.to_lowercase()) {
                    cx.findings.push(finding(
                        Found { key, value: None, target: format!("the folder of \"{name}\", {location}"), what: "Uninstall entry" },
                        present,
                        false,
                    ));
                }
            }
        }
    }

    fn run_entries(cx: &mut Ctx, hive: Hive, wow64: bool) {
        for sub in ["Run", "RunOnce"] {
            let path = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\{sub}");
            let Some(k) = win::open(hive, &path, wow64) else { continue };
            for (name, data) in win::string_values(&k) {
                cx.check(reg_path(hive, wow64, &path), Some(name), &data, "Start-up entry", false);
            }
        }
    }

    fn app_paths(cx: &mut Ctx, hive: Hive, wow64: bool) {
        let path = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths";
        let Some(root) = win::open(hive, path, wow64) else { return };
        for name in win::subkeys(&root) {
            let Some(k) = win::open(hive, &format!("{path}\\{name}"), wow64) else { continue };
            if let Some(target) = win::string(&k, "") {
                cx.check(reg_path(hive, wow64, &format!("{path}\\{name}")), None, &target, "Program path", false);
            }
        }
    }

    fn shared_dlls(cx: &mut Ctx) {
        for wow64 in [false, true] {
            let path = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\SharedDLLs";
            let Some(k) = win::open(HKLM, path, wow64) else { continue };
            for (name, _) in k.enum_values().filter_map(Result::ok) {
                if is_checkable(&name) && !Path::new(&win::expand(&name)).exists() {
                    let key = reg_path(HKLM, wow64, path);
                    let present = cx.drive_present(&name);
                    if cx.seen.insert(format!("{}|{}", key.to_lowercase(), name.to_lowercase())) {
                        cx.findings.push(finding(Found { key, value: Some(name.clone()), target: name, what: "Shared file count" }, present, false));
                    }
                }
            }
        }
    }

    fn mui_cache(cx: &mut Ctx) {
        let path = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache";
        let Some(k) = win::open(HKCU, path, false) else { return };
        for (name, _) in k.enum_values().filter_map(Result::ok) {
            // "C:\A\b.exe.FriendlyAppName" and "C:\A\b.exe.ApplicationCompany"
            let Some(dot) = name.rfind('.') else { continue };
            let file = &name[..dot];
            if is_checkable(file) && !Path::new(&win::expand(file)).exists() {
                let key = win::join(HKCU, path);
                let present = cx.drive_present(file);
                if cx.seen.insert(format!("{}|{}", key.to_lowercase(), name.to_lowercase())) {
                    cx.findings.push(finding(Found { key, value: Some(name.clone()), target: file.to_string(), what: "Cached program name" }, present, false));
                }
            }
        }
    }

    /// File types whose program type is missing, and program types whose
    /// open command or icon file is gone.
    fn file_types(cx: &mut Ctx) {
        let Some(root) = win::open(HKCR, "", false) else { return };
        let keys = win::subkeys(&root);
        let lower: BTreeSet<String> = keys.iter().map(|k| k.to_lowercase()).collect();
        for name in &keys {
            if name.starts_with('.') {
                let Some(k) = win::open(HKCR, name, false) else { continue };
                if let Some(progid) = win::string(&k, "") {
                    // (a program type can be a path such as CLSID\{…}, which only opening can check)
                    let present = progid.is_empty()
                        || lower.contains(&progid.to_lowercase())
                        || (progid.contains('\\') && win::open(HKCR, &progid, false).is_some());
                    if !present {
                        let key = win::join(HKCR, name);
                        if cx.seen.insert(key.to_lowercase()) {
                            cx.findings.push(Finding {
                                kind: Kind::RegistryKey,
                                confidence: Confidence::Likely,
                                location: key,
                                value: None,
                                reason: format!("File type: its program type \"{progid}\" no longer exists"),
                                size_bytes: None,
                            });
                        }
                    }
                }
            } else if !name.starts_with('{') && !name.starts_with('*') {
                let weak = name.starts_with("CLSID") || name.starts_with("Interface");
                if weak {
                    continue;
                }
                let command = format!("{name}\\shell\\open\\command");
                if let Some(k) = win::open(HKCR, &command, false) {
                    if let Some(c) = win::string(&k, "") {
                        cx.check(win::join(HKCR, name), None, &c, "Program type: its Open command", false);
                    }
                }
                let icon = format!("{name}\\DefaultIcon");
                if let Some(k) = win::open(HKCR, &icon, false) {
                    if let Some(c) = win::string(&k, "") {
                        cx.check(win::join(HKCR, &icon), None, &c, "Icon", true);
                    }
                }
            }
        }
    }

    fn firewall_rules(cx: &mut Ctx) {
        let path = "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules";
        let Some(k) = win::open(HKLM, path, false) else { return };
        for (name, data) in win::string_values(&k) {
            let Some(app) = data.split('|').find_map(|p| p.strip_prefix("App=")) else { continue };
            if app.to_ascii_lowercase().contains("system") && !app.contains(':') {
                continue;
            }
            cx.check(win::join(HKLM, path), Some(name), app, "Firewall rule", false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_target_of_commands() {
        assert_eq!(target_of("\"C:\\A B\\x.exe\" /tray").as_deref(), Some("C:\\A B\\x.exe"));
        assert_eq!(target_of("C:\\A\\x.exe,0").as_deref(), Some("C:\\A\\x.exe"));
        assert_eq!(target_of("C:\\A\\x.exe \"%1\"").as_deref(), Some("C:\\A\\x.exe"));
        assert_eq!(target_of("rundll32.exe C:\\A\\c.dll,Entry").as_deref(), Some("C:\\A\\c.dll"));
        assert_eq!(target_of("\"C:\\Windows\\regsvr32.exe\" /s \"C:\\A\\c.ocx\"").as_deref(), Some("C:\\A\\c.ocx"));
        assert_eq!(target_of("%1"), None);
        assert_eq!(target_of(""), None);
        assert_eq!(target_of("notepad.exe %1").as_deref(), Some("notepad.exe"));
        assert_eq!(target_of("C:\\windows\\system32\\cmd.exe /c echo hi"), None);
        assert_eq!(target_of("powershell.exe -NoProfile -File C:\\A\\s.ps1").as_deref(), Some("C:\\A\\s.ps1"));
        // A host with a quoted argument keeps no stray quote.
        assert_eq!(target_of("\"wscript.exe\" \"C:\\A B\\uninstall.wsf\" -a x").as_deref(), Some("C:\\A B\\uninstall.wsf"));
        // An extension inside a name is not the end of the path.
        assert_eq!(target_of("C:\\A\\Microsoft.ScreenSketch_8wekyb3d8bbwe\\SnippingTool.exe,0").as_deref(), Some("C:\\A\\Microsoft.ScreenSketch_8wekyb3d8bbwe\\SnippingTool.exe"));
    }

    #[test]
    fn reads_an_unquoted_path_the_way_windows_does() {
        assert_eq!(
            targets_of("C:\\Program Files\\NetBird\\netbird-ui service"),
            ["C:\\Program", "C:\\Program.exe", "C:\\Program Files\\NetBird\\netbird-ui", "C:\\Program Files\\NetBird\\netbird-ui.exe", "C:\\Program Files\\NetBird\\netbird-ui service", "C:\\Program Files\\NetBird\\netbird-ui service.exe"]
        );
        assert_eq!(targets_of("\"C:\\A B\\x\" /s"), ["C:\\A B\\x", "C:\\A B\\x.exe"]);
        assert_eq!(targets_of("C:\\A\\x.exe /s"), ["C:\\A\\x.exe"]);
    }

    #[test]
    fn only_real_paths_are_checked() {
        assert!(is_checkable("C:\\A\\b.exe"));
        assert!(!is_checkable("notepad.exe"));
        assert!(!is_checkable("C:\\A\\*.exe"));
        assert!(!is_checkable("%SystemRoot%\\x.exe"));
        assert!(!is_checkable("C:"));
    }

    #[test]
    fn unplugged_drives_make_weak_findings() {
        let f = finding(Found { key: "HKEY_CURRENT_USER\\X".into(), value: Some("v".into()), target: "E:\\a.exe".into(), what: "Start-up entry" }, false, false);
        assert_eq!(f.confidence, Confidence::Check);
        assert!(f.reason.contains("not connected"));
        let f = finding(Found { key: "HKEY_CURRENT_USER\\X".into(), value: None, target: "C:\\a.exe".into(), what: "Program path" }, true, false);
        assert_eq!((f.confidence, f.kind), (Confidence::Likely, Kind::RegistryKey));
    }
}
