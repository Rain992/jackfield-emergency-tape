"use strict";

// Moving between the pages, the event log, and starting everything. index.html loads this last.

// The page that is open: live (Player), tapes, log or set (Settings), and the section of Settings
let page = "live",
  section = "output";

// Opens one of the four pages
function showPage(p) {
  page = p;
  for (const x of ["live", "tapes", "log", "set"]) $(x).hidden = x !== p;
  document.querySelectorAll("header [data-page]").forEach((b) => {
    b.removeAttribute("aria-current");
    if (b.dataset.page === p) b.setAttribute("aria-current", "page");
  });
  if (p === "set") openSettings();
  else $("save").hidden = true;
  if (p === "log") loadLog();
  if (p === "tapes") {
    shownLibrary = -1;
    drawTapes();
  }
  if (latest) draw();
}
document.querySelectorAll("header [data-page]").forEach((b) => (b.onclick = () => showPage(b.dataset.page)));
$("last").onclick = () => showPage("log");

// The event log, newest first. The last event is always shown at the bottom, on every page.
let events = [];

// Fetches the log. `draw` in status.js calls it when there are more events than before.
async function loadLog() {
  let e;
  try {
    e = await api("events", {}, false);
  } catch {
    return;
  }
  events = e;
  const n = e[0];
  if (n)
    $("last").replaceChildren(
      el("span", { class: "mono" }, new Date(n.time).toLocaleTimeString()),
      el("span", {}, n.text),
    );
  if (page === "log")
    $("log").replaceChildren(
      el(
        "div",
        { class: "btns", style: "justify-content:space-between" },
        el("h2", {}, "Event log"),
        el("button", { onclick: downloadLog }, "Save as a spreadsheet"),
      ),
      el(
        "table",
        {},
        el(
          "tbody",
          {},
          e.map((x) =>
            el(
              "tr",
              {},
              el("td", { class: "mono" }, new Date(x.time).toLocaleString()),
              el("td", { class: "lv " + (x.level === "problem" ? "problem_" : x.level) }, x.level),
              el("td", {}, x.text),
            ),
          ),
        ),
      ),
    );
}

// Saves the log as a CSV file. Text that starts like a formula gets an apostrophe, because names of files and people
// are in it and a spreadsheet would run it.
function downloadLog() {
  const q = (t) => '"' + (/^[=+\-@]/.test(t) ? "'" : "") + t.replace(/"/g, '""') + '"';
  download(
    new Blob(
      [
        "\ufeffTime (UTC),Type,Event\r\n" +
          events.map((e) => [new Date(e.time).toISOString(), e.level, q(e.text)].join(",")).join("\r\n"),
      ],
      { type: "text/csv" },
    ),
    "emergency-tape-event-log.csv",
  );
}

// The browser asks before closing the page while something would be lost
addEventListener("beforeunload", (e) => {
  if (hasChanges() || uploadJobs.length) e.preventDefault();
});
showPage("live");

// Keep asking until the player answers, in case this page was opened first.
(async function begin() {
  await askWhoWeAre();
  if (answered) role && connect();
  else setTimeout(begin, 1000);
})();
