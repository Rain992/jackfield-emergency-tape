# How the program is put together

For anyone who wants to understand it, change it, or make their own version. It says where things are and why, and the comments in each file say the rest. `docs/API.md` describes the API, and `docs/SECURITY.md` what is protected.

## In short

- The player is one program, written in Rust. The web page is inside it, so there is nothing else to install.
- Started normally, it is only a small supervisor. It starts a second copy of itself (`--engine`), which does the work, and starts it again if it ever stops.
- Every station has its own threads, its own tapes and its own outputs, so one can never hold up or change another.
- Everything the web page does goes through the same API that other equipment uses.

## From a file to the air

    a browser sends a file       src/uploads.rs   in pieces, and carries on after a break
      -> it is checked           src/check.rs     in a separate process, because a bad file can crash a decoder
      -> it joins the library    src/library.rs   tapes/<station>/library.json
      -> Start is pressed        src/player.rs    reads the playlist 10 seconds ahead
      -> any kind of file        src/decode.rs    becomes stereo at 48 kHz (src/resample.rs changes the rate)
      -> every millisecond       src/engine.rs    fades, meters, silence
      -> to the network or card  src/io.rs        AES67 packets (src/proto.rs), or the sound card

There is a queue between `player.rs` and `engine.rs`, and another between `engine.rs` and `io.rs`. They let a slow disk or a busy PC be slow without being heard.

**The audio thread** (`run` in `engine.rs`) is the one that must never be late. It may not allocate memory, wait, write to the log, or touch files or the network. It is told what to do by `Cmd`, and gives back what it has finished with as `Trash`, for another thread to free. `Machine` in the same file does the sound itself with no input or output, so it can be tested alone.

**AES67** needs every device to share a clock. `src/clock.rs` follows the PTP master on the network, and `src/discovery.rs` announces our streams and lists those of others.

## The threads

| Name | How many | What it does | Where |
| --- | --- | --- | --- |
| `audio-<station>` | one each | A millisecond of sound at a time | `engine.rs` |
| `tape-<station>` | one each | Reads files ahead, and carries out Start, Stop, Next | `player.rs` |
| `io-<station>` | one each | Opens the card and stream, and opens them again if they fail | `io.rs` |
| `monitor-<station>` | one each | Works out problems, and writes the station's events | `app.rs` |
| `messages` | one for each place | Tells other equipment what is playing | `messages.rs` |
| `checker` | one | Sends each new upload to be checked | `library.rs` |
| `clock`, `discovery` | one of each | PTP, and the list of streams | `clock.rs`, `discovery.rs` |
| `watch` | one | Processor, disk and problems of the whole program | `app.rs` |
| `pair`, `pair-copy` | one of each | The other PC: who plays, and copying | `pair.rs` |

The web servers share a few threads of their own, looked after by tokio. If any thread fails, the program ends and the supervisor starts it again. Only the `tape-` threads may survive a failure, because only they open files that people upload.

## The Rust files

| File | What is in it |
| --- | --- |
| `main.rs` | The supervisor, and starting everything |
| `app.rs` | `App`, which everything shares, and `Unit`, which is one station. Status, problems, the event log |
| `settings.rs` | Every setting, its usual value and its limits |
| `server.rs`, `api.rs` | The web servers, and the API. `need` says who may do what, and `guard` checks every request |
| `auth.rs` | Accounts, keys, sign-ins, and the certificate |
| `pair.rs` | Primary and secondary |
| `net.rs`, `platform.rs` | Network cards, and everything that differs between Windows and Linux. `unsafe` code is only allowed in `platform.rs` |
| `bigwav.rs` | WAV files over 4 GB |

The rest are in the picture above.

## The web page

Plain JavaScript in `web/`, with no framework, no packages and no build step. `index.html` loads the files in order. They are ordinary scripts and share their names, so a function in one can be used in all of them.

| File | What is in it |
| --- | --- |
| `theme.js` | Light or dark, before anything is drawn |
| `basics.js` | `el` makes elements, `api` asks the player, `time` and `size` write numbers |
| `status.js` | Receives the status ten times a second, and `draw` puts it on the page |
| `signin.js`, `qr.js` | Signing in, and the QR code for a phone |
| `player.js` | The Player page |
| `tapes.js`, `uploads.js` | The Tapes page, and sending files |
| `settings.js` | How Settings works: the controls, the list and Save |
| `settings-sections.js`, `settings-pair.js`, `settings-access.js` | What is in each section |
| `app.js` | Moving between pages, the event log, and starting everything |
| `app.css` | The look. Colours have names at the top, each with a light and a dark value |

The files are put inside the program when it is built, so **build again after changing one**, and then load the page again.

Text is always added as text (`el` does this) and never as HTML, because names come from uploads and from the network. The page may not load anything from anywhere else, and scripts may not be written inside `index.html`: the browser is told to refuse both.

## How to add something

**A setting.** Add a field to a struct in `settings.rs`, its usual value in `Default`, and a limit in `check` if it needs one. Decide in `take_shared` whether a secondary copies it. Then add a control to a section of the page, such as `numberBox("Name", "play.yourSetting")`. Files from older versions still open, because anything missing gets its usual value.

**Something in the API.** Write a function in `api.rs` and add its path in `router`. A new path needs an admin key until you add it to `need`, so forgetting is safe. Describe it in `docs/API.md`. Other equipment depends on the names that are there, so add to them and do not change them.

**A section of Settings.** Add its name to `SHARED_SECTIONS` or `STATION_SECTIONS` in `settings.js`, and a function with that name to `sections`.

**A new file for the page.** Add it to `index.html`, and to `router` in `api.rs`.

**Anything that makes sound, sends or announces.** Ask `Unit::active` first. It says whether this PC is the one that plays the station, or the other one of a pair is.

## Trying it without touching the real one

    cargo test
    cargo run

First make an empty folder, and tell your copy to use it, so that it has its own settings and tapes. In PowerShell: `$env:OBT_DIR = "C:\tape-test"`. If a real player runs on the same PC, give your copy other ports too: put this in `settings.json` in that folder.

    {"schemaVersion": 2, "general": {"port": 8205}, "access": {"port": 8206, "simplePort": 8207}}

Building uses the whole processor, which can disturb a player that is on air on the same PC. Build on another one, or with a low priority.

The tests inside the Rust files run with `cargo test` on Windows and Linux. The ones in `tests/` try the whole program, mostly on Linux with a pretend network, and the first lines of each say what it needs. `CLAUDE.md` lists the commands, and `docs/RELEASE-NOTES.md` says what has been tested with real equipment, and what has not.

Before you offer a change: `cargo test`, `cargo clippy --all-targets` and `cargo fmt --check` should have nothing to say.

## Rules that keep it safe

The full list is under "Rules that must stay true" in `CLAUDE.md`. The ones that are easiest to break without noticing:

1. The audio thread never waits for anything.
2. An uploaded file is never opened by the player until it has passed its check in the separate process.
3. `/ready` only says 1 when sound would really come out, because other equipment switches to it on the strength of that.
4. The page never shows an old status as if it were live.
5. Passwords and keys are shown once, kept only as a hash, and never logged.

## Making your own version

The licence is GPL-3.0: you may use, change and share it, and if you share it you must share your changes to the code under the same licence. The Companion module is MIT.

If your version may ever run beside this one, change these, so that the two do not use each other's things:

- the name in `Cargo.toml`, and the product name (search `src/` for `Jackfield Emergency Tape` and `jackfield-emergency-tape`)
- the settings folder, `JackfieldEmergencyTape` and `jackfield-emergency-tape`, in `platform.rs`
- the ports 8105, 8106 and 8107, in `settings.rs`
- the module's name, in `companion-module/package.json` and `companion-module/companion/manifest.json`

Several files began in Open Profanity Delay and are nearly the same there: `CLAUDE.md` lists them. A fault found in one is probably in the other.
