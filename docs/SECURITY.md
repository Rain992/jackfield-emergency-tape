# Security

Nothing connected to a network is unhackable. The aim is that getting in is hard, that someone who gets in can do little, and that the backup keeps playing.

## What the program does

- **Closed to begin with.** Only a browser on the same PC can reach it, and nothing works until an admin account has been made there.
- **People sign in with a username, a password and a code from their phone.** A stolen password is no use by itself. Codes work once, and with no internet (the standard is RFC 6238). Passwords must be long (12 characters, or 15 without the phone), and easy ones are refused. They are stored with a salt and 400,000 rounds of PBKDF2-SHA-512, so a stolen file is of little use.
- **Not even an admin knows anyone's password.** A new account gets a starting password that works once.
- **Encrypted.** Other computers use HTTPS (TLS 1.2 or 1.3), on one chosen network adapter.
- **A key for each piece of equipment,** made by the program (120 random bits), so they cannot be guessed. Only a hash is stored. Removing one stops it at once and leaves the rest alone. The event log says which key did what.
- **Three levels, and only the stations you choose.** Your switching software should have an operator key: if it is broken into, it still cannot delete a tape or change a setting.
- **Five wrong tries from one address** and it has to wait, longer each time.
- **Only listed addresses** may connect, or only the adapter's own network if the list is empty.
- **Other web sites are shut out,** including cross-site requests and DNS rebinding. The page loads nothing from the internet.
- **Limits** on connections, request size and time, so a flood does not disturb the sound.
- Written in Rust, which rules out most memory faults. The program's own "unsafe" code is one small file that talks to Windows and Linux. It runs as an ordinary user.

- **Closed pages sign themselves out:** admins and managers after an hour, operators after 12 hours.

## Primary and secondary

- The secondary connects to the primary, always encrypted. The pairing code holds a key, which proves the secondary, and the fingerprint of the primary's certificate, which proves the primary. An impostor on either side is refused, and is sent nothing.
- The pairing key opens only the paths that copying needs, and an admin key does not open those. Wrong tries are limited as for any key. Making a new code stops the old one.
- **The secondary holds everything the primary does,** including the accounts (as hashes) and the secrets for phone codes. Look after both PCs equally well.
- Every tape is checked against its SHA-256 after copying.
- `pair.json` on the secondary holds the pairing key, readable only by the Windows user that runs the player. It is never in the settings, the log or the API.
- The secondary decides whether the primary has gone by listening to the audio network, which has no passwords. Someone on that network could send from the primary's address to keep the secondary quiet.

## Turning it off

In **Settings, Access and security**, or at the first start:

| Setting | What you lose |
| --- | --- |
| Sign in only from other computers | Anyone who can use this PC can change everything |
| Never sign in | Anyone who can open the page or reach the API can stop the backup, delete tapes and change everything |
| No encryption | Passwords and keys can be read by others on the network. The Companion module stops working |

With "Never sign in" or no encryption, the page shows a warning at the top all the time. In every case the event log says who turned it off. The list of allowed addresses, the checks on uploaded files, and the block on other web sites always stay on: they cost nothing to use, and the last one stops a web page someone happens to visit from controlling the player.

## Uploaded files

An audio file from outside is the easiest way to attack a player, so:

- Each upload is checked by a **separate process**. A file made to crash the reader only crashes the check. This was tested with a file that really does crash it.
- Files that fail can never be put on the playlist. The player also catches faults while playing, and skips to the next tape.
- Files are kept under names the program makes up. The name a file came with is only ever shown as text.
- Only audio file types are accepted. Nothing uploaded is ever run.
- Size, number and free disk space are limited, and 1 GB is always left free.
- **Logos** need an admin. The browser turns any picture into a small PNG before sending it, and the player accepts nothing else, so an SVG with a script inside never reaches it.

## What it cannot do

- **AES67, PTP and SAP have no passwords or encryption.** Someone on the audio network can disturb the shared clock, flood the network, or send to the same address. Only the network itself can prevent that.
- **Messages to other equipment are not encrypted.** Only an admin can choose where they go. The address is never written in the log, because it may hold a password.
- **The simple port is not encrypted.** Someone on that network could give your switching a false answer. Software that can use HTTPS and a key should do so.
- **It cannot tell what is on a tape.** Someone with a manager key can upload anything. Listen before you add it to the playlist.
- **Someone with control of the PC controls the player.**

## Checklist

1. Keep the broadcast network separate, with no Wi-Fi and no internet.
2. Install in Program Files. Run it from a standard Windows account, not an administrator.
3. Do not use the PC for web browsing, email or unknown USB sticks.
4. Allow only the addresses that need it.
5. Give out operator keys unless someone really needs more. Limit manager keys to their own station.
6. Have two admin accounts, so one can reset the other. Use a password manager. Remove an account when its owner leaves.
7. Keep this PC's clock right, or phone codes stop working. Half a minute out is allowed.
8. A network that is not connected still needs updates. Bring them in on a clean, checked USB stick, and compare the download with SHA256SUMS.txt.
9. Look at the event log now and then, and practise switching to the tape.

## Lost your password or phone, and no other admin?

On the player's PC, as the same Windows user, run `jackfield-emergency-tape.exe --reset-keys`. The sound stops for a moment, all accounts and keys are removed, and network access is turned off. Tapes and playlists are kept.

## Found a security problem?

Please do not open a public issue for it. On the project's GitHub page choose **Security**, then **Report a vulnerability**, which only the owner can read. Never send a real key, password or pairing code.

## How it was tested

`tests/security_test.py` attacks a running player from another network address, with no key, with every level of key and account, with stolen passwords, as a hostile web site, and with floods. `tests/player_test.py` uploads broken and hostile files while a station plays. `tests/pair_test.py` tries the pairing paths with the wrong keys, an old code and an impostor. Those three run on Linux, last on version 0.5. The most important parts were run again on Windows for 0.6.0-beta.1. `cargo audit` and `npm audit` found no known faults in the libraries on 26 December 2026. **No independent person has tested it yet.**
