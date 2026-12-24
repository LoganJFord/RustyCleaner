# RustyCleaner

A small Windows tool that finds what an installed program leaves on the computer: its folders, shortcuts,
registry keys, start-up entries, services and scheduled tasks, with the reason each one was matched.

**This version only reports. It deletes nothing.**

```
rustycleaner list                 every installed program
rustycleaner list chrome          programs whose name contains "chrome"
rustycleaner scan "Google Chrome" what belongs to that program
rustycleaner scan "Google Chrome" --json
```

Findings come in three groups:

- **Certain**: the install folder, and anything that points into it (a shortcut, a Run entry, a service, a task).
- **Very likely**: a folder or key that has exactly the program's name, or its short name inside its publisher's folder.
- **Check before removing**: weaker name matches, things another installed program also claims, and anything
  in a personal folder such as Documents.

Run it as administrator to see every scheduled task; without that, some task entries can't be read and the report says so.

## Build

Needs Rust. On Windows: `cargo build --release`. From Linux: `rustup target add x86_64-pc-windows-gnu`, install
`gcc-mingw-w64-x86-64`, then `cargo build --release --target x86_64-pc-windows-gnu`.

`cargo test` runs the matching rules on any system.

## Plan

1. Report only (this).
2. Uninstall and clean, with everything going to the Recycle Bin and registry keys backed up first.
3. A window that follows rustyfiles' look (`look.json`).
4. Listing as a rustyfiles add-on.
