# RustyCleaner

A small Windows tool that finds what an installed program leaves on the computer: its folders, shortcuts,
registry keys, start-up entries, services and scheduled tasks, with the reason each one was matched.

**Double-click `rustycleaner.exe` to open the window**: pick a program on the left, untick anything you want to keep,
then *Uninstall and clean* (runs the program's own uninstaller first) or *Remove leftovers only*. Both ask for a second
click before anything happens. Tick several programs to uninstall them in one go: each program's own uninstaller runs
in turn, then its certain and very likely leftovers go, and "check first" items are left alone. Each group of findings
has a tick box that selects or clears all of it. The list shows each program's icon. The window follows rustyfiles' look (`look.json`: theme, colours, accent, font, text size)
when started as an add-on by rustyfiles 1.3.4 or later, and Windows' light/dark setting otherwise.

The same from a terminal:

```
rustycleaner list                  every installed program
rustycleaner list chrome           programs whose name contains "chrome"
rustycleaner scan "Google Chrome"  what belongs to that program; changes nothing
rustycleaner scan "Google Chrome" --json
rustycleaner scan "Microsoft Visual C++ 2005 Redistributable" --key {837b34e3   one of two with the same name, by its uninstall key
rustycleaner clean "Google Chrome" runs its uninstaller, scans again, shows what is left and asks before removing it
    --yes                 don't ask
    --all                 also remove the "check first" group
    --skip-uninstaller    only remove leftovers
rustycleaner registry              registry entries pointing at programs and files that are gone
rustycleaner registry --clean      removes them, after a backup of each key (--yes, --all as above)
rustycleaner --uninstall           removes RustyCleaner's own data (the backups)
```

Everything `clean` does can be undone: files and folders go to the Recycle Bin, and every registry key, start-up
entry, service and scheduled task is exported to `%LOCALAPPDATA%\RustyCleaner\backups\<program>-<time>\` before it is
deleted (open a `.reg` file to put a key back; `schtasks /Create /XML` restores a task). `what-was-done.json` there lists
every step and its result. Services, machine-wide keys and most tasks need a terminal run as administrator; each one that
fails says so and is left alone.

Findings come in three groups:

- **Certain**: the install folder, and anything that points into it (a shortcut, a Run entry, a service, a task).
- **Very likely**: a folder or key that has exactly the program's name, or its short name inside its publisher's folder.
- **Check before removing**: weaker name matches, things another installed program also claims, and anything
  in a personal folder such as Documents.

A folder that other programs live in too (all of `C:\Program Files\Adobe`, Steam's folder with its games) is never
offered whole; the report says so in a note. A shortcut or start-up entry that points into another program's part of
such a folder does not count as this program's.

Run it as administrator to see every scheduled task; without that, some task entries can't be read and the report says so.

## Build

Needs Rust. On Windows: `cargo build --release`. From Linux: `rustup target add x86_64-pc-windows-gnu`, install
`gcc-mingw-w64-x86-64`, then `cargo build --release --target x86_64-pc-windows-gnu`.

`cargo test` runs the matching rules on any system.

## Plan

1. Report only. Done.
2. Uninstall and clean, with everything going to the Recycle Bin and registry keys backed up first. Done.
3. A window that follows rustyfiles' look (`look.json`), its materials included. Done.
4. Listing as a rustyfiles add-on. `addon-entry.json` is the entry for rustyfiles' `addons.json`; a `vX.Y.Z` tag makes
   the release zips (`.github/workflows/release.yml`), whose SHA-256 and size go into the entry.
5. A registry cleaner: orphaned entries across the registry, with the same backups. Done: the Registry page, and `rustycleaner registry`.

## As a rustyfiles add-on

rustyfiles starts it with `--theme <system|light|dark|black> --lang <code>` and `RUSTYFILES_LOOK` pointing at `look.json`;
without those it looks for `look.json` two folders up and otherwise follows Windows' theme. It keeps nothing outside its
own folder but `%LOCALAPPDATA%\RustyCleaner` (the backups), which `--uninstall` removes. To try it before it is listed, run
`scripts\try-in-rustyfiles.ps1`: it starts a separate copy of rustyfiles (your settings untouched) whose add-on list is
`addons.local.json`, the same entry wrapped as a list.
