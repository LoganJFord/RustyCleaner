use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "RustyCleaner 0.1: finds what a program leaves on the computer. Reports only; deletes nothing.\n\n\
         rustycleaner list [text]      installed programs, or those whose name contains text\n\
         rustycleaner scan <name>      what belongs to the program with that name\n\
         rustycleaner scan <name> --json   the same, as JSON"
    );
    ExitCode::from(2)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("rustycleaner only knows Windows. Build it for a Windows target.");
    usage()
}

#[cfg(windows)]
fn main() -> ExitCode {
    use rustycleaner::matching::find_apps;
    use rustycleaner::model::Confidence;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let args: Vec<&str> = args.iter().filter(|a| *a != "--json").map(String::as_str).collect();
    let apps = rustycleaner::apps::installed();
    match args.as_slice() {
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
        ["scan", rest @ ..] if !rest.is_empty() => {
            let query = rest.join(" ");
            let hits = find_apps(&apps, &query);
            let app = match hits.as_slice() {
                [one] => *one,
                [] => {
                    eprintln!("No installed program is called \"{query}\". Try: rustycleaner list {query}");
                    return ExitCode::FAILURE;
                }
                many => {
                    eprintln!("\"{query}\" matches {} programs. Give the full name of one:", many.len());
                    for a in many {
                        eprintln!("  {}", a.name);
                    }
                    return ExitCode::FAILURE;
                }
            };
            let report = rustycleaner::scan::scan(app, &apps);
            if json {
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
            println!("\nNothing was changed. This version only reports.");
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
