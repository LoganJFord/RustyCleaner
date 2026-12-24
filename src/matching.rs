//! Decides whether a name or a path belongs to a program. No Windows calls
//! here, so all of these rules can be tested on any system.

use crate::model::{App, Confidence};

/// Names too general to identify a program.
const GENERIC: &[&str] = &[
    "app", "apps", "application", "bin", "binaries", "cache", "client", "common", "commonfiles",
    "config", "crashdumps", "current", "data", "desktop", "documents", "driver", "drivers", "editor",
    "engine", "files", "game", "games", "helper", "install", "installer", "launcher", "lib", "local",
    "logs", "main", "manager", "microsoft", "packages", "player", "program", "programs", "release",
    "server", "service", "setup", "software", "studio", "system", "temp", "tools", "uninstall",
    "uninstaller", "unins000", "update", "updater", "windows", "win32", "win64", "x64", "x86",
    "classes", "clients", "policies", "wow6432node",
];

const COMPANY_WORDS: &[&str] = &[
    "inc", "llc", "ltd", "limited", "corp", "corporation", "co", "company", "gmbh", "ag", "sa", "srl",
    "bv", "ab", "oy", "as", "plc", "pty", "sro", "the",
];

/// Lowercase letters and digits only. `+` and `#` stay, so that "Notepad++"
/// is not confused with Windows' own "Notepad".
pub fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '+' || *c == '#')
        .flat_map(char::to_lowercase)
        .collect()
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '#'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn usable(compacted: &str) -> bool {
    compacted.chars().count() >= 3
        && !compacted.chars().all(|c| c.is_ascii_digit())
        && !GENERIC.contains(&compacted)
}

/// "Mozilla Firefox 128.0 (x64 en-US)" becomes "Mozilla Firefox".
/// A plain trailing number stays: "Left 4 Dead 2" is not "Left 4 Dead".
pub fn clean_name(name: &str, version: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' if depth > 0 => depth -= 1,
            '®' | '™' | '©' => {}
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let mut parts: Vec<&str> = out.split_whitespace().collect();
    while parts.len() > 1 {
        let last = parts[parts.len() - 1].to_lowercase();
        let digits = last.strip_prefix('v').unwrap_or(&last);
        let is_version = digits.starts_with(|c: char| c.is_ascii_digit())
            && (digits.contains('.') || digits.len() < last.len() || (last == version && last.len() > 2));
        let is_noise = matches!(last.as_str(), "x64" | "x86" | "64-bit" | "32-bit" | "version" | "-");
        if !is_version && !is_noise {
            break;
        }
        parts.pop();
    }
    parts.join(" ")
}

/// Lowercase, backslashes, no quotes, no trailing slash.
pub fn normalize_path(p: &str) -> String {
    let p = p.trim().trim_matches('"').trim().replace('/', "\\").to_lowercase();
    let p = p.strip_prefix("\\\\?\\").or_else(|| p.strip_prefix("\\??\\")).unwrap_or(&p);
    p.trim_end_matches('\\').to_string()
}

/// True if `path` is `root` or somewhere below it. Both must be normalized.
pub fn is_within(path: &str, root: &str) -> bool {
    !root.is_empty() && path.strip_prefix(root).is_some_and(|r| r.is_empty() || r.starts_with('\\'))
}

/// True if `text` (a command line, for example) names `root` or something in it.
/// `root` must be normalized. "C:\Foo" does not match "C:\Foobar".
pub fn text_points_into(text: &str, root: &str) -> bool {
    if root.is_empty() {
        return false;
    }
    let text = text.replace('/', "\\").to_lowercase();
    text.match_indices(root).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + root.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric)
            && after.is_none_or(|c| matches!(c, '\\' | '"' | '\'' | '\0' | ';' | ',' | '|' | '<'))
    })
}

/// The same test for binary files such as shortcuts, which hold paths as
/// either single-byte or UTF-16 text.
pub fn bytes_point_into(bytes: &[u8], root: &str) -> bool {
    let single: String = bytes.iter().map(|&b| b as char).collect();
    if text_points_into(&single, root) {
        return true;
    }
    (0..2).any(|offset| {
        let units: Vec<u16> = bytes.get(offset..).unwrap_or_default().as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        text_points_into(&String::from_utf16_lossy(&units), root)
    })
}

/// The folder of the program file named in a command line or icon path.
pub fn folder_of_command(command: &str) -> Option<String> {
    let c = command.trim();
    let path = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        let lower = c.to_ascii_lowercase();
        let end = [".exe", ".ico", ".dll"].iter().filter_map(|e| lower.find(e)).min()? + 4;
        &c[..end]
    };
    let path = path.replace('/', "\\");
    let (dir, _) = path.rsplit_once('\\')?;
    (dir.len() > 3 && dir.as_bytes()[1] == b':').then(|| dir.to_string())
}

/// Folders that are never one program's own folder, so that a bad registry
/// entry can't claim, say, all of Program Files. `protected` is normalized.
pub fn is_safe_install_dir(dir: &str, protected: &[String]) -> bool {
    let d = normalize_path(dir);
    let absolute = d.len() > 3 && d.as_bytes()[1] == b':' && d.as_bytes()[2] == b'\\';
    absolute && !d.split('\\').any(|part| part == "..") && !protected.iter().any(|p| is_within(p, &d))
}

/// Everything a program may be known by.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    /// Names that identify it alone: product name, install folder, uninstall key.
    pub strong: Vec<String>,
    /// Weaker names: its .exe names, or its name without the publisher.
    pub weak: Vec<String>,
    pub publishers: Vec<String>,
    name_words: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameMatch {
    Exact,
    Weak,
    /// The program's full name followed by more words.
    StartsWith,
}

fn push(list: &mut Vec<String>, item: String) {
    if usable(&item) && !list.contains(&item) {
        list.push(item);
    }
}

impl Identity {
    pub fn new(app: &App, exe_stems: &[String]) -> Self {
        let mut id = Identity::default();
        let name = clean_name(&app.name, &app.version);
        push(&mut id.strong, compact(&name));
        if usable(&compact(&name)) {
            id.name_words = words(&name);
        }
        if let Some(dir) = &app.install_dir {
            let leaf = normalize_path(dir);
            push(&mut id.strong, compact(leaf.rsplit('\\').next().unwrap_or("")));
        }
        let key = app.registry_key.rsplit('\\').next().unwrap_or("");
        if !key.starts_with('{') {
            let key = key.strip_suffix("_is1").unwrap_or(key);
            if !key.starts_with('{') {
                push(&mut id.strong, compact(&clean_name(key, &app.version)));
            }
        }

        let company: Vec<String> =
            words(&app.publisher).into_iter().filter(|w| !COMPANY_WORDS.contains(&w.as_str())).collect();
        // "Microsoft" is on the generic list but is a valid publisher folder to look inside.
        for p in [company.concat(), company.first().cloned().unwrap_or_default()] {
            if p.chars().count() >= 3 && !id.publishers.contains(&p) {
                id.publishers.push(p);
            }
        }
        for n in [company.len(), 1] {
            if n > 0 && n <= company.len() && id.name_words.len() > n && id.name_words[..n] == company[..n] {
                push(&mut id.weak, id.name_words[n..].concat());
            }
        }
        for stem in exe_stems {
            push(&mut id.weak, compact(stem));
        }
        id.weak.retain(|w| !id.strong.contains(w));
        id
    }

    pub fn match_name(&self, name: &str) -> Option<NameMatch> {
        let c = compact(name);
        if self.strong.contains(&c) {
            return Some(NameMatch::Exact);
        }
        if self.weak.contains(&c) {
            return Some(NameMatch::Weak);
        }
        let w = words(name);
        let n = self.name_words.len();
        (n > 0 && self.name_words.concat().chars().count() >= 5 && w.len() > n && w[..n] == self.name_words[..])
            .then_some(NameMatch::StartsWith)
    }

    pub fn is_publisher(&self, name: &str) -> bool {
        self.publishers.contains(&compact(name))
    }
}

/// Another installed program, kept to avoid blaming its files on this one.
#[derive(Debug, Clone)]
pub struct Other {
    pub name: String,
    pub identity: Identity,
    pub dir: Option<String>,
}

/// Judges a folder or key by its name. `under_publisher` means its parent is
/// the publisher's folder, which makes a weak name good evidence.
pub fn judge_name(
    id: &Identity,
    others: &[Other],
    name: &str,
    under_publisher: bool,
) -> Option<(Confidence, String)> {
    let m = id.match_name(name)?;
    let rank = |m: NameMatch| match m {
        NameMatch::Exact => 2,
        NameMatch::Weak => 1,
        NameMatch::StartsWith => 0,
    };
    // Another program that claims the name as well as this one does, or better: "Photoshop" for Photoshop 2026 and 2027.
    let rival = others.iter().find(|o| o.identity.match_name(name).is_some_and(|om| rank(om) >= rank(m)));
    if let Some(o) = rival {
        // A weak name two programs share (node, for Photoshop's node.exe and Node.js) is no evidence at all
        // outside the publisher's folder.
        return (m == NameMatch::Exact || (m == NameMatch::Weak && under_publisher))
            .then(|| (Confidence::Check, format!("Has this program's name, but \"{}\" uses it too", o.name)));
    }
    // The publisher's own name ("Splice" for Splice INSTRUMENT) is shared with its stablemates.
    if id.is_publisher(name) {
        if let Some(o) = others.iter().find(|o| o.identity.publishers.iter().any(|p| id.publishers.contains(p))) {
            return Some((Confidence::Check, format!("Is the publisher's name, which \"{}\" shares", o.name)));
        }
    }
    Some(match m {
        NameMatch::Exact => (Confidence::Likely, "Has exactly this program's name".into()),
        NameMatch::Weak if under_publisher => {
            (Confidence::Likely, "Has this program's name, inside its publisher's folder".into())
        }
        NameMatch::Weak => (Confidence::Check, "Has a short name or .exe name this program uses".into()),
        NameMatch::StartsWith => (Confidence::Check, "Name starts with this program's name".into()),
    })
}

/// The other program, if any, whose exact name one of these (a folder's subfolders, a key's subkeys) carries:
/// a folder that holds another program's data is not this program's alone.
pub fn other_named(others: &[Other], names: impl IntoIterator<Item = String>) -> Option<&str> {
    names.into_iter().find_map(|n| {
        others.iter().find(|o| o.identity.match_name(&n) == Some(NameMatch::Exact)).map(|o| o.name.as_str())
    })
}

/// Case-insensitive search for programs by name. An exact name wins alone.
pub fn find_apps<'a>(apps: &'a [App], query: &str) -> Vec<&'a App> {
    let q = query.trim().to_lowercase();
    let exact: Vec<&App> = apps.iter().filter(|a| a.name.to_lowercase() == q).collect();
    if !exact.is_empty() || q.is_empty() {
        return exact;
    }
    apps.iter().filter(|a| a.name.to_lowercase().contains(&q)).collect()
}

/// Splits an uninstall command into program and arguments. MSI entries become
/// `msiexec.exe /x {product}` so Windows Installer handles them.
pub fn split_command(command: &str) -> Option<(String, String)> {
    let c = command.trim();
    if c.is_empty() {
        return None;
    }
    let lower = c.to_ascii_lowercase();
    if lower.contains("msiexec") {
        let start = c.find('{')?;
        let end = c[start..].find('}')? + start + 1;
        return Some(("msiexec.exe".into(), format!("/x {}", &c[start..end])));
    }
    if let Some(rest) = c.strip_prefix('"') {
        let (exe, args) = rest.split_once('"')?;
        return Some((exe.to_string(), args.trim().to_string()));
    }
    match lower.find(".exe") {
        Some(i) => Some((c[..i + 4].to_string(), c[i + 4..].trim().to_string())),
        None => c.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())).or(Some((c.to_string(), String::new()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_two_versions_share_is_only_a_check() {
        // (each is known as "photoshop" by its exe name)
        let stems = ["Photoshop".to_string()];
        let id = Identity::new(&app("Adobe Photoshop 2026", "Adobe Inc.", "", "Adobe Photoshop 2026"), &stems);
        let alone = judge_name(&id, &[], "Photoshop", true).unwrap();
        assert_eq!(alone.0, Confidence::Likely);
        let later = app("Adobe Photoshop 2027", "Adobe Inc.", "", "Adobe Photoshop 2027");
        let others = [Other { name: later.name.clone(), identity: Identity::new(&later, &stems), dir: None }];
        let shared = judge_name(&id, &others, "Photoshop", true).unwrap();
        assert_eq!(shared.0, Confidence::Check);
        assert!(shared.1.contains("Adobe Photoshop 2027"));
        // Photoshop ships node.exe; a Start Menu folder "node" is Node.js's, not a lead at all.
        let id = Identity::new(&app("Adobe Photoshop 2026", "Adobe Inc.", "", "Adobe Photoshop 2026"), &["node".to_string()]);
        let node = app("Node.js", "Node.js Foundation", "", "Node.js");
        let others = [Other { name: node.name.clone(), identity: Identity::new(&node, &["node".to_string()]), dir: None }];
        assert_eq!(judge_name(&id, &others, "node", false), None);
    }

    #[test]
    fn the_publishers_name_is_shared_with_its_other_programs() {
        let id = Identity::new(&app("Splice INSTRUMENT", "Splice", "C:\\Program Files\\Splice", "Splice INSTRUMENT"), &[]);
        assert_eq!(judge_name(&id, &[], "Splice", false).unwrap().0, Confidence::Likely);
        let others = [other(&app("Astra", "Splice", "", "Astra"))];
        let j = judge_name(&id, &others, "Splice", false).unwrap();
        assert_eq!(j.0, Confidence::Check);
        assert!(j.1.contains("Astra"));
        assert_eq!(other_named(&others, ["Sounds".to_string(), "Astra".to_string()]), Some("Astra"));
        assert_eq!(other_named(&others, ["Sounds".to_string()]), None);
    }

    fn app(name: &str, publisher: &str, dir: &str, key: &str) -> App {
        App {
            name: name.into(),
            publisher: publisher.into(),
            install_dir: (!dir.is_empty()).then(|| dir.into()),
            registry_key: format!("HKLM\\Uninstall\\{key}"),
            ..App::default()
        }
    }
    fn id(a: &App) -> Identity {
        Identity::new(a, &[])
    }
    fn other(a: &App) -> Other {
        Other { name: a.name.clone(), identity: id(a), dir: a.install_dir.as_deref().map(normalize_path) }
    }

    #[test]
    fn cleans_versions_but_keeps_sequel_numbers() {
        assert_eq!(clean_name("Mozilla Firefox (x64 en-US)", "128.0"), "Mozilla Firefox");
        assert_eq!(clean_name("7-Zip 24.08 (x64)", "24.08"), "7-Zip");
        assert_eq!(clean_name("Foo version 1.2.3", "1.2.3"), "Foo");
        assert_eq!(clean_name("Left 4 Dead 2", "2"), "Left 4 Dead 2");
        assert_eq!(clean_name("Thing v3", ""), "Thing");
    }

    #[test]
    fn notepad_plus_plus_is_not_notepad() {
        let i = id(&app("Notepad++ (64-bit x64)", "Notepad++ Team", "C:\\Program Files\\Notepad++", "Notepad++"));
        assert_eq!(i.match_name("Notepad++"), Some(NameMatch::Exact));
        assert_eq!(i.match_name("Notepad"), None);
    }

    #[test]
    fn path_checks_respect_folder_boundaries() {
        let root = normalize_path("C:/Program Files/Foo/");
        assert!(is_within("c:\\program files\\foo\\a.exe", &root));
        assert!(!is_within("c:\\program files\\foobar", &root));
        assert!(text_points_into("\"C:\\Program Files\\Foo\\a.exe\" /x", &root));
        assert!(text_points_into("C:\\Program Files\\Foo", &root));
        assert!(!text_points_into("C:\\Program Files\\Foo Two\\a.exe", &root));
        assert!(!text_points_into("anything", ""));
    }

    #[test]
    fn finds_paths_in_binary_files() {
        let root = "c:\\apps\\foo";
        let wide: Vec<u8> = "xC:\\Apps\\Foo\\a.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!bytes_point_into(&wide, root)); // "xC:" is not a drive
        let mut wide: Vec<u8> = " C:\\Apps\\Foo\\a.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(bytes_point_into(&wide, root));
        wide.insert(0, 0);
        assert!(bytes_point_into(&wide, root));
        assert!(bytes_point_into(b"\x01\0C:\\Apps\\Foo\\a.exe\0", root));
        assert!(!bytes_point_into(b"\0C:\\Apps\\Foobar\\a.exe\0", root));
    }

    #[test]
    fn refuses_shared_folders_as_install_folders() {
        let protected = vec!["c:\\program files".to_string(), "c:\\users\\me\\documents".to_string()];
        for bad in ["C:\\", "C:", "", "C:\\Program Files\\", "C:\\Users\\Me", "Foo", "C:\\Program Files\\Foo\\.."] {
            assert!(!is_safe_install_dir(bad, &protected), "{bad}");
        }
        assert!(is_safe_install_dir("C:\\Program Files\\Foo", &protected));
    }

    #[test]
    fn reads_folder_from_commands() {
        assert_eq!(folder_of_command("\"C:\\A B\\unins000.exe\" /S").as_deref(), Some("C:\\A B"));
        assert_eq!(folder_of_command("C:\\A B\\app.exe,0").as_deref(), Some("C:\\A B"));
        assert_eq!(folder_of_command("MsiExec.exe /X{123}"), None);
    }

    #[test]
    fn publisher_folder_makes_short_name_likely() {
        let i = id(&app("Google Chrome", "Google LLC", "", "Google Chrome"));
        assert!(i.is_publisher("Google"));
        assert_eq!(judge_name(&i, &[], "Chrome", true).unwrap().0, Confidence::Likely);
        assert_eq!(judge_name(&i, &[], "Chrome", false).unwrap().0, Confidence::Check);
        assert!(judge_name(&i, &[], "Update", true).is_none());
    }

    #[test]
    fn does_not_claim_another_programs_folder() {
        let one = app("Steam", "Valve", "C:\\Steam", "Steam");
        let two = app("Steam Link", "Valve", "C:\\SteamLink", "{1}");
        assert!(judge_name(&id(&one), &[other(&two)], "Steam Link", false).is_none());
        let py1 = app("Python 3.11.1", "PSF", "", "{1}");
        let py2 = app("Python 3.12.1", "PSF", "", "{2}");
        assert_eq!(judge_name(&id(&py1), &[other(&py2)], "Python", false).unwrap().0, Confidence::Check);
    }

    #[test]
    fn generic_names_never_match() {
        let i = Identity::new(&app("Setup", "X", "C:\\Foo\\bin", "{1}"), &["launcher".into(), "Update".into()]);
        for n in ["Setup", "bin", "Launcher", "update"] {
            assert_eq!(i.match_name(n), None, "{n}");
        }
    }

    #[test]
    fn splits_uninstall_commands() {
        assert_eq!(split_command("\"C:\\A B\\unins000.exe\" /SILENT"), Some(("C:\\A B\\unins000.exe".into(), "/SILENT".into())));
        assert_eq!(split_command("MsiExec.exe /I{1234-ABCD}"), Some(("msiexec.exe".into(), "/x {1234-ABCD}".into())));
        assert_eq!(split_command("C:\\Foo\\uninstall.exe --quiet"), Some(("C:\\Foo\\uninstall.exe".into(), "--quiet".into())));
        assert_eq!(split_command("   "), None);
    }

    #[test]
    fn exact_search_wins() {
        let apps = [app("Steam", "", "", "a"), app("Steam Link", "", "", "b")];
        assert_eq!(find_apps(&apps, "steam").len(), 1);
        assert_eq!(find_apps(&apps, "ste").len(), 2);
        assert!(find_apps(&apps, "").is_empty());
    }
}
