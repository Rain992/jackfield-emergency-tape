# Jackfield Emergency Tape

A free backup tape player for radio stations. When the studio goes quiet, it gives you something to put on air.

One PC can look after up to 16 stations, each with its own tapes. The sound goes out over your network as AES67, or through a sound card to a jack or XLR. You run it all from a web browser, in light or dark mode.

![The Player page, with four stations](docs/player.png)

> **This is a beta, and it comes as it is, with no warranty.** Please don't put it straight on air. Test it with your own equipment for at least a full day first, and pull some plugs on purpose to see what happens. If you only have one PC and it stops, your backup stops too: see [Primary and secondary](#primary-and-secondary).
>
> **Found a problem?** Please open an issue on this project's GitHub page. Tell us which version you have, what you did and what happened. If it's a security problem, follow [docs/SECURITY.md](docs/SECURITY.md) instead, so that it stays private until it's fixed.

## What puts it on air?

This program plays the tape, but it doesn't notice that your station has gone quiet, and it doesn't switch the tape to air. Something else has to do that, such as:

- a silence detector that changes over by itself
- your switching or routing software
- a person, with the desk or a button

You also need a way to start the tape. There are four:

- **The web page:** press **Start**.
- **Bitfocus Companion:** put a Start button on a Stream Deck or anything else Companion works with.
- **The API:** your switching software can check that the tape is ready, then start it. See [docs/API.md](docs/API.md).
- **Leave it running:** if your equipment can switch but can't send a Start command, choose **Always running** in **Settings, Playback**. The tape then repeats all the time, so it's always there to switch to.

If your silence detector only has a relay contact, it will need Companion, or a relay box that can use the API, in between.

## Getting started

You need a PC with Windows 11.

1. Unzip the folder into `C:\Program Files\JackfieldEmergencyTape`. Windows will ask for an administrator. That's a good thing, because it means other people and programs can't change the files later. The player doesn't need to be run as an administrator, so please don't.
2. Run `jackfield-emergency-tape.exe`. Windows may warn you that it doesn't know the publisher, because the program isn't signed. Choose **More info**, then **Run anyway**.
3. The page opens at <http://localhost:8105>. **Make your admin account.** You'll need a username, a password, and a free authenticator app on your phone, which works without internet. Then press **Upload a tape**.
4. In **Settings, Output**, choose AES67 or a sound card. For AES67, choose your network adapter in **Settings, Audio network** first.
5. To use the page from other computers, go to **Settings, Access and security** and follow the steps there.
6. In **Settings, General**, turn on **Start when this PC is signed in to**.

**If Windows Firewall asks**, allow the program on your broadcast network only. If you need to set the firewall up by hand, these are the incoming ports:

| Port | What it's for |
| --- | --- |
| UDP 319 and 320 | The network clock (PTP) |
| UDP 9875 | The list of AES67 streams |
| TCP 8106 | The web page and API, from other computers |
| TCP 8107 | Simple equipment. Off unless you turn it on |

## The Player page

All your stations are on one page, each with its own buttons.

| Button | What it does |
| --- | --- |
| **Start** | Plays straight away, because the sound is already loaded |
| **Stop** | Fades out. You have to press it twice, because it could take your backup off air |
| **Previous, Next** | Goes back or on by one tape |
| **From the top** | Starts the playlist again |

Green means **Playing**. **Ready** means the tape is stopped, but loaded and good to go. Red means there's a problem, and the page tells you what it is.

**Station logos:** you can add one for each station in **Settings, Stations and CPU**. PNG, JPEG, SVG and WebP all work, in any shape.

**Waiting or always running:** a station normally waits in silence until you press Start. Choose **Always running** in **Settings, Playback** to have it play all the time instead. Either way the output is always there, so your other equipment won't lose it.

**If the program crashes**, it starts itself again in under a second. If it was playing, it carries on, but from the top of the playlist.

## Tapes

- **Large files are fine.** The limit is 10 GB each, and you can raise it in **Settings, General**. If the connection drops or you close the page, choose the same file again and the upload carries on from where it stopped.
- **It plays** WAV, FLAC, MP3, MP2, AAC, M4A (AAC or ALAC), OGG Vorbis and AIFF, from 8 to 192 kHz. WAV files over 4 GB work too (RF64 and BW64). Opus and WMA don't. If a file has more than two channels, only the first two are used.
- **Every file is checked before it can be played.** The player reads it from start to end, measures how loud it is and looks for long silences. If a file fails, you can't add it to the playlist.
- **Your first tape goes on the playlist by itself.** After that you choose what goes on, so uploading the wrong file won't put it on air.
- **There's no gap between tapes.** Turn on **Shuffle** if you'd like a different order each time.
- **Loudness normalisation** plays every tape at the same level. It uses EBU R128, and starts at -23 LUFS. If your station is louder than that, set your usual level in **Settings, Playback**. Your files are never changed.
- **Each station has its own tapes.** If you remove a station, its tapes stay on the disk for 7 days in case it was a mistake.

## Songs and jingles

Your tape can be one long mix, or a playlist of separate songs. These two options help with songs. They're off until you turn them on, and each station has its own settings.

- **Overlap tracks** (**Settings, Playback**) starts each song as the last one fades away, up to 10 seconds early, and skips any silence at the start. If a song ends suddenly, it isn't overlapped.
- **Jingles** play after every so many tracks, taking turns. Upload them like any other tape and press **Use as jingle**, then choose how often they play in **Settings, Playback**.

## Showing what's playing elsewhere

**Settings, Messages** can tell your other equipment what's playing, and when a problem starts or clears. You could use it for a text display, a studio clock or a now-playing service on your own network.

It can send a web request (GET or POST, as text, JSON or a web form), or a TCP or UDP message, in whatever wording your equipment expects. It only sends songs while the tape is playing, and it leaves jingles out. Messages aren't encrypted, and can't be sent to `https` addresses.

The artist and title come from the file's tags, or from a name like `Artist - Title`. If they're wrong, press **Rename** and your name is used instead.

## Primary and secondary

You can have a second PC standing by, ready to take over the AES67 streams if the first one fails. You set everything up on the first PC, the **primary**. Its tapes, playlists, jingles, logos, settings, accounts and keys are copied to the second PC, the **secondary**, for you.

**Setting it up**

1. **On the primary:** in **Settings, Access and security**, allow other computers. Then in **Settings, Primary and secondary**, choose **Primary**, press Save, and press **Make a pairing code**.
2. **On the secondary:** choose its adapter in **Settings, Audio network**, and allow other computers. Then in **Settings, Primary and secondary**, choose **Secondary**, and type in the primary's address and the code.

**This replaces what's on the secondary.** From then on, people sign in to it with the primary's accounts. Any tapes that were only on the secondary are put aside for 7 days.

**When it takes over:** the secondary steps in when it hasn't heard from the primary for a second (you can change that) *and* it can't hear the primary's streams on the audio network. If only the link between the two PCs breaks, it stays quiet. It also steps in if the primary reports that its own audio network is unplugged.

You'll hear a gap of about a second and a half. Any station that was playing carries on from the same place, and the rest are ready to start. The stream addresses stay the same, so you don't have to change anything else.

**When it hands back:** when every tape has stopped, or when someone presses **Hand back**. It won't go back in the middle of a tape by itself, unless the secondary fails too.

**Good to know**

- Start and Stop have to reach whichever PC is in use. The Companion module takes care of this. Other equipment can send to both PCs, because the one standing by will refuse.
- Stations that only use a sound card can't be taken over. They always play from the primary.
- The secondary won't step in because one tape or one station has a problem while the primary is still running. You'll get an alert, and you can press **Hand over** yourself.
- If you keep audio on one network card (**Settings, Audio network**) and everything else on another (**Settings, Access and security**), set both PCs up the same way.

**Try it before you need it.** Start a tape, pull the primary's plug and listen. Then plug it back in and press **Hand back**.

## Bitfocus Companion

You need Companion 4.3 or newer.

1. In the player, go to **Settings, Access and security** and allow other computers. Under Equipment, make an operator key called Companion and press **Copy connection code**.
2. In Companion, open **Modules**, choose **Import module package**, and pick `jackfield-emergency-tape-companion-0.3.0.tgz`. It's in the folder you unzipped.
3. Add a **Jackfield Emergency Tape** connection for each station. Fill in the player's address, port 8106, the station number and the connection code. Then drag the buttons you want from **Presets**.

If you have a secondary, there's nothing more to set up. The module finds it and sends your buttons to the PC that's in use. Start and Stop keep trying for 8 seconds, so a press isn't lost while one PC takes over from the other.

**Be careful where you put Stop.** On the web page you have to press it twice, but in Companion once is enough.

## AES67

You need a PTP clock on your network. The streams are stereo, L24 or L16, at 48 kHz in 1 ms packets, and they're announced with SAP.

- **Dante:** turn on AES67 mode on the Dante device.
- **RAVENNA:** its own way of finding streams isn't included, so paste in the SDP instead.
- **Not included:** SIP, ST 2022-7, NMOS and native Dante.

## Who can use it

- **People** sign in with a username, a password and a code from their phone. You can turn the code off for someone if you need to. Add people in **Settings, Access and security**. Each person gets a starting password that works once.
- **Equipment**, such as Companion, uses a key instead.
- You can limit a person or a key to certain stations, or to just the buttons.

**Forgotten password or lost phone?** Another admin can press **Reset**. If you're the only admin, see [docs/SECURITY.md](docs/SECURITY.md), which also explains what is and isn't protected.

**You can turn security off**, either in the same place or with **Run without security** the first time you start. You can turn off the sign-ins, the encryption or both, and the page will always say so at the top. Only do this on a network that nobody else can get to.

## For developers

To build it yourself, install Rust from <https://rustup.rs>, then run:

    cargo test
    cargo build --release

[docs/CODE.md](docs/CODE.md) is a map of the code, for anyone who wants to understand it, change it or make their own version.

Settings, tapes and the event log are kept in `%LOCALAPPDATA%\JackfieldEmergencyTape`, which other ordinary Windows users can't open. On Linux they're in `~/.config/jackfield-emergency-tape`.

## Licence

Copyright © 2026 Jackfield Emergency Tape contributors. This is free software: you can use, change and share it under version 3 of the GPL. It comes with no warranty. See `LICENSE` for the full terms.

The Companion module is MIT, like most Companion modules. The fonts are IBM Plex Sans Condensed and JetBrains Mono, under the SIL Open Font Licence (see `web/fonts`).
