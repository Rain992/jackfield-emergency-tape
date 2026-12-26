"use strict";

// Settings, Access and security: accounts, keys, other computers, and turning security off. Unlike the other
// sections, accounts and keys are not in `settings`: they are made and removed at once, with no Save.

// The accounts, keys and address of the player. `justMade` holds a new password or key, which is shown once.
let security = { keys: [], users: [] },
  justMade = null;

// What is typed in the forms for a new account and a new key. Kept here because the page is redrawn around it.
const blankForm = () => ({ name: "", role: "operator", stations: [], twoStep: true });

// The two forms as they are now
let keyForm = blankForm(),
  userForm = blankForm();

// Fetches the lists of accounts and keys
async function loadSecurity() {
  try {
    security = await api("security");
    if (page === "set" && section === "access") drawSettings();
  } catch {}
}

// Makes a key for equipment
async function newKey() {
  try {
    justMade = {
      kind: "key",
      name: keyForm.name.trim(),
      ...(await api("keys", { method: "POST", json: keyForm })),
    };
    keyForm = blankForm();
    await loadSecurity();
  } catch (e) {
    oops(e);
  }
}

// Makes an account for a person
async function newUser() {
  try {
    justMade = {
      kind: "user",
      name: userForm.name.trim(),
      ...(await api("users", {
        method: "POST",
        json: {
          username: userForm.name,
          role: userForm.role,
          stations: userForm.stations,
          twoStep: userForm.twoStep,
        },
      })),
    };
    userForm = blankForm();
    await loadSecurity();
  } catch (e) {
    oops(e);
  }
}

// Asks, and then removes an account or a key
const removeAfterAsking = (p, t) =>
  confirm(t) &&
  api(p, { method: "DELETE" }).then(() => {
    justMade = null;
    loadSecurity();
  }, oops);
const ROLE = { operator: "Operator", manager: "Manager", admin: "Admin" };

// A key can be for a station that has since been removed
const stationNameOf = (i) => {
  const d = settings.stations.find((d) => d.id === i);
  return d ? titleOf(d) : "Station " + i + " (removed)";
};

// Such as "Operator, all stations"
const describeRights = (k) =>
  ROLE[k.role] + ", " + (k.stations.length ? k.stations.map(stationNameOf).join(", ") : "all stations");

// The part that both forms share: a name, a role and which stations. `n` is the form (from blankForm).
const rightsBoxes = (n, label, ph) => [
  el(
    "div",
    { class: "row" },
    labelled(
      label,
      el("input", {
        value: n.name,
        maxlength: 40,
        placeholder: ph,
        oninput: (e) => (n.name = e.target.value),
      }),
    ),
    labelled(
      "May",
      el(
        "select",
        {
          onchange: (e) => {
            n.role = e.target.value;
            if (n.role === "admin") n.stations = [];
            drawSettings();
          },
        },
        [
          ["operator", "Work the buttons (operator)"],
          ["manager", "Also upload and change playlists (manager)"],
          ["admin", "Do everything (admin)"],
        ].map(([v, t]) => el("option", { value: v, selected: v === n.role }, t)),
      ),
    ),
  ),
  n.role !== "admin" &&
    settings.stations.length > 1 &&
    el(
      "div",
      {},
      el("b", {}, "For these stations. None chosen means all of them."),
      settings.stations.map((d) =>
        el(
          "label",
          { class: "c" },
          el("input", {
            type: "checkbox",
            checked: n.stations.includes(d.id),
            onchange: (e) => {
              n.stations = e.target.checked ? [...n.stations, d.id] : n.stations.filter((x) => x !== d.id);
            },
          }),
          el("span", {}, titleOf(d)),
        ),
      ),
    ),
];

// Accounts for people: who there is, and a form for a new one
const peopleBox = () =>
  box(
    el("h3", {}, "People"),
    el(
      "p",
      {},
      "Give each person their own account. The event log then says who did what, and one can be removed without changing the rest.",
    ),
    justMade &&
      justMade.kind === "user" &&
      el(
        "div",
        {},
        el("p", {}, el("b", {}, "Starting password for " + justMade.name + ". It is not shown again.")),
        el("div", { class: "secret" }, justMade.password),
        el(
          "div",
          { class: "btns", style: "margin-top:10px" },
          el("button", { onclick: () => copyText(justMade.password) }, "Copy"),
        ),
        el(
          "p",
          { class: "hint" },
          "It works once. They then choose their own password, which nobody else can see.",
        ),
      ),
    security.users.length
      ? el(
          "table",
          { class: "streams" },
          el(
            "tbody",
            {},
            security.users.map((u) =>
              el(
                "tr",
                {},
                el(
                  "td",
                  {},
                  el("b", {}, u.username),
                  el("br"),
                  el(
                    "span",
                    { class: "hint" },
                    describeRights(u) +
                      ". " +
                      (u.twoStep ? "Password and phone code" : "Password only") +
                      (u.started ? "" : ". Has not signed in yet"),
                  ),
                ),
                el(
                  "td",
                  {},
                  el(
                    "div",
                    { class: "btns", style: "justify-content:flex-end" },
                    el(
                      "button",
                      {
                        onclick: async () => {
                          if (
                            confirm(
                              "Reset the sign-in of " +
                                u.username +
                                "? Use this for a forgotten password or a lost phone. They are signed out, and get a new starting password.",
                            )
                          )
                            try {
                              justMade = {
                                kind: "user",
                                name: u.username,
                                ...(await api("users/" + u.id + "/reset", { method: "POST" })),
                              };
                              loadSecurity();
                            } catch (e) {
                              oops(e);
                            }
                        },
                      },
                      "Reset",
                    ),
                    el(
                      "button",
                      {
                        onclick: () =>
                          removeAfterAsking(
                            "users/" + u.id,
                            "Remove the account of " + u.username + "? They are signed out at once.",
                          ),
                      },
                      "Remove",
                    ),
                  ),
                ),
              ),
            ),
          ),
        )
      : el("p", { class: "hint" }, "No accounts yet. Make an admin account for yourself first."),
    el("h3", {}, "New account"),
    rightsBoxes(userForm, "Username", "Such as sam"),
    tickBox(
      "Also ask for a code from their phone",
      "Recommended. They set it up the first time they sign in.",
      {
        checked: userForm.twoStep,
        onchange: (e) => (userForm.twoStep = e.target.checked),
      },
    ),
    el("div", { class: "btns" }, el("button", { class: "main", onclick: newUser }, "Make account")),
  );

// Keys for equipment such as Companion: the list, and a form for a new one
const equipmentBox = () =>
  box(
    el("h3", {}, "Equipment"),
    el(
      "p",
      {},
      "Companion, switching software and other equipment use a key instead of a password. Give each its own. It nearly always only needs to be an operator.",
    ),
    justMade &&
      justMade.kind === "key" &&
      el(
        "div",
        {},
        el("p", {}, el("b", {}, "The key for " + justMade.name + ". Save it now: it is not shown again.")),
        el("div", { class: "secret" }, justMade.key),
        el(
          "div",
          { class: "btns", style: "margin-top:10px" },
          el("button", { onclick: () => copyText(justMade.key) }, "Copy key"),
          justMade.connectionCode &&
            el("button", { onclick: () => copyText(justMade.connectionCode) }, "Copy connection code"),
        ),
        el(
          "p",
          { class: "hint" },
          "Companion needs the connection code: the key plus this player's fingerprint, so it can tell the player from an impostor.",
        ),
      ),
    security.keys.length > 0 &&
      el(
        "table",
        { class: "streams" },
        el(
          "tbody",
          {},
          security.keys.map((k) =>
            el(
              "tr",
              {},
              el(
                "td",
                {},
                el("b", {}, k.name),
                el("br"),
                el(
                  "span",
                  { class: "hint" },
                  describeRights(k) + ". Made " + new Date(k.made).toLocaleDateString(),
                ),
              ),
              el(
                "td",
                {},
                el(
                  "button",
                  {
                    onclick: () =>
                      removeAfterAsking(
                        "keys/" + k.id,
                        "Remove the key for " + k.name + "? It stops working at once.",
                      ),
                  },
                  "Remove",
                ),
              ),
            ),
          ),
        ),
      ),
    el("h3", {}, "New key"),
    rightsBoxes(keyForm, "What is it for?", "Such as Companion"),
    el("div", { class: "btns" }, el("button", { class: "main", onclick: newKey }, "Make key")),
  );

// Whether, where and from which addresses other computers may connect
const otherComputersBox = (a) =>
  box(
    el("h3", {}, "Other computers"),
    checkBox(
      "Allow other computers on the network",
      "access.network",
      "Off means that only this PC can open this page",
    ),
    el(
      "div",
      { class: "row" },
      choiceBox(
        "Network adapter",
        "access.adapter",
        adapterChoices(a.adapter),
        "The player answers on this one only",
      ),
      numberBox("Port", "access.port", { min: 1024, max: 65535 }),
    ),
    labelled(
      "Only these addresses may connect",
      el("textarea", {
        class: "mono",
        style: "min-height:80px",
        value: a.allowed.join("\n"),
        oninput: (e) => putSetting("access.allowed", e.target.value.split(/[\s,]+/).filter(Boolean)),
      }),
      "One on each line, such as 10.10.90.20 for one PC or 10.10.90.0/24 for a range. Empty means anything on that adapter's own network. Listing just the PCs that need it is safest.",
    ),
  );

// The address to type on another computer, and how to know it is the real player
const openElsewhereBox = (a) =>
  security.address &&
  box(
    el("h3", {}, "Open it on the other computer"),
    el("p", { class: "mono" }, security.address),
    a.encrypt && [
      el(
        "p",
        {},
        "The browser will warn you the first time, because the player made its own certificate. That is expected. To be sure you have reached the real one, view the certificate in the browser and compare its SHA-256 fingerprint with this:",
      ),
      el("p", { class: "mono", style: "word-break:break-all;font-size:14px" }, security.fingerprint),
      el(
        "p",
        { class: "hint" },
        "To stop the warning, install the certificate on that computer as a trusted root certificate.",
      ),
      el(
        "div",
        { class: "btns" },
        el(
          "button",
          {
            onclick: async () => {
              try {
                download(new Blob([await api("certificate")]), "emergency-tape.crt");
              } catch (e) {
                oops(e);
              }
            },
          },
          "Save certificate",
        ),
      ),
    ],
  );

// The section itself
sections.access = () => {
  const a = settings.access,
    off = a.signIn === "never";
  return [
    el("h2", {}, "Access and security"),
    isSecondary() &&
      el(
        "div",
        { class: "todo" },
        "Accounts and keys are copied from the primary, so add and remove them there. The rest of this page is for this PC only.",
      ),
    (off || !a.encrypt) &&
      el(
        "div",
        { class: "todo" },
        el(
          "span",
          {},
          el("b", {}, "Some security is turned off. "),
          [off && "Nobody has to sign in.", !a.encrypt && "Other computers are not encrypted."]
            .filter(Boolean)
            .join(" "),
        ),
        el(
          "button",
          {
            class: "main",
            onclick: () => {
              putSetting("access.signIn", "always");
              putSetting("access.encrypt", true);
              drawSettings();
            },
          },
          "Turn it all on",
        ),
      ),
    peopleBox(),
    equipmentBox(),
    otherComputersBox(a),
    openElsewhereBox(a),
    box(
      el("h3", {}, "Simple equipment"),
      checkBox(
        "Let equipment check without a key",
        "access.simplePortOn",
        "A separate address that can only say ready, playing and the state. It is not encrypted and cannot change anything.",
      ),
      numberBox("Port", "access.simplePort", { min: 1024, max: 65535 }),
    ),
    box(
      el("h3", {}, "Turn security off"),
      el(
        "p",
        {},
        "Everything is on to begin with. Turn parts off only on a network that nobody else can reach.",
      ),
      radioButtons("When to sign in", "access.signIn", [
        ["always", "Always sign in", "On this PC too"],
        ["network", "Only from other computers", "Anyone using this PC can change everything"],
        [
          "never",
          "Never",
          "No accounts and no keys. Anyone who can open this page or reach the API can change everything",
        ],
      ]),
      checkBox(
        "Encrypt the connection to other computers",
        "access.encrypt",
        "With this off, passwords and keys can be read by others on the network. The Companion module needs it on.",
        true,
      ),
      el(
        "p",
        { class: "hint" },
        "Lost your password or phone, and no other admin? On this PC, run the program once with --reset-keys.",
      ),
    ),
  ];
};
