//! Finds what a program left: its folders, shortcuts, registry keys,
//! services and scheduled tasks. Reads only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::apps::protected_dirs;
use crate::matching::{bytes_point_into, is_within, judge_name, normalize_path, other_named, text_points_into, Identity, Other};
use crate::model::{App, Confidence, Finding, Kind, Report};
use crate::win::{self, Hive, HKCU, HKLM};

const MAX_SIZE_ENTRIES: usize = 200_000;

struct Scanner<'a> {
    app: &'a App,
    id: Identity,
    others: Vec<Other>,
    dir: Option<String>,
    protected: Vec<String>,
    findings: Vec<Finding>,
    notes: Vec<String>,
    seen: BTreeSet<String>,
}

/// Names of the .exe files directly in the install folder.
fn exe_stems(dir: Option<&str>) -> Vec<String> {
    let Some(dir) = dir else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let p = e.path();
            let is_exe = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"));
            is_exe.then(|| p.file_stem()?.to_str().map(str::to_string))?
        })
        .collect()
}

pub fn scan(app: &App, all_apps: &[App]) -> Report {
    let dir = app.install_dir.as_deref().map(normalize_path);
    let id = Identity::new(app, &exe_stems(app.install_dir.as_deref()));
    let others = all_apps
        .iter()
        .filter(|o| !o.registry_key.eq_ignore_ascii_case(&app.registry_key))
        .map(|o| Other {
            name: o.name.clone(),
            identity: Identity::new(o, &exe_stems(o.install_dir.as_deref())),
            dir: o.install_dir.as_deref().map(normalize_path),
        })
        .collect();
    let mut s = Scanner {
        app,
        id,
        others,
        dir,
        protected: protected_dirs(),
        findings: Vec::new(),
        notes: Vec::new(),
        seen: BTreeSet::new(),
    };
    s.install_folder();
    s.folders();
    s.shortcuts();
    s.registry();
    s.services();
    s.tasks();
    s.findings.sort_by_key(|f| (f.confidence, f.kind, f.location.to_lowercase()));
    Report { app: app.clone(), findings: s.findings, notes: s.notes }
}

impl Scanner<'_> {
    fn add(&mut self, kind: Kind, confidence: Confidence, location: String, value: Option<String>, reason: String, size: Option<u64>) {
        let key = format!("{}|{}", location.to_lowercase(), value.as_deref().unwrap_or("").to_lowercase());
        if self.seen.insert(key) {
            self.findings.push(Finding { kind, confidence, location, value, reason, size_bytes: size });
        }
    }

    fn add_folder(&mut self, path: &Path, confidence: Confidence, reason: String) {
        let (size, complete) = win::folder_size(path, MAX_SIZE_ENTRIES);
        if !complete {
            self.notes.push(format!("{} has more than {MAX_SIZE_ENTRIES} entries; its size is a lower bound.", path.display()));
        }
        self.add(Kind::Folder, confidence, path.to_string_lossy().into_owned(), None, reason, Some(size));
    }

    /// True if another installed program owns this path.
    fn belongs_to_other(&self, normalized: &str) -> Option<&str> {
        self.others
            .iter()
            .find(|o| o.dir.as_deref().is_some_and(|d| is_within(normalized, d)))
            .map(|o| o.name.as_str())
    }

    /// Other programs whose folder is this program's folder, or inside it.
    fn sharers(&self) -> Vec<&str> {
        let Some(d) = self.dir.as_deref() else { return Vec::new() };
        self.others.iter().filter(|o| o.dir.as_deref().is_some_and(|od| is_within(od, d))).map(|o| o.name.as_str()).collect()
    }

    /// Whether `text` names something in this program's folder, and not in a folder another program has there.
    fn text_hits(&self, text: &str) -> bool {
        let Some(d) = self.dir.as_deref() else { return false };
        text_points_into(text, d) && !self.others.iter().any(|o| o.dir.as_deref().is_some_and(|od| is_within(od, d) && text_points_into(text, od)))
    }

    /// `text_hits` for a file's bytes (a shortcut, a task's XML).
    fn bytes_hit(&self, bytes: &[u8]) -> bool {
        let Some(d) = self.dir.as_deref() else { return false };
        bytes_point_into(bytes, d) && !self.others.iter().any(|o| o.dir.as_deref().is_some_and(|od| is_within(od, d) && bytes_point_into(bytes, od)))
    }

    fn install_folder(&mut self) {
        if let Some(d) = self.app.install_dir.clone() {
            let sharers = self.sharers();
            if sharers.is_empty() {
                self.add_folder(Path::new(&d), Confidence::Certain, "The program's install folder".into());
            } else {
                // A folder other programs live in too (all of Adobe's, Steam's with its games) is never offered whole.
                let mut names: Vec<String> = sharers.iter().take(3).map(|n| format!("\"{n}\"")).collect();
                if sharers.len() > 3 {
                    names.push(format!("{} more", sharers.len() - 3));
                }
                self.notes.push(format!(
                    "The install folder {d} also holds {}, so it is not offered. Remove the program's own files from it by hand.",
                    names.join(", ")
                ));
            }
        } else {
            self.notes.push("Windows did not record an install folder, so only name matches are possible.".into());
        }
    }

    /// Looks through the folders programs put their data in.
    fn folders(&mut self) {
        let mut roots: Vec<(PathBuf, bool)> = Vec::new(); // (root, personal)
        for name in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData", "LOCALAPPDATA", "APPDATA"] {
            if let Some(p) = win::env_path(name) {
                roots.push((p, false));
            }
        }
        if let Some(local) = win::env_path("LOCALAPPDATA") {
            roots.push((local.join("Programs"), false));
            if let Some(parent) = local.parent() {
                roots.push((parent.join("LocalLow"), false));
            }
        }
        for name in ["CommonProgramFiles", "CommonProgramFiles(x86)"] {
            if let Some(p) = win::env_path(name) {
                roots.push((p, false));
            }
        }
        if let Some(home) = win::env_path("USERPROFILE") {
            roots.push((home.clone(), true));
            for sub in ["Documents", "Saved Games", "Pictures", "Videos", "Music"] {
                roots.push((home.join(sub), true));
            }
        }
        if let Some(public) = win::env_path("PUBLIC") {
            roots.push((public.join("Documents"), true));
        }
        roots.sort();
        roots.dedup();

        for (root, personal) in roots {
            let Ok(rd) = std::fs::read_dir(&root) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
                if self.id.is_publisher(name) {
                    // Inside the publisher's folder, the product's folder is a strong match.
                    if let Ok(inner) = std::fs::read_dir(&path) {
                        for e in inner.flatten() {
                            if e.file_type().is_ok_and(|t| t.is_dir()) {
                                self.consider_folder(&e.path(), true, personal);
                            }
                        }
                    }
                } else {
                    self.consider_folder(&path, false, personal);
                }
            }
        }
    }

    fn consider_folder(&mut self, path: &Path, under_publisher: bool, personal: bool) {
        let norm = normalize_path(&path.to_string_lossy());
        if self.protected.contains(&norm) || self.dir.as_deref().is_some_and(|d| is_within(&norm, d)) {
            return;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return };
        let Some((mut conf, mut reason)) = judge_name(&self.id, &self.others, name, under_publisher) else { return };
        if let Some(owner) = self.belongs_to_other(&norm) {
            conf = Confidence::Check;
            reason = format!("{reason}, but it is inside \"{owner}\"'s folder");
        }
        if personal {
            conf = Confidence::Check;
            reason = format!("{reason}. It is in a personal folder and may hold your own files");
        }
        if conf != Confidence::Check {
            // ProgramData\Splice holds Astra's and Beatmaker's data too.
            let subfolders = std::fs::read_dir(path).into_iter().flatten().flatten().take(500).filter_map(|e| {
                e.file_type().ok().filter(|t| t.is_dir()).and_then(|_| e.file_name().to_str().map(String::from))
            });
            if let Some(o) = other_named(&self.others, subfolders) {
                conf = Confidence::Check;
                reason = format!("{reason}, but it holds \"{o}\"'s folder too");
            }
        }
        self.add_folder(path, conf, reason);
    }

    fn shortcuts(&mut self) {
        let mut roots = Vec::new();
        for (name, sub) in [
            ("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
            ("ProgramData", r"Microsoft\Windows\Start Menu\Programs"),
            ("USERPROFILE", "Desktop"),
            ("PUBLIC", "Desktop"),
            ("APPDATA", r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"),
            ("APPDATA", r"Microsoft\Internet Explorer\Quick Launch\User Pinned\StartMenu"),
            ("APPDATA", r"Microsoft\Windows\SendTo"),
        ] {
            if let Some(p) = win::env_path(name) {
                roots.push(p.join(sub));
            }
        }
        let mut stack = roots;
        let mut seen = 0;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                seen += 1;
                if seen > 20_000 {
                    self.notes.push("Stopped looking at shortcuts after 20,000 entries.".into());
                    return;
                }
                let path = e.path();
                let Ok(ft) = e.file_type() else { continue };
                let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
                if ft.is_dir() {
                    if let Some((conf, reason)) = judge_name(&self.id, &self.others, name, false) {
                        self.add(Kind::Folder, conf, path.to_string_lossy().into_owned(), None, format!("Start Menu folder: {reason}"), None);
                        continue; // its shortcuts go with it
                    }
                    stack.push(path);
                } else if ft.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("url")) {
                    let target_hit = std::fs::read(&path).is_ok_and(|bytes| self.bytes_hit(&bytes));
                    let size = e.metadata().ok().map(|m| m.len());
                    if target_hit {
                        self.add(Kind::Shortcut, Confidence::Certain, path.to_string_lossy().into_owned(), None, "Points into the program's install folder".into(), size);
                    } else if let Some((conf, reason)) = judge_name(&self.id, &self.others, name, false) {
                        let conf = if self.dir.is_some() { Confidence::Check } else { conf };
                        self.add(Kind::Shortcut, conf, path.to_string_lossy().into_owned(), None, reason, size);
                    }
                }
            }
        }
    }

    fn registry(&mut self) {
        // The uninstall entry itself.
        self.add(Kind::RegistryKey, Confidence::Certain, self.app.registry_key.clone(), None, "The program's uninstall entry".into(), None);

        for (hive, wow64) in [(HKLM, false), (HKLM, true), (HKCU, false)] {
            self.software_keys(hive, wow64);
            self.run_values(hive, wow64);
            self.app_paths(hive, wow64);
        }
    }

    fn reg_path(hive: Hive, wow64: bool, path: &str) -> String {
        let p = if wow64 { path.replacen("SOFTWARE\\", "SOFTWARE\\WOW6432Node\\", 1) } else { path.to_string() };
        win::join(hive, &p)
    }

    /// A key that holds a subkey with another program's name (HKCU\SOFTWARE\Splice with Astra in it) is a check only.
    fn unless_shared_key(&self, hive: Hive, wow64: bool, path: &str, conf: Confidence, reason: String) -> (Confidence, String) {
        if conf == Confidence::Check {
            return (conf, reason);
        }
        let subkeys = win::open(hive, path, wow64).map(|k| win::subkeys(&k)).unwrap_or_default();
        match other_named(&self.others, subkeys) {
            Some(o) => (Confidence::Check, format!("{reason}, but it holds \"{o}\"'s key too")),
            None => (conf, reason),
        }
    }

    /// HKxx\SOFTWARE\<name> and HKxx\SOFTWARE\<publisher>\<name>.
    fn software_keys(&mut self, hive: Hive, wow64: bool) {
        let Some(root) = win::open(hive, "SOFTWARE", wow64) else { return };
        for name in win::subkeys(&root) {
            if self.id.is_publisher(&name) {
                let Some(pub_key) = win::open(hive, &format!("SOFTWARE\\{name}"), wow64) else { continue };
                for inner in win::subkeys(&pub_key) {
                    if let Some((conf, reason)) = judge_name(&self.id, &self.others, &inner, true) {
                        let path = format!("SOFTWARE\\{name}\\{inner}");
                        let (conf, reason) = self.unless_shared_key(hive, wow64, &path, conf, reason);
                        self.add(Kind::RegistryKey, conf, Self::reg_path(hive, wow64, &path), None, reason, None);
                    }
                }
            } else if let Some((conf, reason)) = judge_name(&self.id, &self.others, &name, false) {
                let path = format!("SOFTWARE\\{name}");
                let (conf, reason) = self.unless_shared_key(hive, wow64, &path, conf, reason);
                self.add(Kind::RegistryKey, conf, Self::reg_path(hive, wow64, &path), None, reason, None);
            }
        }
    }

    /// Start-with-Windows entries whose command points into the install folder.
    fn run_values(&mut self, hive: Hive, wow64: bool) {
        for sub in ["Run", "RunOnce"] {
            let path = format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\{sub}");
            let Some(key) = win::open(hive, &path, wow64) else { continue };
            for (name, data) in win::string_values(&key) {
                let hit = self.text_hits(&win::expand(&data));
                if hit {
                    self.add(Kind::RegistryValue, Confidence::Certain, Self::reg_path(hive, wow64, &path), Some(name), "Starts something from the program's install folder at sign-in".into(), None);
                } else if let Some((conf, reason)) = judge_name(&self.id, &self.others, &name, false) {
                    let conf = if self.dir.is_some() { Confidence::Check } else { conf };
                    self.add(Kind::RegistryValue, conf, Self::reg_path(hive, wow64, &path), Some(name), format!("Start-up entry: {reason}"), None);
                }
            }
        }
    }

    fn app_paths(&mut self, hive: Hive, wow64: bool) {
        let path = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths";
        let Some(root) = win::open(hive, path, wow64) else { return };
        for name in win::subkeys(&root) {
            let Some(k) = win::open(hive, &format!("{path}\\{name}"), wow64) else { continue };
            let target = win::string(&k, "").map(|s| win::expand(&s)).unwrap_or_default();
            if self.text_hits(&target) {
                self.add(Kind::RegistryKey, Confidence::Certain, Self::reg_path(hive, wow64, &format!("{path}\\{name}")), None, "Registers a program file from the install folder".into(), None);
            }
        }
    }

    fn services(&mut self) {
        let path = "SYSTEM\\CurrentControlSet\\Services";
        let Some(root) = win::open(HKLM, path, false) else {
            self.notes.push("Could not read the list of services.".into());
            return;
        };
        for name in win::subkeys(&root) {
            let Some(k) = win::open(HKLM, &format!("{path}\\{name}"), false) else { continue };
            let image = win::string(&k, "ImagePath").map(|s| win::expand(&s)).unwrap_or_default();
            let hit = self.text_hits(&image);
            if hit {
                let display = win::string(&k, "DisplayName").unwrap_or_else(|| name.clone());
                let kind = if win::dword(&k, "Type").is_some_and(|t| t & 0x3 != 0) { "Driver" } else { "Service" };
                self.add(Kind::Service, Confidence::Certain, name.clone(), None, format!("{kind} \"{display}\" runs from the program's install folder"), None);
            }
        }
    }

    fn tasks(&mut self) {
        let Some(root) = win::env_path("SystemRoot") else { return };
        let tasks = root.join("System32").join("Tasks");
        let mut stack = vec![tasks.clone()];
        let mut unreadable = 0;
        while let Some(dir) = stack.pop() {
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            for e in rd.flatten() {
                let path = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path.strip_prefix(&tasks).unwrap_or(&path).to_string_lossy().replace('/', "\\");
                let xml = match std::fs::read(&path) {
                    Ok(b) => b,
                    Err(_) => {
                        unreadable += 1;
                        continue;
                    }
                };
                let hit = self.bytes_hit(&xml);
                if hit {
                    self.add(Kind::ScheduledTask, Confidence::Certain, format!("\\{name}"), None, "Runs something from the program's install folder".into(), None);
                } else {
                    let leaf = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if let Some((conf, reason)) = judge_name(&self.id, &self.others, leaf, false) {
                        let conf = if self.dir.is_some() { Confidence::Check } else { conf };
                        self.add(Kind::ScheduledTask, conf, format!("\\{name}"), None, reason, None);
                    }
                }
            }
        }
        if unreadable > 0 {
            self.notes.push(format!("{unreadable} scheduled task entries could not be read. Run as administrator to see all of them."));
        }
    }
}
