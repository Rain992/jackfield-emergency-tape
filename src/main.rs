//! Jackfield Emergency Tape.
//!
//! Started normally, this program is only a small supervisor: it starts a second copy of itself with
//! `--engine`, which does the work, and starts it again straight away if it ever stops.
//!
//! New here? `docs/CODE.md` is a map of the program: which file does what, and how sound gets from an
//! uploaded file to the network.
#![deny(unsafe_code)] // only platform.rs, which talks to Windows, may use it
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod auth;
mod bigwav;
mod check;
mod clock;
mod decode;
mod discovery;
mod engine;
mod io;
mod library;
mod messages;
mod net;
mod pair;
mod platform;
mod player;
mod proto;
mod resample;
mod server;
mod settings;
mod uploads;

use settings::Settings;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

// How `--engine` tells the supervisor why it ended.
/// Start me again: something needs a clean start.
pub const EXIT_RESTART: i32 = 10;
/// Another program has the web page's port, so starting again would not help.
pub const EXIT_PORT: i32 = 11;
/// Only a deliberate stop uses this. Every other ending, even a "successful" one, is treated as a crash.
pub const EXIT_STOP: i32 = 12;
/// A panic, which has already been printed
pub const EXIT_CRASH: i32 = 13;

/// Where settings and the event log are kept. OBT_DIR lets tests use somewhere else.
pub fn dir() -> PathBuf {
    std::env::var_os("OBT_DIR").map_or_else(platform::settings_dir, PathBuf::from)
}

/// `--reset-keys` leaves this file in the settings folder, and the running program acts on it.
pub const RESET_FILE: &str = "reset-keys";

/// For someone who has lost the admin key. It can only be done on this PC, as the same Windows user.
pub fn reset_keys(app: &app::App) {
    std::fs::remove_file(dir().join(RESET_FILE)).ok();
    app.auth.forget_everything();
    let mut s = app.settings.lock().unwrap();
    s.access = Default::default();
    s.save().ok();
    drop(s);
    app.log(
        "warning",
        "Security: all accounts and keys were removed on this PC, and network access is off",
    );
}

/// Only this user may look inside. On Windows the folder is already private to the Windows user.
fn prepare_folder() {
    let d = dir();
    std::fs::create_dir_all(&d).ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).ok();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [a, file] = &args[..]
        && a == "--check"
    {
        return check::child(std::path::Path::new(file));
    }
    prepare_folder();
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--help") || has("--version") {
        println!(
            "Jackfield Emergency Tape {}\n\n  --background   do not open the web page at the start\n  --reset-keys   remove all accounts and keys, and turn network access off (for a lost password)\n\nEverything else is set up in the web page.",
            env!("CARGO_PKG_VERSION")
        );
    } else if has("--reset-keys") {
        std::fs::write(dir().join(RESET_FILE), "").ok();
        platform::message(
            "All accounts and keys are removed and network access is off. Open the player's page on this PC to make a new admin account.",
        );
    } else if has("--engine") {
        engine_process();
    } else {
        supervise(!has("--background"));
    }
}

/// Is there a copy of this program on that port? Something else there does not count.
fn already_running(port: u16) -> bool {
    let try_it = || -> std::io::Result<bool> {
        let mut s = std::net::TcpStream::connect_timeout(
            &([127, 0, 0, 1], port).into(),
            Duration::from_millis(500),
        )?;
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        s.write_all(b"GET /api/v1/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut t = String::new();
        s.read_to_string(&mut t)?;
        // The second name is what this program said before version 0.4.
        Ok(t.contains("jackfield-emergency-tape") || t.contains("open-backup-tape"))
    };
    try_it().unwrap_or(false)
}

/// Starts the program, and starts it again whenever it ends, until it is stopped on purpose. `show` = open
/// the web page. If the program is running already, that is all it does.
fn supervise(show: bool) {
    let page = || format!("http://localhost:{}/", Settings::load().0.general.port);
    if already_running(Settings::load().0.general.port) {
        if show {
            platform::open_browser(&page());
        }
        return;
    }
    platform::take_over_old_name();
    prepare_folder();
    let mut show = show;
    let mut quick = 0u32;
    loop {
        let began = Instant::now();
        let mut c = std::process::Command::new(std::env::current_exe().expect("own path"));
        c.arg("--engine");
        platform::hide_console(&mut c);
        let mut child = match c.spawn() {
            Ok(c) => c,
            Err(e) => {
                platform::message(&format!(
                    "The emergency tape player could not be started: {e}"
                ));
                return;
            }
        };
        if show {
            show = false;
            let port = Settings::load().0.general.port;
            // Give it up to four seconds to answer.
            for _ in 0..40 {
                if already_running(port) {
                    platform::open_browser(&page());
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        match child.wait().ok().and_then(|s| s.code()) {
            Some(EXIT_STOP) => return,
            Some(EXIT_PORT) => {
                platform::message(&format!(
                    "Port {} on this PC is already used by another program. Close that program, or change \"port\" in {}",
                    Settings::load().0.general.port,
                    Settings::path().display()
                ));
                return;
            }
            _ => {}
        }
        // Restart at once the first few times. After that, wait a little between tries.
        quick = if began.elapsed() > Duration::from_secs(60) {
            0
        } else {
            quick + 1
        };
        std::thread::sleep(Duration::from_millis(if quick < 3 { 50 } else { 2000 }));
    }
}

/// The program itself
fn engine_process() {
    // A fault in the file reader is caught, and only skips that file. A fault anywhere else ends the
    // program, so the supervisor starts a clean one.
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        usual(p);
        let reader = std::thread::current()
            .name()
            .is_some_and(|n| n.starts_with("tape-"));
        if !reader {
            std::process::exit(EXIT_CRASH);
        }
    }));
    platform::stay_awake();
    let (settings, warning) = Settings::load();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let app = Arc::new(app::App::new(settings));
    app.log(
        "info",
        format!("Started, version {}", env!("CARGO_PKG_VERSION")),
    );
    if let Some(w) = warning {
        app.log("problem", w);
    }
    app.apply(true); // starts every station

    // What the stations share. Each of these has a thread of its own, and runs until the program ends.
    type Work = fn(Arc<app::App>);
    let jobs: [(&str, Work); 6] = [
        ("checker", library::checker),
        ("clock", io::manage_clock),
        ("discovery", discovery::run),
        ("watch", app::watch),
        ("pair", pair::run),
        ("pair-copy", pair::copy),
    ];
    for (name, job) in jobs {
        let a = app.clone();
        app::thread(name, move || job(a));
    }
    rt.block_on(server::run(app));
}
