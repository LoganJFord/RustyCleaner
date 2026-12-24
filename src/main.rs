#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "RustyCleaner 0.1: finds what a program leaves on the computer. Reports only; deletes nothing.\n\n\
         rustycleaner list [text]      installed programs, or those whose name contains text\n\
         rustycleaner scan <name>      what belongs to the program with that name\n\
         rustycleaner scan <name> --json   the same, as JSON\n\
         rustycleaner clean <name>     run its uninstaller, then remove what is left (asks first)\n\
           --yes            do not ask\n\
           --all            also remove the \"check first\" group\n\
           --skip-uninstaller   only remove leftovers\n\
         rustycleaner registry         registry entries that point at programs and files that are gone\n\
         rustycleaner registry --clean remove them (asks first; --yes, --all as above)\n\
         rustycleaner --uninstall      remove RustyCleaner's own data (backups)"
    );
    ExitCode::from(2)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("rustycleaner only knows Windows. Build it for a Windows target.");
    usage()
}

#[cfg(windows)]
fn cleanout_own() -> Result<String, String> {
    rustycleaner::clean::remove_own_data()
}

#[cfg(windows)]
fn main() -> ExitCode {
    use rustycleaner::matching::find_apps;
    use rustycleaner::model::Confidence;

    let args: Vec<String> = std::env::args().skip(1).collect();
    // No command: the window. (rustyfiles starts it with --theme and --lang only.)
    let is_cli = args.iter().any(|a| matches!(a.as_str(), "list" | "scan" | "clean" | "registry" | "--uninstall" | "--help" | "-h"));
    if !is_cli {
        return ExitCode::from(rustycleaner::ui::run(&args) as u8);
    }
    unsafe {
        // A windowed program has no console; borrow the one it was started from.
        let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
    let flag = |f: &str| args.iter().any(|a| a == f);
    let (json, yes, all, skip_uninstaller, do_clean) = (flag("--json"), flag("--yes"), flag("--all"), flag("--skip-uninstaller"), flag("--clean"));
    if flag("--uninstall") {
        return match cleanout_own() {
            Ok(m) => {
                println!("{m}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    // --key <text>: picks one of several programs with the same name by its uninstall key.
    let key_filter = args.iter().position(|a| a == "--key").and_then(|i| args.get(i + 1)).cloned();
    let args: Vec<&str> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && !(*i > 0 && args[i - 1] == "--key"))
        .map(|(_, a)| a.as_str())
        .collect();
    let apps = rustycleaner::apps::installed();
    match args.as_slice() {
        ["registry"] => {
            let findings = rustycleaner::registry::scan();
            if json && !do_clean {
                println!("{}", serde_json::to_string_pretty(&findings).unwrap());
                return ExitCode::SUCCESS;
            }
            for (conf, title) in [(Confidence::Likely, "Pointing at something that is gone"), (Confidence::Check, "Check before removing")] {
                let group: Vec<_> = findings.iter().filter(|f| f.confidence == conf).collect();
                if group.is_empty() {
                    continue;
                }
                println!("== {title} ({})", group.len());
                for f in group {
                    let value = f.value.as_deref().map(|v| format!("  value \"{v}\"")).unwrap_or_default();
                    println!("{:<15} {}{}\n{:<15}   {}", f.kind.label(), f.location, value, "", f.reason);
                }
            }
            if findings.is_empty() {
                println!("Nothing found: every checked entry points at something that exists.");
            }
            if !do_clean {
                println!("\nNothing was changed.");
                return ExitCode::SUCCESS;
            }
            let chosen: Vec<_> = findings.iter().filter(|f| all || f.confidence != Confidence::Check).cloned().collect();
            if chosen.is_empty() {
                println!("\nNothing to remove.");
                return ExitCode::SUCCESS;
            }
            println!("\n{} entries will be removed. Each key is exported to a backup first.", chosen.len());
            if !yes {
                print!("Go ahead? [y/N] ");
                use std::io::Write;
                let _ = std::io::stdout().flush();
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                if !line.trim().eq_ignore_ascii_case("y") {
                    println!("Nothing was changed.");
                    return ExitCode::SUCCESS;
                }
            }
            let registry_app = rustycleaner::model::App { name: "Registry".into(), ..Default::default() };
            let mut cleaner = match rustycleaner::clean::Cleaner::new(&registry_app) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            cleaner.remove(&chosen);
            let failed = cleaner.done.iter().filter(|d| !d.ok).count();
            for d in &cleaner.done {
                println!("{} {}{}\n      {}", if d.ok { "ok  " } else { "FAIL" }, d.finding.location, d.finding.value.as_deref().map(|v| format!("  value \"{v}\"")).unwrap_or_default(), d.detail);
            }
            println!("\n{} removed, {} failed. Backups: {}", cleaner.done.len() - failed, failed, cleaner.backup_dir.display());
            if failed > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        ["list", rest @ ..] => {
            let query = rest.join(" ");
            let hits: Vec<_> = if query.is_empty() { apps.iter().collect() } else { find_apps(&apps, &query) };
            if json {
                println!("{}", serde_json::to_string_pretty(&hits).unwrap());
            } else {
                for a in &hits {
                    let dir = a.install_dir.as_deref().unwrap_or("(no install folder recorded)");
                    println!("{}\t{}\t{}\t{}", a.name, a.version, a.publisher, dir);
                }
                eprintln!("{} programs", hits.len());
            }
            ExitCode::SUCCESS
        }
        [verb @ ("scan" | "clean"), rest @ ..] if !rest.is_empty() => {
            let query = rest.join(" ");
            let mut hits = find_apps(&apps, &query);
            if let Some(k) = &key_filter {
                hits.retain(|a| a.registry_key.to_lowercase().contains(&k.to_lowercase()));
            }
            let app = match hits.as_slice() {
                [one] => *one,
                [] => {
                    eprintln!("No installed program is called \"{query}\". Try: rustycleaner list {query}");
                    return ExitCode::FAILURE;
                }
                many => {
                    eprintln!("\"{query}\" matches {} programs. Give the full name of one, or --key <part of its uninstall key>:", many.len());
                    for a in many {
                        eprintln!("  {}  {}  {}", a.name, a.version, a.registry_key);
                    }
                    return ExitCode::FAILURE;
                }
            };
            let mut report = rustycleaner::scan::scan(app, &apps);
            if *verb == "clean" && !skip_uninstaller && !report.app.uninstall_command.is_empty() {
                println!("Running the program's own uninstaller: {}", report.app.uninstall_command);
                match rustycleaner::clean::run_uninstaller(&report.app) {
                    Ok(code) => println!("The uninstaller finished with code {code}. Looking at what is left..."),
                    Err(e) => println!("The uninstaller did not run ({e}). Looking at what is there anyway..."),
                }
                let apps = rustycleaner::apps::installed();
                report = rustycleaner::scan::scan(app, &apps);
            }
            if json && *verb == "scan" {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                return ExitCode::SUCCESS;
            }
            println!("{} {}", report.app.name, report.app.version);
            if !report.app.publisher.is_empty() {
                println!("by {}", report.app.publisher);
            }
            println!("Install folder: {}", report.app.install_dir.as_deref().unwrap_or("(not recorded)"));
            println!("Uninstaller:    {}", if report.app.uninstall_command.is_empty() { "(none)" } else { &report.app.uninstall_command });
            for (conf, title) in [
                (Confidence::Certain, "Certainly this program's"),
                (Confidence::Likely, "Very likely this program's"),
                (Confidence::Check, "Check before removing"),
            ] {
                let group: Vec<_> = report.findings.iter().filter(|f| f.confidence == conf).collect();
                if group.is_empty() {
                    continue;
                }
                println!("\n== {title} ({})", group.len());
                for f in group {
                    let size = match f.size_bytes {
                        Some(b) if b >= 1 << 20 => format!("  [{:.1} MB]", b as f64 / (1u64 << 20) as f64),
                        Some(b) if b > 0 => format!("  [{:.0} KB]", (b as f64 / 1024.0).max(1.0)),
                        _ => String::new(),
                    };
                    let value = f.value.as_deref().map(|v| format!("  value \"{v}\"")).unwrap_or_default();
                    println!("{:<15} {}{}{}", f.kind.label(), f.location, value, size);
                    println!("{:<15}   {}", "", f.reason);
                }
            }
            if !report.notes.is_empty() {
                println!("\nNotes:");
                for n in &report.notes {
                    println!("- {n}");
                }
            }
            if *verb == "scan" {
                println!("\nNothing was changed.");
                return ExitCode::SUCCESS;
            }
            let chosen: Vec<_> = report
                .findings
                .iter()
                .filter(|f| all || f.confidence != Confidence::Check)
                .cloned()
                .collect();
            if chosen.is_empty() {
                println!("\nNothing left to remove.");
                return ExitCode::SUCCESS;
            }
            println!("\n{} items will be removed{}. Files go to the Recycle Bin; keys, services and tasks are backed up first.",
                chosen.len(), if all { "" } else { " (the \"check first\" group stays unless you pass --all)" });
            if !yes {
                print!("Go ahead? [y/N] ");
                use std::io::Write;
                let _ = std::io::stdout().flush();
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                if !line.trim().eq_ignore_ascii_case("y") {
                    println!("Nothing was changed.");
                    return ExitCode::SUCCESS;
                }
            }
            let mut cleaner = match rustycleaner::clean::Cleaner::new(&report.app) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            cleaner.remove(&chosen);
            let failed = cleaner.done.iter().filter(|d| !d.ok).count();
            for d in &cleaner.done {
                println!("{} {:<15} {}{}\n{:<17}   {}", if d.ok { "ok  " } else { "FAIL" }, d.finding.kind.label(), d.finding.location,
                    d.finding.value.as_deref().map(|v| format!("  value \"{v}\"")).unwrap_or_default(), "", d.detail);
            }
            println!("\n{} removed, {} failed. Backups: {}", cleaner.done.len() - failed, failed, cleaner.backup_dir.display());
            if failed > 0 {
                println!("Items that failed with access denied need a terminal run as administrator.");
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&cleaner.done).unwrap());
            }
            if failed > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        _ => usage(),
    }
}
