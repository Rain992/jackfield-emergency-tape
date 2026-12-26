"use strict";

// How the Settings page works: loading, the list of sections, the controls, and Save. What is in each section
// is in settings-sections.js, settings-pair.js and settings-access.js.
//
// `settings` is a copy of the player's settings that the controls change directly. Nothing reaches the player
// until Save, which sends all of it. `savedSettings` is how it was, as text, to see whether anything changed.

// `devices` is the sound cards and network adapters of the player's PC, and `foundStreams` the AES67 streams it can
// hear on the network
let settings,
  savedSettings,
  devices = { outputs: [], adapters: [] },
  foundStreams = [];

// The first group belongs to one station. The rest is shared by all of them.
const STATION_SECTIONS = [
    ["output", "Output"],
    ["play", "Playback"],
    ["messages", "Messages"],
  ],
  SHARED_SECTIONS = [
    ["stations", "Stations and CPU"],
    ["network", "Audio network"],
    ["pair", "Primary and secondary"],
    ["access", "Access and security"],
    ["control", "Switching and API"],
    ["general", "General"],
  ];

// The station whose settings are shown. It need not be the one on the Player page.
let editingId = 0;

// The settings of that station, or of the first one if it has been removed
const editing = () =>
  settings.stations.find((d) => d.id === editingId) ||
  ((editingId = settings.stations[0].id), settings.stations[0]);

// What to call a station that may have no name yet
const titleOf = (d) => d.name.trim() || "Station " + d.id;

// Shows Settings. Fetches them again unless there are changes that are not saved. The list of devices can take a
// moment, so the page is drawn once without it.
async function openSettings() {
  if (!hasChanges()) editingId = stationId;
  try {
    if (!settings || !hasChanges()) {
      settings = await api("settings");
      savedSettings = JSON.stringify(settings);
    }
    drawSettings();
    loadSecurity();
    devices = await api("devices");
    foundStreams = await api("streams");
    drawSettings();
  } catch (e) {
    oops(e);
  }
}

// Whether anything differs from what the player has
const hasChanges = () => settings && JSON.stringify(settings) !== savedSettings;

// Shows the Save bar when there is something to save
const showSaveBar = () => {
  $("save").hidden = !hasChanges() || page !== "set";
};

// Settings are named by a path, such as "output.aes67.port" or "network.ptpDomain". Paths that start with the name of
// a station's own section are looked up in that station, and the rest in the settings that all stations share.
const sectionRoot = (k) => (STATION_SECTIONS.some((o) => o[0] === k) ? editing() : settings);

// Reads and changes a setting by its path
const getSetting = (p) => {
    const k = p.split(".");
    return k.reduce((o, x) => o[x], sectionRoot(k[0]));
  },
  putSetting = (p, v) => {
    const k = p.split("."),
      r = sectionRoot(k[0]),
      l = k.pop();
    k.reduce((o, x) => o[x], r)[l] = v;
    showSaveBar();
  };

// The controls. `l` is the name, `p` the path of the setting, `a` more attributes for the element and `h` a hint.
// `redraw` is for a choice that shows or hides other controls.
const numberBox = (l, p, a = {}, h) =>
  labelled(
    l,
    el("input", {
      type: "number",
      value: getSetting(p),
      ...a,
      oninput: (e) => putSetting(p, e.target.value === "" ? null : +e.target.value),
    }),
    h,
  );

// With `nul` set, an empty box is saved as "not set" and not as empty text
const textBox = (l, p, a = {}, h) =>
  labelled(
    l,
    el("input", {
      value: getSetting(p) ?? "",
      ...a,
      oninput: (e) => putSetting(p, e.target.value || (a.nul ? null : "")),
    }),
    h,
  );

// `opts` is a list of [value, words]
const choiceBox = (l, p, opts, h, redraw) =>
  labelled(
    l,
    el(
      "select",
      {
        onchange: (e) => {
          putSetting(p, e.target.value);
          redraw && drawSettings();
        },
      },
      opts.map(([v, t]) => el("option", { value: v, selected: v === getSetting(p) }, t)),
    ),
    h,
  );

// A tick box for a setting that is on or off
const checkBox = (l, p, h, redraw) =>
  tickBox(l, h, {
    checked: getSetting(p),
    onchange: (e) => {
      putSetting(p, e.target.checked);
      redraw && drawSettings();
    },
  });

// `opts` is a list of [value, words, hint]
const radioButtons = (name, p, opts) =>
  el(
    "div",
    { role: "radiogroup", "aria-label": name },
    opts.map(([v, t, h]) =>
      tickBox(t, h, {
        type: "radio",
        name,
        checked: getSetting(p) === v,
        onchange: () => {
          putSetting(p, v);
          drawSettings();
        },
      }),
    ),
  );

// A frame around things that belong together
const box = (...k) => el("div", { class: "box" }, k);

// Goes to another section
function openSection(name) {
  section = name;
  drawSettings();
}

// Draws the list on the left and the section that is open. Every section is built again each time, which is quick
// enough, because it only happens when somebody presses something.
function drawSettings() {
  const nav = ([k, t]) =>
    el(
      "button",
      {
        "aria-current": k === section ? "page" : null,
        onclick: () => {
          openSection(k);
          document.querySelector("main").scrollTop = 0;
        },
      },
      t,
    );
  editing();
  const many = settings.stations.length > 1;
  document.querySelector("#set nav").replaceChildren(
    ...(many
      ? [
          el(
            "div",
            { class: "pick" },
            el("label", { class: "cap", for: "which" }, "Choose a station"),
            el(
              "select",
              {
                id: "which",
                onchange: (e) => {
                  editingId = +e.target.value;
                  if (!STATION_SECTIONS.some((o) => o[0] === section)) section = "output";
                  drawSettings();
                  $("which").focus();
                },
              },
              settings.stations.map((d) =>
                el("option", { value: d.id, selected: d.id === editingId }, titleOf(d)),
              ),
            ),
            el("div", { class: "cap for" }, "Only for " + titleOf(editing())),
            STATION_SECTIONS.map(nav),
          ),
          el("div", { class: "cap" }, "For all " + settings.stations.length + " stations"),
        ]
      : STATION_SECTIONS.map(nav)),
    ...SHARED_SECTIONS.map(nav),
  );
  const fixed = isSecondary() && ["output", "play", "messages", "stations"].includes(section),
    parts = sections[section]().flat(9).filter(Boolean);
  $("form").replaceChildren(
    el(
      "section",
      {},
      many &&
        el(
          "div",
          { class: "cap" },
          STATION_SECTIONS.some((o) => o[0] === section)
            ? "Only for " + titleOf(editing())
            : "For all " + settings.stations.length + " stations",
        ),
      fixed && el("div", { class: "todo" }, "This is copied from the primary. Change it there."),
      fixed ? el("fieldset", { class: "off", disabled: true }, parts) : parts,
    ),
  );
  showSaveBar();
  if (section === "stations") drawLoad();
}

// Undo changes
$("revert").onclick = () => {
  settings = JSON.parse(savedSettings);
  drawSettings();
};

// Save. Asks first if it turns security off. If the port of this page changed, the page moves to the new one.
$("dosave").onclick = async () => {
  try {
    const was = JSON.parse(savedSettings).access,
      now = settings.access;
    if (
      (now.signIn === "never" &&
        was.signIn !== "never" &&
        !confirm(
          "Turn sign-ins off? Anyone who can open this page, or reach the API, will be able to stop the backup, delete tapes and change everything.",
        )) ||
      (!now.encrypt &&
        was.encrypt &&
        !confirm("Turn encryption off? Others on the network will be able to read passwords and keys."))
    )
      return;
    await api("settings", { method: "PUT", json: settings });
    const o = JSON.parse(savedSettings);
    if (isSecondary() || o.pair.role !== settings.pair.role) settings = await api("settings");
    savedSettings = JSON.stringify(settings);
    drawSettings();
    if (section === "access") setTimeout(loadSecurity, 900);
    toast("Saved");
    if (thisPc && o.general.port !== settings.general.port) {
      const w = location.href.replace(/:\d+/, ":" + settings.general.port);
      setTimeout(() => (location.href = w), 1200);
    }
  } catch (e) {
    oops(e);
  }
};
