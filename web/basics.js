"use strict";

// The pieces that every other part of the page uses: making elements, short messages, asking the player,
// and writing times and sizes. See docs/CODE.md for how the page's files fit together.
//
// The page has no framework and no build step. The files are ordinary scripts that index.html loads in
// order. They share their names, so a function in one can be used in all of them.

// Finds an element by its id
const $ = (i) => document.getElementById(i);

// Builds elements. Text is always set as text, never as HTML, because names come from uploads and the network.
const el = (t, a = {}, ...k) => {
  const e = document.createElement(t);
  for (const [n, v] of Object.entries(a)) {
    if (v == null || v === false) continue;
    if (n.startsWith("on")) e[n] = v;
    else if (n === "value") e.value = v;
    else if (n === "checked") e.checked = v;
    else e.setAttribute(n, v === true ? "" : v);
  }
  e.append(...k.flat(9).filter((x) => x != null && x !== false && x !== ""));
  return e;
};

// Changes text only when it is different, so the browser does no work for a status that says the same again
const setText = (e, t) => {
  if (e.textContent !== t) e.textContent = t;
};

// `answered`: the player has told us who we are at least once. `role`: operator, manager or admin, or null when not
// signed in. `thisPc`: this browser is on the same PC as the player.
let answered = false,
  role = null,
  thisPc = false,
  toastTimer;

// Whether the person signed in has at least this role. Only decides what to show: the player checks every request.
const can = (r) =>
  ["operator", "manager", "admin"].indexOf(role) >= ["operator", "manager", "admin"].indexOf(r);

// A short message near the bottom of the page. Bad ones are red and stay longer.
function toast(t, bad) {
  const e = $("toast");
  e.textContent = t;
  e.className = bad ? "bad" : "";
  e.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (e.hidden = true), bad ? 6000 : 2500);
}

// Shows what went wrong. Used as `.catch(oops)`.
const oops = (e) => toast(e.message, true);

// Asks the player for something under /api/v1/. `opt.json` is sent as JSON, `opt.body` as it is. Gives back the answer,
// or throws an Error whose message can be shown to a person. With `ask` on, being signed out opens the sign-in form.
async function api(path, opt = {}, ask = true) {
  let r;
  try {
    r = await fetch("/api/v1/" + path, {
      method: opt.method || "GET",
      headers: opt.json ? { "content-type": "application/json" } : {},
      body: opt.json ? JSON.stringify(opt.json) : opt.body,
    });
  } catch {
    throw new Error("The player did not answer");
  }
  if (r.status === 401 && ask && path !== "sign-in") askWhoWeAre();
  const t = await r.text();
  let j;
  try {
    j = JSON.parse(t);
  } catch {
    j = t;
  }
  if (!r.ok) throw new Error((j && j.error) || "That did not work (" + r.status + ")");
  return j;
}

// Seconds as 3:07 or 1:02:09
const time = (s) => {
  s = Math.max(0, Math.floor(s));
  const h = Math.floor(s / 3600),
    m = Math.floor(s / 60) % 60,
    z = (x) => String(x).padStart(2, "0");
  return (h ? h + ":" + z(m) : m) + ":" + z(s % 60);
};

// Bytes as kB, MB or GB, counted in thousands as disk makers do
const size = (b) =>
  b >= 1e9
    ? (b / 1e9).toFixed(b < 1e10 ? 2 : 0) + " GB"
    : b >= 1e6
      ? Math.round(b / 1e6) + " MB"
      : Math.max(1, Math.round(b / 1e3)) + " kB";

// A moment, in milliseconds since 1970, as the time of day
const clockTime = (t) => new Date(t).toLocaleTimeString();

// Waits this many milliseconds, with `await`
const pause = (ms) => new Promise((r) => setTimeout(r, ms));

// A small line drawing for a button. `d` is an SVG path in a square of 24 by 24, `w` how thick the line is.
const svg = (d, w = 2.4) => {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg"),
    p = document.createElementNS("http://www.w3.org/2000/svg", "path");
  for (const [k, v] of Object.entries({
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": w,
    "stroke-linecap": "round",
    "stroke-linejoin": "round",
    "aria-hidden": "true",
  }))
    s.setAttribute(k, v);
  p.setAttribute("d", d);
  s.append(p);
  return s;
};

// A form control with its name above, and a hint below if there is one
const labelled = (label, ctl, hint) =>
  el("label", { class: "f" }, el("span", {}, label), ctl, hint && el("p", { class: "hint" }, hint));

// A tick box, or a round one with `type: "radio"`, with its name and a hint beside it
const tickBox = (label, hint, attributes) =>
  el(
    "label",
    { class: "c" },
    el("input", { type: "checkbox", ...attributes }),
    el("span", {}, el("b", {}, label), hint != null && el("span", { class: "hint" }, hint)),
  );

// Puts text on the clipboard. Browsers do not allow this on an unencrypted page from another PC.
const copyText = (t) =>
  navigator.clipboard.writeText(t).then(
    () => toast("Copied"),
    () => toast("Select it and copy it by hand", true),
  );

// Gives the browser a file to save
function download(blob, name) {
  el("a", { href: URL.createObjectURL(blob), download: name }).click();
}
