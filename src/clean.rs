//! Removes what the scan found. Everything is undoable: files and folders go
//! to the Recycle Bin, and a registry key, service or task is exported to a
//! backup folder before it is deleted.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, ShellExecuteExW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::model::{App, Finding, Kind};
use crate::win;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ERROR_ELEVATION_REQUIRED: i32 = 740;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// RustyCleaner's own data folder: backups live here. `--uninstall` removes it.
pub fn data_dir() -> Option<PathBuf> {
    win::env_path("LOCALAPPDATA").map(|p| p.join("RustyCleaner"))
}

/// Sends a file or folder to the Recycle Bin.
pub fn recycle(path: &Path) -> Result<(), String> {
    let mut from = wide(&path.to_string_lossy());
    from.push(0); // the list is double-null-terminated
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    match rc {
        0 if op.fAnyOperationsAborted == 0 => Ok(()),
        0 => Err("the operation was cancelled".into()),
        0x7A | 0x78 => Err("too large for the Recycle Bin; skipped rather than deleted for good".into()),
        0x20 | 0x21 => Err("in use by a running program".into()),
        0x05 => Err("access denied; run as administrator".into()),
        other => Err(format!("Windows error 0x{other:X}")),
    }
}

/// Runs a program and waits for it. If Windows wants an administrator prompt,
/// asks for it (UAC) and waits again.
pub fn run_and_wait(exe: &str, args: &str) -> Result<i32, String> {
    let direct = Command::new(exe).raw_arg(args).status();
    match direct {
        Ok(status) => return Ok(status.code().unwrap_or(-1)),
        Err(e) if e.raw_os_error() != Some(ERROR_ELEVATION_REQUIRED) => {
            return Err(format!("could not start {exe}: {e}"));
        }
        Err(_) => {}
    }
    let verb = wide("runas");
    let file = wide(exe);
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: std::ptr::null_mut(),
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: std::ptr::null(),
        nShow: SW_SHOWNORMAL,
        hInstApp: std::ptr::null_mut(),
        lpIDList: std::ptr::null_mut(),
        lpClass: std::ptr::null(),
        hkeyClass: std::ptr::null_mut(),
        dwHotKey: 0,
        Anonymous: unsafe { std::mem::zeroed() },
        hProcess: std::ptr::null_mut(),
    };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 || info.hProcess.is_null() || info.hProcess == INVALID_HANDLE_VALUE {
        return Err("the administrator prompt was declined or the program could not start".into());
    }
    let mut code: u32 = 0;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Ok(code as i32)
}

pub fn run_uninstaller(app: &App) -> Result<i32, String> {
    let (exe, args) = crate::matching::split_command(&app.uninstall_command).ok_or("the program has no uninstaller")?;
    run_and_wait(&exe, &args)
}

#[derive(Debug, Serialize)]
pub struct Done {
    pub finding: Finding,
    pub ok: bool,
    pub detail: String,
}

pub struct Cleaner {
    pub backup_dir: PathBuf,
    pub done: Vec<Done>,
}

fn safe_file_name(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).take(80).collect()
}

fn tool_error(tool: &str, out: &std::process::Output) -> String {
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        format!("{tool} failed with code {}", out.status.code().unwrap_or(-1))
    } else {
        format!("{tool}: {text}")
    }
}

fn hidden(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NO_WINDOW)
}

impl Cleaner {
    /// Makes the backup folder for this run.
    pub fn new(app: &App) -> Result<Self, String> {
        let base = data_dir().ok_or("LOCALAPPDATA is not set")?;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let dir = base.join("backups").join(format!("{}-{stamp}", safe_file_name(&app.name)));
        std::fs::create_dir_all(&dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
        Ok(Cleaner { backup_dir: dir, done: Vec::new() })
    }

    fn backup_path(&self, finding: &Finding, ext: &str) -> PathBuf {
        let n = self.done.len();
        self.backup_dir.join(format!("{n:03}-{}.{ext}", safe_file_name(finding.location.rsplit('\\').next().unwrap_or("item"))))
    }

    /// `reg.exe export` writes a .reg file that restores the key when opened.
    /// A WOW6432Node path is exported from the 32-bit view it really lives in.
    fn export_key(&self, finding: &Finding, key: &str) -> Result<PathBuf, String> {
        let file = self.backup_path(finding, "reg");
        let wow64 = key.to_ascii_lowercase().contains("\\wow6432node\\");
        let plain = key.replacen("\\WOW6432Node", "", 1).replacen("\\wow6432node", "", 1);
        let mut cmd = Command::new("reg.exe");
        cmd.args(["export", &plain, &file.to_string_lossy(), "/y"]);
        if wow64 {
            cmd.arg("/reg:32");
        }
        let status = hidden(&mut cmd)
            .status()
            .map_err(|e| format!("could not run reg.exe: {e}"))?;
        if status.success() && file.is_file() {
            Ok(file)
        } else {
            Err("could not back up the key, so it was left alone".into())
        }
    }

    fn remove_one(&self, f: &Finding) -> Result<String, String> {
        match f.kind {
            Kind::Folder | Kind::File | Kind::Shortcut => {
                let p = Path::new(&f.location);
                if !p.exists() {
                    return Ok("already gone".into());
                }
                recycle(p).map(|_| "sent to the Recycle Bin".into())
            }
            Kind::RegistryKey => {
                let (hive, path, wow64) = split_reg_path(&f.location)?;
                let backup = self.export_key(f, &f.location)?;
                let view = if wow64 { winreg::enums::KEY_WOW64_32KEY } else { winreg::enums::KEY_WOW64_64KEY };
                // A file type or program type sits right under HKEY_CLASSES_ROOT; elsewhere a hive's direct children are never ours.
                let (parent, leaf) = match path.rsplit_once('\\') {
                    Some(pair) => pair,
                    None if hive.name == win::HKCR.name => ("", path.as_str()),
                    None => return Err("refusing to delete a key right under a hive".into()),
                };
                let parent_key = winreg::RegKey::predef(hive.key)
                    .open_subkey_with_flags(parent, winreg::enums::KEY_ALL_ACCESS | view)
                    .map_err(|e| format!("could not open the parent key: {e}"))?;
                parent_key.delete_subkey_all(leaf).map_err(|e| format!("{e}; backup at {}", backup.display()))?;
                Ok(format!("deleted; backup at {}", backup.display()))
            }
            Kind::RegistryValue => {
                let (hive, path, wow64) = split_reg_path(&f.location)?;
                let value = f.value.as_deref().ok_or("no value name")?;
                let backup = self.export_key(f, &f.location)?;
                let view = if wow64 { winreg::enums::KEY_WOW64_32KEY } else { winreg::enums::KEY_WOW64_64KEY };
                let key = winreg::RegKey::predef(hive.key)
                    .open_subkey_with_flags(&path, winreg::enums::KEY_ALL_ACCESS | view)
                    .map_err(|e| format!("could not open the key: {e}"))?;
                key.delete_value(value).map_err(|e| format!("{e}; backup at {}", backup.display()))?;
                Ok(format!("deleted; backup at {}", backup.display()))
            }
            Kind::Service => {
                let key = format!("HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\{}", f.location);
                let backup = self.export_key(f, &key)?;
                let _ = hidden(&mut Command::new("sc.exe")).args(["stop", &f.location]).status();
                let out = hidden(&mut Command::new("sc.exe"))
                    .args(["delete", &f.location])
                    .output()
                    .map_err(|e| format!("could not run sc.exe: {e}"))?;
                if out.status.success() {
                    Ok(format!("stopped and deleted; backup at {}", backup.display()))
                } else {
                    Err(tool_error("sc.exe", &out))
                }
            }
            Kind::ScheduledTask => {
                let xml = hidden(&mut Command::new("schtasks.exe"))
                    .args(["/Query", "/TN", &f.location, "/XML"])
                    .output()
                    .map_err(|e| format!("could not run schtasks.exe: {e}"))?;
                if !xml.status.success() {
                    return Err("could not back up the task, so it was left alone".into());
                }
                let backup = self.backup_path(f, "xml");
                std::fs::write(&backup, &xml.stdout).map_err(|e| e.to_string())?;
                let out = hidden(&mut Command::new("schtasks.exe"))
                    .args(["/Delete", "/TN", &f.location, "/F"])
                    .output()
                    .map_err(|e| format!("could not run schtasks.exe: {e}"))?;
                if out.status.success() {
                    Ok(format!("deleted; backup at {}", backup.display()))
                } else {
                    Err(tool_error("schtasks.exe", &out))
                }
            }
        }
    }

    /// Removes the findings in a safe order: tasks and services first (they
    /// may hold files open), then start-up entries, keys, shortcuts, folders.
    pub fn remove(&mut self, findings: &[Finding]) {
        let mut order: Vec<&Finding> = findings.iter().collect();
        order.sort_by_key(|f| match f.kind {
            Kind::ScheduledTask => 0,
            Kind::Service => 1,
            Kind::RegistryValue => 2,
            Kind::RegistryKey => 3,
            Kind::Shortcut | Kind::File => 4,
            Kind::Folder => 5,
        });
        for f in order {
            let result = self.remove_one(f);
            self.done.push(Done { finding: f.clone(), ok: result.is_ok(), detail: result.unwrap_or_else(|e| e) });
        }
        let manifest = self.backup_dir.join("what-was-done.json");
        let _ = std::fs::write(&manifest, serde_json::to_vec_pretty(&self.done).unwrap_or_default());
    }
}

/// "HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Foo" → (HKLM, "SOFTWARE\Foo", wow64=true).
pub fn split_reg_path(full: &str) -> Result<(win::Hive, String, bool), String> {
    let (hive_name, path) = full.split_once('\\').ok_or("not a registry path")?;
    let hive = match hive_name {
        "HKEY_LOCAL_MACHINE" => win::HKLM,
        "HKEY_CURRENT_USER" => win::HKCU,
        "HKEY_CLASSES_ROOT" => win::HKCR,
        _ => return Err(format!("unsupported hive {hive_name}")),
    };
    let wow64 = path.to_ascii_lowercase().contains("\\wow6432node\\") || path.to_ascii_lowercase().starts_with("software\\wow6432node");
    let path = path.replacen("\\WOW6432Node", "", 1).replacen("\\wow6432node", "", 1);
    if path.is_empty() {
        return Err("refusing to touch a hive root".into());
    }
    Ok((hive, path, wow64))
}

/// `--uninstall`: removes RustyCleaner's own data, the backups included.
pub fn remove_own_data() -> Result<String, String> {
    match data_dir() {
        Some(d) if d.is_dir() => {
            std::fs::remove_dir_all(&d).map_err(|e| format!("could not remove {}: {e}", d.display()))?;
            Ok(format!("removed {}", d.display()))
        }
        _ => Ok("nothing to remove".into()),
    }
}
