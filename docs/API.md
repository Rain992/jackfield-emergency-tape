# API

| Where | Address | Key |
| --- | --- | --- |
| The player's own PC | `http://localhost:8105/api/v1` | Needed, unless sign-in is set to "Only from other computers" or "Never" |
| Other computers | `https://<pc>:8106/api/v1` | Always |
| Simple equipment | `http://<pc>:8107/api/v1` | Never. Only `/stations/<n>/ready`, `/playing` and `/state`. Off until turned on |

Equipment sends its key as the header `X-Api-Key`. It is not accepted in the address. The player makes its own certificate: programs should check its key's fingerprint instead of turning checks off. The connection code is `<key>.<fingerprint>`, where the fingerprint is the SHA-256 of the certificate's public key (SPKI), in base64url.

| Key | May |
| --- | --- |
| **Operator** | See the status, tapes and log, listen, and use the actions |
| **Manager** | Also upload, rename and delete tapes, and change playlists |
| **Admin** | Everything, on every station |

Operator and manager keys can be limited to some stations. Other stations then answer 404, as if they did not exist.

Errors are `{"ok":false,"error":"..."}`. 401 no key or a wrong one, 403 not allowed with this key, 404 no such thing, 409 not possible now, 421 wrong host name, 429 too many wrong keys.

Every station has a number that never changes. `GET /stations` lists them.

## For switching software

| GET | Answer |
| --- | --- |
| `/stations/<n>/ready` | `1` when sound is waiting and every output that is turned on works. **Ask this before switching** |
| `/stations/<n>/playing` | `1` while playing |
| `/stations/<n>/state` | `playing`, `stopping` or `stopped` |

Treat **no answer as not ready**. To put the tape on air: check `ready` is `1`, send `start`, wait until `playing` is `1`, then switch. Afterwards switch back first, then send `stop`.

**With a primary and a secondary,** both have the same stations and take the same keys. Only the one in use answers `1` to `ready`. The one on standby answers 409 to every action, with "standby" in the text. Ask both and use the one that is ready, or send `start` and `stop` to both. A command sent during the second or two of a changeover can be missed, so check `playing` afterwards and send it again if need be. The stream addresses do not change.

`POST /stations/<n>/actions/<name>`:

`start` (does nothing if already playing) · `stop` (fades out) · `toggle` · `restart` (from the top) · `next` · `previous` · `play`

`play` needs a body: `{"item": 2, "at": 30}` plays the second tape in the playlist from 30 seconds in. `next` and `previous` while stopped only get that tape ready.

    curl -X POST -H "X-Api-Key: <key>" http://localhost:8105/api/v1/stations/1/actions/start

An answer of `{"ok":true}` means the command was accepted. Sound follows within about a tenth of a second.

## Status

`GET /status` everything · `GET /stations/<n>/status` one station · `GET /ws` and `/stations/<n>/ws` the same, ten times a second over a WebSocket.

For the whole player: `product`, `version`, `programName`, `stations`, `pair` (`null` with only one PC), `clock`, `problems`, `cpu` (`pc` and `program`, in percent), `freeBytes` and `diskBytes` (room left on the disk with the tapes, and its whole size, which is 0 for the first moment after starting).

For each station: `id`, `name`, `state`, `playing`, `ready`, `tape` (`id`, `name`, `artist`, `title`), `jingle` (`true` while it is one), `item` and `items` (place in the playlist, from 1), `position`, `seconds`, `secondsLeft`, `levelDb`, `bufferSeconds`, `dropouts`, `output`, `problems` (a list of sentences), `logo` (a number that changes with the logo, or `null` if there is none), `libraryVersion` (goes up when tapes or the playlist change), `standby` (`true` if the other PC looks after this station), `pair` (`null` with only one PC, or `role`, `active`, `problem`, `otherAddress` and `otherFingerprint`, so equipment can find the other PC and check that it is the real one). New fields may be added. These will not change in v1.

## Tapes and playlist

| | |
| --- | --- |
| `GET /stations/<n>/tapes` | Tapes, playlist, unfinished uploads and free space |
| `PUT /stations/<n>/tapes/<id>` | `{"name": "..."}` |
| `DELETE /stations/<n>/tapes/<id>` | 409 while it is on the playlist |
| `POST /stations/<n>/tapes/<id>/check` | Check a failed one again |
| `GET /stations/<n>/tapes/<id>/sound` | The file, in pieces of up to 2 MB. Needs a `Range` header |
| `GET`, `PUT /stations/<n>/playlist` | `{"items": ["<tape id>", ...]}`. The order is the playing order |
| `GET`, `PUT /stations/<n>/jingles` | The same, for jingles. They play in turn |

A tape's `state` is `checking`, `ready` or `bad`. With it come `seconds`, `lufs`, `peak` (dBTP), `silenceSeconds`, `silenceAt`, `damaged`, `gainDb`, `startAt` and `mixAt` (where overlapping begins), `artist`, `title` and `sha256`, so you can prove that what arrived is what you sent.

## Uploading

The [tus](https://tus.io) standard, version 1.0, with creation and termination. Any tus client works. Send `Tus-Resumable: 1.0.0` with each request.

1. `POST /stations/<n>/uploads` with `Upload-Length: <bytes>` and `Upload-Metadata: filename <name in base64>`. The answer's `Location` is the upload.
2. `PATCH <location>` with `Upload-Offset: <bytes already there>`, `Content-Type: application/offset+octet-stream` and the next bytes, in pieces of any size.
3. After a break, `HEAD <location>` says how much arrived, in `Upload-Offset`. Carry on from there.
4. `DELETE <location>` gives up. Unfinished uploads are deleted after 48 hours.

415 not an audio file type · 413 too big · 507 not enough disk · 429 too many unfinished uploads · 423 another connection is still sending it.

## Signing in (for the web page)

People use `POST /sign-in` with `{"username", "password"}`. The answer is either a cookie, or `{"next": ...}`: `new-password` (send it all again with `newPassword`), `set-up` (put `secret` in an authenticator app, then send `code`) or `code`. `POST /sign-out` · `POST /password` with `{"password", "newPassword"}` · `GET /me`. Equipment should use a key instead: it needs none of this.

## Setting up (admin)

`POST /users` with `{"username", "role", "stations": [], "twoStep": true}` answers with a starting password · `POST /users/<id>/reset` · `DELETE /users/<id>`


`GET` and `PUT /settings` · `GET /devices` · `GET /streams` · `GET /stations/<n>/sdp` · `PUT` and `DELETE /stations/<n>/logo` (send a PNG, up to 1024 by 1024 and 512 kB; any key can `GET` it) · `POST /stations/<n>/message-test` with `{"message": {...}, "what": "song"}` (or `stopped`, `problem`, `problemOver`) · `GET /security` · `POST /keys` with `{"name", "role", "stations": []}` · `DELETE /keys/<id>` · `GET /certificate` · `POST /restart` · `POST /stop`. The event log is `GET /events` (any key).

`PUT /settings` replaces all settings, so read them first, change what you need, and send them all back. **Leaving a station out removes it.**

## Primary and secondary (admin)

`POST /pair/code` on the primary answers with a pairing code, once · `POST /pair/join` on the secondary with `{"address", "code"}` · `POST /pair/hand` on either hands over, or back. `GET /status` has `pair` with both PCs, `null` if there is only one. On a secondary, anything that is copied from the primary cannot be changed (409).

The other paths under `/pair/` are how the two copies talk. They take only the pairing key and may change without notice.
