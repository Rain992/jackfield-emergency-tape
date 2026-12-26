//! Everything that is different on Windows lives here, and all of the program's `unsafe` code.
//!
//! There are two versions of `imp` with the same functions in them, and only one is built. To add something
//! that depends on the system, add it to both.

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::{Power::*, Registry::*, Threading::*};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::*};

    // The library that has the Windows functions does not include this one.
    #[link(name = "avrt")]
    unsafe extern "system" {
        fn AvSetMmThreadCharacteristicsW(
            task: *const u16,
            index: *mut u32,
        ) -> *mut core::ffi::c_void;
    }
    /// Text as Windows wants it: 16 bits a letter, and a zero at the end
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    /// Ask Windows to treat this thread as professional audio, so other programs do not hold it up.
    pub fn audio_thread() {
        let mut i = 0;
        unsafe {
            if AvSetMmThreadCharacteristicsW(wide("Pro Audio").as_ptr(), &mut i).is_null() {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            }
        }
    }
    /// Keeps the PC from going to sleep, and puts this program ahead of ordinary ones.
    pub fn stay_awake() {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
            SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
        }
    }
    /// Opens the web page in whatever browser the PC uses
    pub fn open_browser(url: &str) {
        unsafe {
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                wide(url).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
    }
    /// Tells whoever is at the PC something, and waits for OK. Only for when there is no web page to say it.
    pub fn message(text: &str) {
        unsafe {
            MessageBoxW(
                null_mut(),
                wide(text).as_ptr(),
                wide("Jackfield Emergency Tape").as_ptr(),
                MB_OK | MB_ICONWARNING,
            )
        };
    }
    /// Has the program start when this user signs in to Windows, or not
    pub fn start_with_windows(on: bool) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let (key, name) = (
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            wide("JackfieldEmergencyTape"),
        );
        let value = wide(&format!("\"{}\" --background", exe.display()));
        let r = unsafe {
            if on {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            } else {
                match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) {
                    2 => 0, // it was not there
                    r => r,
                }
            }
        };
        if r == 0 {
            Ok(())
        } else {
            Err(format!(
                "Windows would not change the startup setting (error {r})"
            ))
        }
    }
    /// Room left on the disk that holds `path`, and its whole size, in bytes.
    pub fn disk_space(path: &std::path::Path) -> Option<(u64, u64)> {
        let (mut n, mut all) = (0u64, 0u64);
        // SAFETY: `n` and `all` outlive the call, and Windows allows the last one to be left out.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide(path.to_str()?).as_ptr(),
                &mut n,
                &mut all,
                null_mut(),
            )
        };
        (ok != 0).then_some((n, all))
    }
    /// Runs this program again for slow work that must never get in the way of the sound.
    pub fn background(exe: &std::path::Path) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new(exe);
        c.creation_flags(CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS);
        c
    }
    /// (all time, idle time, this program's time), all in the same units and over every core
    pub fn cpu_times() -> Option<(u64, u64, u64)> {
        use windows_sys::Win32::Foundation::FILETIME;
        let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let z = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (z, z, z);
        let (mut a, mut b, mut k, mut u) = (z, z, z, z);
        unsafe {
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0
                || GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) == 0
            {
                return None;
            }
        }
        // Windows counts idle time as part of kernel time.
        Some((n(kernel) + n(user), n(idle), n(k) + n(u)))
    }
    /// This program's old name, from before version 0.4, may still be in the list of things to start.
    pub fn move_startup() {
        let (key, name) = (
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            wide("OpenBackupTape"),
        );
        if unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } == 0 {
            start_with_windows(true).ok();
        }
    }
    /// Where settings and tapes are kept: under the name it has now, and the old one
    pub fn folders() -> [std::path::PathBuf; 2] {
        let p = std::path::PathBuf::from(
            std::env::var_os("LOCALAPPDATA").unwrap_or("C:\\ProgramData".into()),
        );
        [p.join("JackfieldEmergencyTape"), p.join("OpenBackupTape")]
    }
    /// Without this, a black window would flash up when the program starts itself
    pub fn hide_console(c: &mut std::process::Command) {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
}

// Linux. What is empty here is not needed, or is still to be done for the Raspberry Pi.
#[cfg(not(windows))]
mod imp {
    pub fn audio_thread() {}
    pub fn stay_awake() {}
    pub fn open_browser(url: &str) {
        std::process::Command::new("xdg-open").arg(url).spawn().ok();
    }
    pub fn message(text: &str) {
        eprintln!("{text}");
    }
    pub fn start_with_windows(on: bool) -> Result<(), String> {
        if on {
            Err("Starting by itself is only built for Windows so far".into())
        } else {
            Ok(())
        }
    }
    /// Room left on the disk that holds `path`, and its whole size, in bytes.
    #[allow(unsafe_code)]
    pub fn disk_space(path: &std::path::Path) -> Option<(u64, u64)> {
        use std::os::unix::ffi::OsStrExt;
        let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `p` ends in a zero, and `s` is only read if the call says it was filled in.
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(p.as_ptr(), &mut s) == 0).then(|| {
                let size =
                    |blocks: libc::fsblkcnt_t| (blocks as u64).saturating_mul(s.f_frsize as u64);
                (size(s.f_bavail), size(s.f_blocks))
            })
        }
    }
    /// Runs this program again for slow work that must never get in the way of the sound.
    pub fn background(exe: &std::path::Path) -> std::process::Command {
        let mut c = std::process::Command::new("nice");
        c.arg("-n").arg("15").arg(exe);
        c
    }
    /// (all time, idle time, this program's time), all in the same units and over every core
    pub fn cpu_times() -> Option<(u64, u64, u64)> {
        let t = std::fs::read_to_string("/proc/stat").ok()?;
        let v: Vec<u64> = t
            .lines()
            .next()?
            .split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|x| x.parse().ok())
            .collect();
        let me = std::fs::read_to_string("/proc/self/stat").ok()?;
        let me: Vec<&str> = me.rsplit_once(')')?.1.split_whitespace().collect();
        let own = me.get(11)?.parse::<u64>().ok()? + me.get(12)?.parse::<u64>().ok()?;
        Some((v.iter().sum(), v.get(3)? + v.get(4)?, own))
    }
    pub fn move_startup() {}
    pub fn folders() -> [std::path::PathBuf; 2] {
        let p = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or(".".into()));
        [
            p.join(".config/jackfield-emergency-tape"),
            p.join(".config/open-backup-tape"),
        ]
    }
    pub fn hide_console(_: &mut std::process::Command) {}
}
pub use imp::*;

/// Room left on the disk that holds `path`, in bytes.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    disk_space(path).map(|(free, _)| free)
}
#[cfg(test)]
#[test]
fn the_disk_is_bigger_than_the_room_left_on_it() {
    let (free, all) = disk_space(&std::env::temp_dir()).unwrap();
    assert!(free > 0 && free <= all, "{free} of {all}");
}

/// Where settings and tapes are kept. Version 0.4 changed the program's name. If the old folder could
/// not be moved, it is used where it is, so nobody ever loses their tapes.
pub fn settings_dir() -> std::path::PathBuf {
    pick(imp::folders())
}
/// The old folder if it is the only one there
fn pick([new, old]: [std::path::PathBuf; 2]) -> std::path::PathBuf {
    if !new.exists() && old.exists() {
        old
    } else {
        new
    }
}
/// Moves the settings, accounts and tapes from the old name to the new one. Only call this when the
/// program is not already running.
pub fn take_over_old_name() {
    if std::env::var_os("OBT_DIR").is_none() {
        move_folder(imp::folders());
        imp::move_startup();
    }
}
/// The part of `take_over_old_name` that can be tested
fn move_folder([new, old]: [std::path::PathBuf; 2]) {
    // Starting the program made the new folder already. It is only cleared away if it is empty.
    std::fs::remove_dir(&new).ok();
    if old.exists() && !new.exists() {
        std::fs::rename(old, new).ok();
    }
}

#[cfg(test)]
#[test]
fn an_old_folder_is_taken_over_whole() {
    let d = crate::decode::tests::temp("move");
    let f = || [d.join("new"), d.join("old")];
    std::fs::create_dir_all(d.join("old/tapes/1")).unwrap();
    std::fs::write(d.join("old/tapes/1/a.wav"), "sound").unwrap();
    assert_eq!(
        pick(f()),
        d.join("old"),
        "used where it is until it is moved"
    );
    std::fs::create_dir(d.join("new")).unwrap();
    move_folder(f());
    assert_eq!(pick(f()), d.join("new"));
    assert_eq!(
        std::fs::read(d.join("new/tapes/1/a.wav")).unwrap(),
        b"sound"
    );
    // An old copy that comes back never replaces what is in use now.
    std::fs::create_dir_all(d.join("old")).unwrap();
    move_folder(f());
    assert_eq!(pick(f()), d.join("new"));
    assert!(d.join("new/tapes/1/a.wav").exists() && d.join("old").exists());
    std::fs::remove_dir_all(d).ok();
}
