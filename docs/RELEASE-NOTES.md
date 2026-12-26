# Release notes

## 0.6.0-beta.1

The first public beta, for Windows 11. **It is a beta, and comes as it is, with no warranty.** Test it off air with your own equipment before you rely on it.

### What it does

Keeps a tape ready to start for each of up to 16 radio stations. Sound goes out by AES67 or a sound card. It is worked from a web browser, the API or Bitfocus Companion. A second PC can stand by and take over the AES67 streams.

It does not switch your station over to the tape. Your switching does that.

### What has been tested on Windows 11

- **This version:** 45 seconds of AES67 inside one PC, with every sample right. 45 seconds through a sound card, with no gaps. Uploads that break off, broken and hostile files, crashes, and wrong keys and passwords.
- **The private version before it (0.5):** 24 hours through a virtual sound card, with no gaps. AES67 for three minutes on a real network, following a PTP clock. Two real PCs as primary and secondary, with cables pulled and programs stopped. Companion 5.1.0.

### What has not been tested

- AES67 for a whole day
- A hardware PTP clock, or Livewire+, RAVENNA or Dante equipment
- A sound card that is unplugged while it plays
- A primary that loses its power completely, on real PCs
- Linux and Raspberry Pi. The code is there, but this release is for Windows only

### Known limits

- After a crash the playlist starts from the top, not from where it was.
- Tapes are kept on the same disk as the settings.
- For the first minute or two after a sound card opens, the pitch can be up to 0.2% out. It cannot be heard.
- The program is not signed, so Windows says that it does not know the publisher.

### Reporting a problem

Open an issue on GitHub. Say which version, what you did and what happened, and add the lines from the Event log around that time. **Look through them first:** they can hold names, station names and network addresses. For a security problem, see [SECURITY.md](SECURITY.md).
