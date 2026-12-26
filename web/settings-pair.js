"use strict";

// Settings, Primary and secondary. src/pair.rs does the work.

// `joining`: Secondary has been chosen, but the primary not connected to yet, so nothing has changed. `pairingCode` is
// kept only until this page is closed.
let joining = false,
  pairingCode = "",
  joinForm = { address: "", code: "" };

// One line about the other PC: a coloured square, what it is about, and how it is
const fact = (c, n, t) =>
  el("div", { class: "fact" }, el("span", { class: "dot " + c }), el("b", {}, n), el("span", {}, t));

// Whether the secondary has everything the primary has
const copyFact = (p) =>
  p.copied
    ? fact("go", "Tapes, settings and accounts", "Same on both")
    : fact("warn", "Tapes, settings and accounts", p.copying || "Copying");

// On the primary: the pairing code, and how the secondary is
function otherPcBox(p, ip) {
  const o = p && p.other;
  return box(
    el("h3", {}, "The other PC"),
    pairingCode
      ? el(
          "div",
          {},
          el("p", {}, el("b", {}, "The pairing code. It is not shown again.")),
          el("div", { class: "secret" }, pairingCode),
          el(
            "div",
            { class: "btns", style: "margin-top:10px" },
            el("button", { onclick: () => copyText(pairingCode) }, "Copy"),
            el(
              "button",
              {
                onclick: () => {
                  pairingCode = "";
                  drawSettings();
                },
              },
              "Done",
            ),
          ),
        )
      : el(
          "div",
          { class: "btns" },
          el(
            "button",
            {
              class: p && p.met ? "" : "main",
              onclick: async () => {
                if (
                  p &&
                  p.met &&
                  !confirm(
                    "Make a new pairing code? The secondary that is set up now stops working until it is given the new one.",
                  )
                )
                  return;
                try {
                  pairingCode = (await api("pair/code", { method: "POST" })).code;
                  drawSettings();
                } catch (e) {
                  oops(e);
                }
              },
            },
            p && p.met ? "New pairing code" : "Make a pairing code",
          ),
        ),
    el(
      "p",
      { class: "hint" },
      "On the other PC, open this page, choose Secondary, and type in the code and this address: " +
        (ip || "?") +
        ":" +
        settings.access.port,
    ),
    o &&
      o.name && [
        fact(
          o.seen ? "go" : "bad",
          "Secondary: " + o.name,
          o.seen ? (o.active ? "Playing now" : "Ready to take over") : "Cannot be seen",
        ),
        copyFact(p),
      ],
  );
}

// On a PC that is about to become the secondary: where the primary is, and its code
const joinBox = () =>
  box(
    el("h3", {}, "The primary"),
    el(
      "div",
      { class: "row" },
      labelled(
        "Address",
        el("input", {
          class: "mono",
          value: joinForm.address,
          placeholder: "10.10.90.20:8106",
          spellcheck: "false",
          oninput: (e) => (joinForm.address = e.target.value),
        }),
        "As shown on the primary's page",
      ),
      labelled(
        "Pairing code",
        el("input", {
          class: "mono",
          value: joinForm.code,
          spellcheck: "false",
          autocomplete: "off",
          oninput: (e) => (joinForm.code = e.target.value),
        }),
        "Made on the primary. Each checks that the other is the real one",
      ),
    ),
    el(
      "p",
      {},
      el("b", {}, "This replaces what is on this PC. "),
      "Its stations, playlists, accounts and keys become the same as the primary's, so people sign in here with the primary's accounts. Tapes that are only here are put aside for 7 days and then deleted. Its sound cards are not used.",
    ),
    el(
      "div",
      { class: "btns" },
      el(
        "button",
        {
          class: "main",
          onclick: async (e) => {
            const b = e.target;
            if (!confirm("Make this PC the secondary, and replace what is on it?")) return;
            b.disabled = true;
            try {
              const r = await api("pair/join", { method: "POST", json: joinForm });
              joinForm = { address: "", code: "" };
              joining = false;
              settings = await api("settings").catch(() => settings);
              savedSettings = JSON.stringify(settings);
              drawSettings();
              toast("This PC now follows " + r.name);
            } catch (x) {
              oops(x);
            } finally {
              b.disabled = false;
            }
          },
        },
        "Connect to the primary",
      ),
    ),
  );

// On the secondary: the primary it follows, and how far copying has got
function followingBox(p) {
  const o = p && p.other;
  return box(
    el("h3", {}, "The primary"),
    textBox(
      "Address",
      "pair.address",
      { class: "mono" },
      "If the primary moves to another address, change it here",
    ),
    o && [
      fact(
        o.seen ? "go" : "bad",
        "Primary: " + (o.name || "?"),
        o.seen ? (o.active ? "In use" : "Waiting to have it back") : "Cannot be seen",
      ),
      copyFact(p),
    ],
    !settings.network.adapter &&
      el(
        "div",
        { class: "todo" },
        el("span", {}, "Choose this PC's audio network, or it cannot take over."),
        el(
          "button",
          {
            onclick: () => openSection("network"),
          },
          "Choose adapter",
        ),
      ),
    el(
      "p",
      { class: "hint" },
      "Allow other computers to open this page too (Access and security), so that you and Companion can still reach the tape when the primary has failed.",
    ),
  );
}

// The section itself. `r.role` is what is chosen, and `was` is what the player is doing until Save.
sections.pair = () => {
  const p = latest && latest.pair,
    r = settings.pair,
    was = JSON.parse(savedSettings).pair.role,
    now = joining ? "secondary" : r.role,
    a = settings.access,
    ip = (devices.adapters.find((x) => x.name === a.adapter) || {}).address,
    pickRole = (v) => () => {
      joining = v === "secondary" && was !== "secondary";
      if (!joining) putSetting("pair.role", v);
      else putSetting("pair.role", was);
      drawSettings();
    },
    one = (v, t, h) =>
      tickBox(t, h, { type: "radio", name: "role", checked: now === v, onchange: pickRole(v) }),
    o = p && p.other;
  return [
    el("h2", {}, "Primary and secondary"),
    el(
      "p",
      {},
      "Run a second copy on another PC. If this one fails, or cannot be seen, the other takes over its AES67 streams and carries on from the same place.",
    ),
    box(
      one("alone", "On its own", "There is no second copy"),
      one(
        "primary",
        "Primary",
        "This is the copy to set up and upload to. Everything is copied to the secondary",
      ),
      one("secondary", "Secondary", "It follows the primary, and waits to take over"),
    ),
    now === "primary" &&
      !(a.network && a.encrypt) &&
      el(
        "div",
        { class: "todo" },
        el("span", {}, "First allow other computers, with encryption. The secondary comes in that way."),
        el(
          "button",
          {
            onclick: () => openSection("access"),
          },
          "Access and security",
        ),
      ),
    now === "primary" &&
      was !== "primary" &&
      el("p", { class: "hint" }, "Press Save, and then make a pairing code here."),
    now === "primary" && was === "primary" && otherPcBox(p, ip),
    joining && joinBox(),
    now === "secondary" && !joining && followingBox(p),
    now === "primary" && [
      box(
        el("h3", {}, "Taking over"),
        numberBox(
          "Take over after (seconds)",
          "pair.takeOverAfter",
          { min: 0.5, max: 60, step: 0.5 },
          "Without any sign of the primary",
        ),
        el(
          "p",
          {},
          "The secondary first listens to the streams. It only takes over if the primary has stopped sending them, so the two do not play over each other.",
        ),
        el(
          "p",
          {},
          "Stations that only use a sound card (jack or XLR) are not taken over. They always play from the primary.",
        ),
      ),
      box(
        el("h3", {}, "Going back"),
        radioButtons("Going back", "pair.handBack", [
          [
            "stopped",
            "When the tape stops, or when someone presses Hand back",
            "It never changes over in the middle of a tape by itself",
          ],
          ["asked", "Only when someone presses Hand back", ""],
        ]),
      ),
    ],
  ];
};
