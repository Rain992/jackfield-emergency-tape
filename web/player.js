"use strict";

// The Player page: the strip about primary and secondary, and one card for each station.
// `draw` in status.js calls drawPair and drawCards for every status.

// Both copies, and which of them is playing. Nothing is drawn when there is only one.
let shownPair = "";

// What to say about each copy: `c` is the colour of the square, `t` the words and `d` the line under them
function pairFacts(p) {
  const o = p.other,
    me = p.role === "primary",
    mine = { name: p.name, here: true, active: p.active, seen: true },
    other = { name: o.name, here: false, active: o.active, seen: o.seen, last: o.lastSeen },
    say = (x, sec) =>
      !x.name
        ? { c: "", t: "not set up yet", d: "Settings, Primary and secondary" }
        : !x.seen
          ? {
              c: "bad",
              t: "cannot be seen",
              d: x.last ? "Last seen at " + clockTime(x.last) : "Not seen since this PC started",
            }
          : x.active
            ? { c: "go", t: "in use", d: "Sending the AES67 streams" }
            : sec
              ? {
                  c: p.copied ? "go" : "warn",
                  t: p.copied ? "ready to take over" : "not ready yet",
                  d: p.copied ? "Same tapes and settings" : p.copying || "Copying",
                }
              : { c: "go", t: "waiting", d: "Has it back when the tape stops, or with Hand back" };
  const a = me ? mine : other,
    b = me ? other : mine;
  return [
    ["Primary", a, say(a)],
    ["Secondary", b, say(b, true)],
  ];
}

// Draws the strip, the button to hand over or back, and the amber line at the top when something needs attention
function drawPair() {
  const p = latest.pair,
    box = $("pair"),
    warn =
      p &&
      (p.took
        ? "The secondary took over at " + clockTime(p.took.time) + ", because " + p.took.why + "."
        : p.problem
          ? p.problem.replace(/\.?$/, ".")
          : "");
  $("pairwarn").hidden = !warn;
  if (warn) setText($("pairwarn"), warn);
  box.hidden = !p;
  if (!p) {
    shownPair = "";
    return;
  }
  const f = pairFacts(p),
    out = p.role === "primary" ? !p.active : p.active,
    key = JSON.stringify([f, p.changing, role, out]);
  if (key === shownPair) return;
  shownPair = key;
  box.className = out || (!p.other.seen && p.met) ? "odd" : "";
  box.replaceChildren(
    ...f.map(([n, x, s]) =>
      el(
        "div",
        { class: "one" },
        el("span", { class: "dot " + s.c }),
        el(
          "div",
          {},
          el("span", { class: "cap" }, n + (x.here ? " · this PC" : "")),
          el("div", {}, el("b", {}, x.name || "None"), el("span", {}, " " + s.t)),
          el("p", {}, s.d),
        ),
      ),
    ),
    ...(can("admin") && p.met
      ? [
          el(
            "button",
            {
              disabled: !p.other.seen || p.changing,
              onclick: () => api("pair/hand", { method: "POST" }).catch(oops),
            },
            out ? "Hand back" : "Hand over",
          ),
        ]
      : []),
  );
}

// The cards, in the order of the stations. They are made once and then only filled in, so that a button is never
// replaced while somebody is pressing it.
let shownCards = "",
  stationCards = [];

// A logo that is see-through and nearly all dark or all light gets the opposite colour behind it, so it can always be seen.
function backing(img) {
  try {
    const c = el("canvas", { width: 32, height: 32 }),
      x = c.getContext("2d");
    x.drawImage(img, 0, 0, 32, 32);
    const d = x.getImageData(0, 0, 32, 32).data;
    let a = 0,
      l = 0;
    for (let i = 0; i < d.length; i += 4) {
      a += d[i + 3];
      l += (d[i] * 0.3 + d[i + 1] * 0.59 + d[i + 2] * 0.11) * d[i + 3];
    }
    l /= a || 1;
    return (a / d.length) * 4 > 250 ? "" : l < 70 ? " on-light" : l > 185 ? " on-dark" : "";
  } catch {
    return "";
  }
}

// A station's logo. `v` is its version, so that a changed logo is not taken from the browser's memory.
const logo = (id, v) =>
  el(
    "div",
    { class: "logo" },
    el("img", {
      src: "/api/v1/stations/" + id + "/logo?v=" + v,
      alt: "",
      onload: (e) => (e.target.parentNode.className = "logo" + backing(e.target)),
    }),
  );

// Makes an empty card, and gives back the parts that drawCard fills in
function makeCard(id) {
  const go = (n) => api("stations/" + id + "/actions/" + n, { method: "POST" }).catch(oops),
    b = (n, t, d) => el("button", { "data-do": n, onclick: () => go(n) }, d && svg(d), t),
    q = (s) => root.querySelector(s),
    root = el(
      "section",
      { class: "card", "data-id": id },
      el(
        "div",
        { class: "in" },
        el(
          "div",
          { class: "top" },
          el("span", { class: "tag" }),
          el("div", { class: "who" }, el("h2"), el("p", { class: "tape" }), el("p", { class: "why" })),
          el("div", { class: "secs mono" }, el("span"), el("small", {}, "left")),
        ),
        el(
          "div",
          { class: "prog" },
          el("div", { class: "bar", "aria-hidden": "true" }, el("i")),
          el("div", { class: "place mono" }, el("span"), el("span"), el("span")),
        ),
        el(
          "div",
          { class: "keys" },
          b("start", "Start"),
          b("stop", "Stop"),
          b("previous", "Previous", "M18 5L8 12l10 7zM5 5v14"),
          b("next", "Next", "M6 5l10 7-10 7zM19 5v14"),
          b("restart", "From the top", "M4 4v6h6M4.5 10a8 8 0 1 1-.5 4"),
          el("div", { class: "level", role: "img" }, el("div", {}, el("i")), el("div", {}, el("i"))),
        ),
      ),
    );
  const o = {
    id,
    root,
    logo: null,
    todo: "",
    tag: q(".tag"),
    name: q("h2"),
    tape: q(".tape"),
    why: q(".why"),
    left: q(".secs span"),
    fill: q(".bar i"),
    place: [...root.querySelectorAll(".place span")],
    level: q(".level"),
    bars: [...root.querySelectorAll(".level i")],
    k: Object.fromEntries([...root.querySelectorAll("[data-do]")].map((x) => [x.dataset.do, x])),
  };
  // Stop could take the backup off air, so it has to be pressed twice.
  const stop = o.k.stop;
  let t;
  o.unsure = () => {
    clearTimeout(t);
    if (stop.classList.contains("sure")) {
      stop.classList.remove("sure");
      stop.textContent = "Stop";
    }
  };
  stop.onclick = () => {
    if (stop.classList.contains("sure")) {
      o.unsure();
      go("stop");
    } else {
      stop.classList.add("sure");
      stop.textContent = "Sure?";
      stop.title = "Press again to stop";
      t = setTimeout(o.unsure, 3000);
    }
  };
  return o;
}

// Every card, made first if stations have been added or removed
function drawCards() {
  const key = latest.stations.map((s) => s.id).join();
  if (key !== shownCards) {
    shownCards = key;
    stationCards = latest.stations.map((s) => stationCards.find((c) => c.id === s.id) || makeCard(s.id));
    $("cards").replaceChildren(...stationCards.map((c) => c.root));
  }
  latest.stations.forEach((s, i) => drawCard(stationCards[i], s));
}

// Whether the station has anywhere to send its sound
const hasOutput = (s) => s.output.card.enabled || s.output.aes67.enabled;

// The line under a station's name, when there is something to say
function cardReason(s) {
  if (s.problems.length > 0) return s.problems.join(". ");
  if (s.standby)
    return s.output.aes67.enabled
      ? "The other PC is looking after this station."
      : "Plays from the primary only, because it does not use AES67.";
  if (!s.items) return "There is nothing on the playlist yet.";
  if (hasOutput(s)) return "";
  return s.state !== "stopped" ? "Nobody can hear it: no output is set up yet." : "No output is set up yet.";
}

// The next thing to set up on a new station, if this person may do it: "tapes", "output" or nothing
function cardJob(s) {
  if (s.standby || isSecondary()) return "";
  if (!s.items) return can("manager") ? "tapes" : "";
  return !hasOutput(s) && can("admin") ? "output" : "";
}

// Fills in one card (`c`, from makeCard) from one station's status (`s`)
function drawCard(c, s) {
  const run = s.state !== "stopped",
    bad = s.problems.length > 0,
    wait = s.standby;
  c.root.className = "card" + (bad ? " wrong" : run && !wait ? " on" : "") + (c.logo ? " has-logo" : "");
  c.tag.className = "tag " + (bad ? "bad" : wait ? "" : run ? "on" : s.ready ? "set" : "");
  // A card says Playing even with a problem, because its red edge and the text beside it show the problem.
  setText(c.tag, bad && run ? WORD[s.state] : stateWord(s));
  setText(c.name, s.name);
  setText(c.tape, s.tape ? s.tape.name : "");
  setText(c.why, cardReason(s));
  c.why.className = "why" + (bad ? " bad-text" : "");
  const todo = cardJob(s);
  if (todo !== c.todo) {
    c.todo = todo;
    const old = c.root.querySelector(".do");
    if (old) old.remove();
    if (todo)
      c.root.querySelector(".secs").before(
        el(
          "button",
          {
            class: "main do",
            onclick: () => {
              chooseStation(c.id);
              if (todo === "tapes") return showPage("tapes");
              section = "output";
              editingId = c.id;
              showPage("set");
            },
          },
          todo === "tapes" ? "Upload a tape" : "Choose output",
        ),
      );
  }
  setText(c.left, time(s.secondsLeft));
  c.fill.style.width = (s.seconds ? (s.position / s.seconds) * 100 : 0) + "%";
  [
    s.tape ? time(s.position) : "0:00",
    s.item ? "Tape " + s.item + " of " + s.items : "No tapes",
    s.tape ? time(s.seconds) : "0:00",
  ].forEach((t, i) => setText(c.place[i], t));
  c.k.start.disabled = wait || s.state === "playing" || !s.items;
  c.k.stop.disabled = wait || s.state !== "playing";
  if (c.k.stop.disabled) c.unsure();
  c.k.start.title = !c.k.start.disabled && s.position > 0.5 ? "Carries on from " + time(s.position) : "";
  for (const k of ["previous", "next", "restart"]) c.k[k].disabled = wait || !s.items;
  s.levelDb.forEach(
    (v, i) =>
      (c.bars[i].style.clipPath =
        "inset(0 " + (100 - Math.max(0, Math.min(100, ((v + 60) / 60) * 100))) + "% 0 0)"),
  );
  const m = Math.max(...s.levelDb);
  c.level.setAttribute("aria-label", m <= -90 ? "No sound" : "Sound level " + m.toFixed(0) + " dB");
  if (s.logo !== c.logo) {
    c.logo = s.logo;
    const old = c.root.querySelector(".logo");
    if (old) old.remove();
    if (s.logo) c.root.prepend(logo(c.id, s.logo));
    c.root.classList.toggle("has-logo", !!s.logo);
  }
}
