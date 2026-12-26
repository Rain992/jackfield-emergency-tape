"use strict";

// Live status. The player sends everything it is doing ten times a second, `connect` receives it into
// `latest`, and `draw` puts it on the page. Also which station this page is showing.

// Which station this page is showing. It is in the address after the #, so each studio can open its own.
let stationId = +location.hash.slice(1) || 0;

// Sends Start, Stop and so on for the station this page is showing
const command = (n, json) =>
  api("stations/" + stationId + "/actions/" + n, { method: "POST", json }).catch(oops);

// `latest` is the whole of the newest status (described in docs/API.md), and `station` the part about the station this
// page is showing. `lastHeard` is when it came, so that the page can say when it loses contact.
let socket,
  lastHeard = 0,
  latest = null,
  station = null;

// Finds this page's station in the newest status, or the first one if it has been removed
function pickStation() {
  station = latest.stations.find((d) => d.id === stationId) || latest.stations[0] || null;
  if (station && station.id !== stationId) {
    stationId = station.id;
    forgetTapes();
  }
}

// Drops the list of tapes, because it belongs to another station
function forgetTapes() {
  library = null;
  shownLibrary = -1;
  if (page === "tapes") drawTapes();
}

// Shows another station
function chooseStation(id) {
  if (id === stationId) return;
  stationId = id;
  history.replaceState(null, "", "#" + id);
  pickStation();
  forgetTapes();
  draw();
}

// Somebody changed the number in the address
addEventListener("hashchange", () => {
  const n = +location.hash.slice(1);
  if (latest && n) chooseStation(n);
});

// The words for the three states the player sends
const WORD = { playing: "Playing", stopped: "Stopped", stopping: "Stopping" };

// One or two words for how a station is
function stateWord(s) {
  if (s.problems.length > 0) return "Problem";
  if (s.standby) return "Standby";
  if (s.state !== "stopped") return WORD[s.state];
  return s.ready ? "Ready" : "Not ready";
}

// Whether this PC is the secondary, where tapes and most settings can only be looked at
const isSecondary = () => !!(latest && latest.pair && latest.pair.role === "secondary");

// The `shown…` names remember what is on the page now, so that it is only built again when that changes
let shownStrip = "";

// The row of stations at the top of the Tapes page, when there is more than one
function drawUnits() {
  const u = $("units"),
    many = latest.stations.length > 1;
  u.hidden = !many || page !== "tapes";
  if (!many) return;
  const key = latest.stations.map((d) => d.id + d.name).join("|");
  if (key !== shownStrip) {
    shownStrip = key;
    u.replaceChildren(
      ...latest.stations.map((d) =>
        el(
          "button",
          { onclick: () => chooseStation(d.id) },
          el("b", {}, d.name),
          el("small"),
          el("span", { class: "mono" }),
        ),
      ),
    );
  }
  latest.stations.forEach((d, i) => {
    const b = u.children[i],
      bad = d.problems.length > 0;
    b.className =
      (d.state === "stopped" || d.standby ? (d.ready ? "set" : "") : "on") + (bad ? " wrong" : "");
    if (d.id === stationId) b.setAttribute("aria-current", "true");
    else b.removeAttribute("aria-current");
    setText(b.children[1], stateWord(d));
    setText(b.children[2], d.items ? time(d.secondsLeft) : "");
  });
}

// Amber from 70% and red from 90%
const cpuClass = (c) => (c.pc >= 90 ? "bad" : c.pc >= 70 ? "warn" : "");

// How full the disk with the tapes is. Amber with less than a tenth free, and red just before uploads are refused.
function diskBar(free, whole) {
  const e = $("disk"),
    t = e.children[1];
  e.hidden = !whole;
  if (!whole) return;
  t.className = "track" + (free < 2e9 ? " bad" : free < whole * 0.1 ? " warn" : "");
  t.children[0].style.width = 100 * (1 - free / whole) + "%";
  setText(e.lastChild, size(free) + " free");
}

// Fills in a processor bar: the whole PC, and this program's part when the bar has room for a second colour
function cpuBar(e, c) {
  e.className = e.className.replace(/ (warn|bad)/g, "") + (cpuClass(c) ? " " + cpuClass(c) : "");
  e.children[0].style.width = c.pc + "%";
  if (e.children[1]) e.children[1].style.width = c.program + "%";
}

// Opens the live connection. If it closes, finds out whether we are still signed in, and tries again if so.
function connect() {
  socket = new WebSocket(location.origin.replace("http", "ws") + "/api/v1/ws");
  socket.onmessage = (m) => {
    lastHeard = Date.now();
    $("lost").hidden = true;
    latest = JSON.parse(m.data);
    pickStation();
    draw();
  };
  socket.onclose = async () => {
    await askWhoWeAre();
    if (role) setTimeout(connect, 500);
    else socket = null;
  };
}

// Four times a second: the clock at the top, and whether the player has gone quiet. With nothing heard for 1.5 seconds
// the page is covered, because an old status must never look like a live one.
const opened = Date.now();
setInterval(() => {
  if ((role || !answered) && Date.now() - lastHeard > 1500 && Date.now() - opened > 1500)
    $("lost").hidden = false;
  $("time").textContent = new Date().toLocaleTimeString();
}, 250);

// Which event log, problems and library are on the page
let shownEvents = -1,
  shownProblems = "",
  shownLibrary = -1;

// Puts the newest status on the page. It runs ten times a second, so each part first checks whether it has changed.
function draw() {
  setText($("title"), latest.programName || "Emergency Tape");
  drawUnits();
  cpuBar(document.querySelector("#cpu .track"), latest.cpu);
  setText($("cpu").lastChild, Math.round(latest.cpu.pc) + "%");
  diskBar(latest.freeBytes, latest.diskBytes);
  if (shownEvents !== latest.eventCount) {
    shownEvents = latest.eventCount;
    loadLog();
  }
  drawPair();
  drawCards();
  const p = JSON.stringify(latest.problems);
  if (p !== shownProblems) {
    shownProblems = p;
    $("problems").replaceChildren(...latest.problems.map((t) => el("div", { class: "problem" }, t)));
  }
  const outs = latest.stations.flatMap((x) => [x.output.card, x.output.aes67]).filter((o) => o.enabled),
    wrong = outs.filter((o) => o.error).length;
  const c = latest.clock,
    uses = latest.stations.some((x) => x.output.aes67.enabled);
  drawFooterLight(
    $("fclock"),
    !uses && !c.locked ? "" : c.locked ? "go" : "warn",
    c.locked ? "Clock synced" : uses ? "Clock not synced" : "PC clock",
  );
  drawFooterLight(
    $("fout"),
    wrong ? "bad" : outs.length ? "go" : "",
    !outs.length
      ? "No output"
      : wrong
        ? "Output problem"
        : outs.length === 1
          ? "Output working"
          : "Outputs working",
  );
  const s = station;
  if (!s) return;
  if (page === "tapes") {
    if (shownLibrary !== s.libraryVersion) {
      shownLibrary = s.libraryVersion;
      loadTapes();
    }
    markTapes();
  }
  if (page === "set" && section === "network") setText($("clk") || el("i"), clockText());
  if (page === "set" && section === "stations") drawLoad();
}

// A coloured square with words beside it, in the bar at the bottom
function drawFooterLight(e, c, t) {
  const k = c + t;
  if (e.dataset.k === k) return;
  e.dataset.k = k;
  e.replaceChildren(el("span", { class: "dot " + c }), t);
}
