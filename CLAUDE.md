# Jackfield Emergency Tape

Plays backup tapes for several radio stations, out of a sound card or as AES67. It is run from a web browser, the HTTP API or Bitfocus Companion. Rust, GPL-3.0. Windows 11 first; it also builds on Linux, and a Raspberry Pi may follow.

Read `docs/CODE.md` first: it is the map of the files, threads and steps, and says how to add things. `docs/API.md` is the API, `docs/SECURITY.md` is security, `docs/RELEASE-NOTES.md` says what has and has not been tested, and `README.md` is for users. Keep them right when the code changes.

## Before changing things

- Small steps. After each one it must build and pass `cargo test`. `cargo clippy --all-targets` and `cargo fmt --check` must have nothing to say.
- Ask the maintainer before: adding a crate, changing the settings format, the v1 API or the takeover rules, changing the layout of the Player page, or anything that installs a driver or needs admin rights.
- Never guess at an outside system's format. Leave a marked TODO and ask.
- Write the page, the documents and the comments in plain English.

## What it does not do

It never switches a station's feed, and never listens to a studio for silence. Other equipment does that, and relies on `/ready`, start, stop, and stream addresses that stay the same.

## Rules that must stay true

**Sound**

- One station must never hear, change or hold up another.
- The audio thread never allocates, waits, logs, or touches files or the network. Send it `Cmd`s. It gives old parts back as `Trash`.
- At full level with loudness off, what comes out is exactly what is in a 48 kHz file, through joins and going round. `tests/aes67_test.py` compares every sample.
- Loudness is changed at playing time. An uploaded file is never changed.
- A jump waits until the new sound is ready, so it is never a gap.
- `/ready` must never say 1 unless sound would really come out.
- A station waits for a Start command, unless "Always running" is on. It is off to begin with.

**Uploaded files**

- Never open one in the engine before it has passed its check in the separate process. The library can panic on a bad file (`rubbish_is_always_survivable` shows it).
- Only threads named `tape-` may survive a panic. Any other ends the program, so the supervisor starts it again.
- A file's name is only ever text. Files on the disk are named by the program.
- The first upload goes on an empty playlist by itself. Later ones never do.
- A logo reaches the player only as a small PNG, made by `settings-sections.js`. Never store or serve an SVG.

**Security**

- Every API request goes through `guard`. A new path needs an admin key unless it is added to `need` on purpose.
- The API always needs a station number. A command to the wrong station is worse than an error.
- Security starts on. It can all be turned off, and then the page must always say so.
- Unless security is off, the network page never opens without an admin account or key, and is encrypted. Only this PC can make the first account. The simple port can only read three values.
- Keys and starting passwords are shown once, stored only as a hash, and never logged. No password, code or secret is ever in the log or the API, except the phone secret while its owner is setting it up.
- It must all work on a network with no internet. The page loads nothing from anywhere else, and `web/qr.js` draws the QR code, so the secret goes nowhere.
- `unsafe` code only in `platform.rs`. No scripts inside `index.html`.

**The page**

- If it loses contact, it must say so clearly and not show old status.
- Green means playing or ready, red a problem. Orange is never used for a state. Check light and dark.

**Names, ports and settings**

- Other software reads `product`, `version`, `stations`, `pair` and `problems` from the API. Add fields, but do not rename or remove any.
- Ports 8105, 8106 and 8107, so that it can share a PC with Open Profanity Delay (8095 to 8097).
- Before its first public release it was called Open Backup Tape, and the code still knows that name. Settings and tapes under the old name (`OpenBackupTape`) are moved once, only when no copy is running (`platform::take_over_old_name`). If that fails, the old folder is used where it is. The test folder variable is still `OBT_DIR`, and the cookie `obt`.

## Primary and secondary (`src/pair.rs`)

- AES67 only. A station with only a sound card always plays from the primary, and a secondary never opens a sound card. Use `Unit::active` for anything new that makes sound, sends or announces.
- The secondary asks the primary four times a second (`beat`), and copies when `revision` changes. Only the secondary connects.
- Before taking over it listens (`heard`), and goes by the address the packets come from, because Windows can give a listener other streams.
- An old question can arrive seconds late after a break in the network. `boot` and `number` in `Beat` stop it being believed. Without them the primary took the tape back by itself.
- Data and audio can be on different network cards. If only the primary's audio is cut off they still talk, so it hands over by itself. Linux keeps the address of an unplugged card (`net::cable_in`). Windows takes it away at once.
- What belongs to one PC is not copied: `Settings::take_shared`.
- Leaving the pair must never put two PCs on one stream address: `change_role` in `api.rs`.

## Shared with Open Profanity Delay

`clock.rs`, `proto.rs`, `resample.rs`, `net.rs`, `discovery.rs`, `server.rs`, and most of `io.rs`, `platform.rs`, `main.rs` and the certificate half of `auth.rs` came from there. A fault fixed in one should be fixed in the other.

Take care with `clock.rs`. An early version worked old measurements out again after each speed change, so on Windows it swung further each time and let go of the clock. `locks_to_a_master_and_stays_locked` guards against that, with timing as rough as Windows gives. A short test on Linux does not show the fault.

## Testing

    cargo test
    python3 tests/player_test.py                 (big, broken and hostile uploads, crashes, playlists. BIG=6 for a 6 GB file)
    python3 tests/extras_test.py                 (jingles, overlaps and messages, by listening to the stream)
    sudo tests/run_network.sh                    (AES67 with a real PTP master. MANY=16 for 16 stations)
    sudo TEST=security_test tests/run_network.sh (attacks it from another address)
    sudo tests/run_pair.sh                       (primary and secondary on pretend PCs: power, cables, impostors)
    sudo TEST=tests/pair_two_networks_test.py tests/run_pair.sh     (audio on one card, data on another)
    sudo MODULE=<folder> TEST=tests/pair_companion_test.py tests/run_pair.sh   (Companion with two PCs)
    python3 tests/soundcard_test.py              (Linux with PulseAudio)
    companion-module/host-test.mjs               (Companion's own host library, including an impostor)

The scripts in `tests/` mostly need Linux: the first lines of each say what. Give a test copy its own folder and ports (see `docs/CODE.md`), and never build at full speed on a PC that is on air.

## Making a release

    cargo audit; npm audit
    ./release.sh <module .tgz>

`release.sh` makes the zip. Never give out a plain `cargo build`: it has the builder's username in it. Add a section to `docs/RELEASE-NOTES.md`, and make `docs/LIBRARIES.txt` again when `Cargo.lock` changes: it holds the licence texts of every library in the Windows and Linux programs.
