"use strict";

// The Tapes page of one station: its playlist, jingles and library. The uploads shown on it are in uploads.js.

// `library` is this station's tapes, playlist, jingles and unfinished uploads, as the player sent them.
// `previewing` is the tape being listened to in this browser, which has nothing to do with what is on air.
let library = null,
  previewing = null;

// A square button with a drawing on it. `label` is what a screen reader says.
const icon = (d, label, onclick, off) =>
  el("button", { class: "sq", "aria-label": label, title: label, onclick, disabled: off }, svg(d, 2.5));
const UP_ARROW = "M12 19V5M5 12l7-7 7 7",
  DOWN_ARROW = "M12 5v14M5 12l7 7 7-7";

// Asks for the library again. `draw` in status.js calls it whenever the player says it has changed.
async function loadTapes() {
  const id = stationId;
  try {
    const t = await api("stations/" + id + "/tapes");
    if (id === stationId) {
      library = t;
      if (page === "tapes") drawTapes();
    }
  } catch (e) {
    oops(e);
  }
}

// Saves the whole playlist: a list of tape numbers, in order
const savePlaylist = (items) =>
  api("stations/" + stationId + "/playlist", { method: "PUT", json: { items } }).then(loadTapes, oops);

// The line under a tape: how long, what kind of file, how loud and how big
function tapeFacts(t) {
  return [
    time(t.seconds),
    (t.kind || t.type.toUpperCase()).replace(/^PCM_\D*(\d+).*/, "PCM $1-bit"),
    t.rate / 1000 + " kHz",
    t.channels === 1 ? "mono" : t.channels === 2 ? "stereo" : t.channels + " channels",
    t.lufs == null ? "silent" : t.lufs.toFixed(1) + " LUFS",
    t.gainDb ? (t.gainDb > 0 ? "turned up " : "turned down ") + Math.abs(t.gainDb).toFixed(1) + " dB" : "",
    size(t.bytes),
  ]
    .filter(Boolean)
    .join(" · ");
}

// Saves which tapes are jingles, in the order they take turns
const saveJingles = (items) =>
  api("stations/" + stationId + "/jingles", { method: "PUT", json: { items } }).then(loadTapes, oops);

// The dashed box that files are dropped on or chosen with
function dropArea() {
  return el(
    "div",
    {
      id: "drop",
      ondragover: (e) => {
        e.preventDefault();
        e.currentTarget.classList.add("over");
      },
      ondragleave: (e) => e.currentTarget.classList.remove("over"),
      ondrop: (e) => {
        e.preventDefault();
        e.currentTarget.classList.remove("over");
        takeFiles(e.dataTransfer.files);
      },
    },
    el(
      "div",
      {},
      el("p", {}, el("b", {}, "Drop audio files here, or choose them.")),
      el(
        "p",
        { class: "hint" },
        "WAV, FLAC, MP3, MP2, AAC, M4A, OGG or AIFF, up to " +
          size(library.maxFileBytes) +
          " each. Room for " +
          size(library.freeBytes) +
          ". A broken upload carries on from where it stopped.",
      ),
    ),
    el(
      "button",
      {
        class: "main",
        onclick: () => {
          const f = el("input", {
            type: "file",
            multiple: true,
            accept: library.types.map((t) => "." + t).join(","),
            onchange: () => takeFiles(f.files),
          });
          f.click();
        },
      },
      "Choose files",
    ),
  );
}

// Uploads that are running from this page, and unfinished ones the player still holds part of
function uploadRows(edit) {
  const mine = uploadJobs.filter((j) => j.station === stationId),
    idle = library.uploads.filter((u) => !mine.some((j) => j.id === u.id));
  return (
    mine.length + idle.length > 0 &&
    el(
      "div",
      { class: "rows ups" },
      mine.map((j) =>
        el(
          "div",
          { "data-job": j.n },
          el("div", {}, el("b", {}, j.file.name), el("p", { class: "hint" })),
          el("div", { class: "btns" }, el("button", { onclick: () => cancelJob(j) }, "Cancel")),
          el("div", { class: "track wide" }, el("i")),
        ),
      ),
      idle.map((u) =>
        el(
          "div",
          {},
          el(
            "div",
            {},
            el("b", {}, u.name + "." + u.type),
            el(
              "p",
              { class: "hint" },
              "Unfinished: " +
                size(u.offset) +
                " of " +
                size(u.length) +
                " is here (" +
                u.by +
                "). To carry on, choose the same file again.",
            ),
          ),
          edit &&
            el(
              "div",
              { class: "btns" },
              el(
                "button",
                {
                  onclick: () =>
                    tusRequest("stations/" + stationId + "/uploads/" + u.id, "DELETE").then(loadTapes, oops),
                },
                "Cancel upload",
              ),
            ),
        ),
      ),
    )
  );
}

// The playlist, in order. `byId` finds a tape by its number.
function playlistRows(byId, edit) {
  const playlist = library.playlist;
  // Swaps a tape with the one above (-1) or below (1) it
  const move = (i, d) => {
    const n = [...playlist];
    [n[i], n[i + d]] = [n[i + d], n[i]];
    savePlaylist(n);
  };
  return el(
    "div",
    { class: "rows list" },
    playlist.length
      ? playlist.map((id, i) => {
          const t = byId[id] || { name: "?", seconds: 0 };
          return el(
            "div",
            { "data-place": i + 1 },
            el("span", { class: "mono" }, String(i + 1)),
            el("b", {}, t.name),
            el("span", { class: "mono" }, time(t.seconds)),
            el(
              "div",
              { class: "btns" },
              el("button", { onclick: () => command("play", { item: i + 1, at: 0 }) }, "Play"),
              edit && [
                icon(UP_ARROW, "Move up", () => move(i, -1), i === 0),
                icon(DOWN_ARROW, "Move down", () => move(i, 1), i === playlist.length - 1),
                el(
                  "button",
                  {
                    onclick: () => {
                      if (
                        playlist.length > 1 ||
                        confirm(
                          "That is the only tape on the playlist. Without it this station has no backup. Remove it?",
                        )
                      )
                        savePlaylist(playlist.filter((_, x) => x !== i));
                    },
                  },
                  "Remove",
                ),
              ],
            ),
          );
        })
      : el(
          "div",
          {},
          el(
            "p",
            { class: "hint", style: "grid-column:1/-1" },
            "Nothing yet. The first tape you upload goes on by itself.",
          ),
        ),
  );
}

// The jingles, or nothing at all when the station does not use any
function jingleRows(byId, edit) {
  const jingles = library.jingles || [],
    every = library.jingleEvery;
  return (
    (jingles.length > 0 || every > 0) && [
      el(
        "div",
        { class: "head" },
        el("h2", {}, "Jingles"),
        el(
          "span",
          { class: "hint" },
          every
            ? "One after every " + (every === 1 ? "track" : every + " tracks")
            : "Not used yet: turn them on in Settings, Playback",
        ),
      ),
      el(
        "div",
        { class: "rows list jingles" },
        jingles.length
          ? jingles.map((id, i) => {
              const t = byId[id] || { name: "?", seconds: 0 };
              return el(
                "div",
                {},
                el("span", { class: "mono" }, String(i + 1)),
                el("b", {}, t.name),
                el("span", { class: "mono" }, time(t.seconds)),
                el(
                  "div",
                  { class: "btns" },
                  edit &&
                    el("button", { onclick: () => saveJingles(jingles.filter((_, x) => x !== i)) }, "Remove"),
                ),
              );
            })
          : el(
              "div",
              {},
              el(
                "p",
                { class: "hint", style: "grid-column:1/-1" },
                "None yet. Upload some, then press Use as jingle.",
              ),
            ),
      ),
    ]
  );
}

// One tape in the library, with everything that can be done to it
function libraryRow(t, edit) {
  const jingles = library.jingles || [],
    on = library.playlist.includes(t.id),
    jin = jingles.includes(t.id);
  return el(
    "div",
    { "data-tape": t.id },
    el(
      "div",
      {},
      el("b", {}, t.name),
      t.state === "ready"
        ? el("p", { class: "hint" }, tapeFacts(t))
        : el(
            "p",
            { class: t.state === "bad" ? "bad-text hint" : "hint" },
            t.state === "bad" ? "Cannot be used: " + t.error : "Checking",
          ),
      t.state === "ready" &&
        (t.silenceSeconds >= 5 || t.damaged > 0) &&
        el(
          "p",
          { class: "hint warn-text" },
          [
            t.silenceSeconds >= 5 &&
              "Silent for " + Math.round(t.silenceSeconds) + " seconds at " + time(t.silenceAt),
            t.damaged > 0 && t.damaged + " damaged pieces were left out",
          ]
            .filter(Boolean)
            .join(". "),
        ),
    ),
    el(
      "div",
      { class: "btns" },
      t.state === "ready" && [
        edit &&
          el(
            "button",
            { class: on ? "" : "main", onclick: () => savePlaylist([...library.playlist, t.id]) },
            on ? "Add again" : "Add to playlist",
          ),
        edit &&
          library.jingleEvery > 0 &&
          !jin &&
          el("button", { onclick: () => saveJingles([...jingles, t.id]) }, "Use as jingle"),
        el(
          "button",
          {
            onclick: () => {
              previewing = previewing === t.id ? null : t.id;
              drawTapes();
            },
          },
          previewing === t.id ? "Close" : "Preview",
        ),
      ],
      t.state === "bad" &&
        edit &&
        el(
          "button",
          {
            onclick: () =>
              api("stations/" + stationId + "/tapes/" + t.id + "/check", { method: "POST" }).catch(oops),
          },
          "Check again",
        ),
      edit && [
        el(
          "button",
          {
            onclick: () => {
              const n = prompt("New name", t.name);
              if (n && n !== t.name)
                api("stations/" + stationId + "/tapes/" + t.id, {
                  method: "PUT",
                  json: { name: n },
                }).catch(oops);
            },
          },
          "Rename",
        ),
        el(
          "button",
          {
            disabled: on || jin || t.state === "checking",
            title: on ? "Remove it from the playlist first" : jin ? "Remove it from the jingles first" : null,
            onclick: () =>
              confirm('Delete "' + t.name + '"? This cannot be undone.') &&
              api("stations/" + stationId + "/tapes/" + t.id, { method: "DELETE" }).catch(oops),
          },
          "Delete",
        ),
      ],
    ),
    previewing === t.id &&
      el("audio", {
        controls: true,
        autoplay: true,
        src: "/api/v1/stations/" + stationId + "/tapes/" + t.id + "/sound",
      }),
  );
}

// Draws the whole Tapes page again. The parts that change many times a second are done by markTapes.
function drawTapes() {
  const box = $("tapes"),
    edit = can("manager") && !isSecondary();
  if (!library) {
    box.replaceChildren(el("p", {}, "Loading"));
    return;
  }
  const byId = Object.fromEntries(library.tapes.map((t) => [t.id, t])),
    playlist = library.playlist,
    total = playlist.reduce((sum, id) => sum + (byId[id] ? byId[id].seconds : 0), 0);
  const lib = el(
    "div",
    { class: "rows lib" },
    library.tapes.length
      ? [...library.tapes].reverse().map((t) => libraryRow(t, edit))
      : el("div", {}, el("p", { class: "hint" }, "No tapes yet.")),
  );
  // Keep a tape that is being listened to, so a change somewhere else does not start it again.
  const old = box.querySelector("audio"),
    now = lib.querySelector("audio");
  if (old && now && old.src === now.src) {
    const p = !old.paused;
    now.replaceWith(old);
    if (p) setTimeout(() => old.play().catch(() => {}));
  }
  box.replaceChildren(
    ...[
      isSecondary() &&
        el(
          "div",
          { class: "todo" },
          "These are copied from the primary by themselves. Upload and make changes there.",
        ),
      el(
        "div",
        { class: "head" },
        el("h2", {}, "Playlist"),
        el(
          "span",
          { class: "hint mono" },
          playlist.length
            ? playlist.length + (playlist.length === 1 ? " tape, " : " tapes, ") + time(total)
            : "",
        ),
      ),
      playlistRows(byId, edit),
      ...(jingleRows(byId, edit) || []),
      edit && dropArea(),
      uploadRows(edit),
      el("h2", {}, "Library"),
      lib,
    ].filter(Boolean),
  );
  markTapes();
}

// The parts of the page that move: the tape that is playing, how far a check has got, and how far uploads have got
function markTapes() {
  document
    .querySelectorAll("#tapes [data-place]")
    .forEach((r) => r.classList.toggle("now", !!station && +r.dataset.place === station.item));
  if (station && station.checking) {
    const p = document.querySelector('#tapes [data-tape="' + station.checking.id + '"] p');
    if (p)
      setText(
        p,
        station.checking.seconds ? "Checking: " + time(station.checking.seconds) + " done" : "Checking",
      );
  }
  for (const j of uploadJobs) {
    const r = document.querySelector('#tapes [data-job="' + j.n + '"]');
    if (!r) continue;
    const f = j.sent / j.file.size;
    r.querySelector("i").style.width = f * 100 + "%";
    setText(
      r.querySelector("p"),
      j.note ||
        size(j.sent) +
          " of " +
          size(j.file.size) +
          (j.rate
            ? " · " + size(j.rate) + " a second · " + time((j.file.size - j.sent) / j.rate) + " left"
            : ""),
    );
  }
}
