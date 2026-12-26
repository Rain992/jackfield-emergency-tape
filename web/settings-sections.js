"use strict";

// What is in each section of Settings. `sections` has one function for each, with the name used in
// STATION_SECTIONS or SHARED_SECTIONS. It returns a list of elements, and false or null in it is left out.
// To add a section: add it to one of those two lists, and a function with the same name here.

// The sound cards to choose from. One that is set but unplugged stays in the list, so that saving does not lose it.
const soundCardChoices = (list, p) => {
  const v = getSetting(p),
    o = [["", "Windows default"], ...list.map((x) => [x, x])];
  if (v && !list.includes(v)) o.push([v, v + " (not connected)"]);
  return o;
};

// The same for network adapters
const adapterChoices = (v) => {
  const o = [["", "Choose"], ...devices.adapters.map((a) => [a.name, a.name + "  (" + a.address + ")"])];
  if (v && !devices.adapters.some((a) => a.name === v)) o.push([v, v + " (not connected)"]);
  return o;
};

// Shown with AES67 until a network adapter has been chosen
const adapterReminder = () =>
  !settings.network.adapter &&
  el(
    "div",
    { class: "todo" },
    el("span", {}, "AES67 needs to know which network adapter is your audio network."),
    el(
      "button",
      {
        onclick: () => openSection("network"),
      },
      "Choose adapter",
    ),
  );

// How the PTP clock is, in words
function clockText() {
  const c = latest && latest.clock;
  return !c
    ? ""
    : c.locked
      ? "Synced to " +
        c.grandmaster +
        ", within " +
        Math.max(1, Math.abs(c.offsetUs)).toFixed(0) +
        " microseconds"
      : c.note || "Using this PC's own clock";
}

// One place that messages go to. `remove` takes it out of the list.
function messageBox(m, remove) {
  const t = (label, k, a = {}, h) =>
      labelled(
        label,
        el("input", {
          value: m[k],
          spellcheck: "false",
          ...a,
          oninput: (e) => {
            m[k] = e.target.value;
            showSaveBar();
          },
        }),
        h,
      ),
    s = (label, k, o) =>
      labelled(
        label,
        el(
          "select",
          {
            onchange: (e) => {
              m[k] = e.target.value;
              drawSettings();
            },
          },
          o.map(([v, x]) => el("option", { value: v, selected: v === m[k] }, x)),
        ),
      ),
    say = (label, k) =>
      el(
        "div",
        { class: "say" },
        t(label, k, { class: "mono", maxlength: 1000 }),
        el(
          "button",
          {
            disabled: !m[k],
            onclick: async () => {
              try {
                toast(
                  (
                    await api("stations/" + editingId + "/message-test", {
                      method: "POST",
                      json: { message: m, what: k },
                    })
                  ).reply,
                );
              } catch (e) {
                oops(e);
              }
            },
          },
          "Test",
        ),
      ),
    web = m.via === "post" || m.via === "get";
  return box(
    tickBox(m.name || "New", "Send messages here", {
      checked: m.enabled,
      onchange: (e) => {
        m.enabled = e.target.checked;
        showSaveBar();
      },
    }),
    el(
      "div",
      { class: "row" },
      t("Name", "name", { maxlength: 40, placeholder: "Such as Studio clock" }),
      s("Send by", "via", [
        ["post", "Web (POST)"],
        ["get", "Web (GET)"],
        ["tcp", "TCP"],
        ["udp", "UDP"],
      ]),
      web && m.via === "post"
        ? s("Written as", "format", [
            ["text", "Plain text"],
            ["json", "JSON"],
            ["form", "Web form"],
          ])
        : "",
    ),
    t(
      "Address",
      "address",
      {
        class: "mono",
        placeholder: web
          ? m.via === "get"
            ? "http://192.168.1.50/show?text={message}"
            : "http://192.168.1.50/nowplaying"
          : "192.168.1.50:3310",
      },
      m.via === "get"
        ? "Put {message} where the message should go."
        : web
          ? "Starts with http://"
          : "An address and a port",
    ),
    say("A new song", "song"),
    say("The tape stopped", "stopped"),
    say("A problem", "problem"),
    say("The problem is over", "problemOver"),
    el(
      "p",
      { class: "hint" },
      "Leave one empty to send nothing for it. You can use {artist} {title} {name} {seconds} {station} {problem} {time}. The artist and title come from the file, or from a name like Artist - Title.",
    ),
    el(
      "div",
      { class: "btns" },
      el(
        "button",
        {
          onclick: () => {
            remove();
            drawSettings();
          },
        },
        "Remove",
      ),
    ),
  );
}
const sections = {
  output() {
    const n = editing().output.aes67;
    return [
      el("h2", {}, "Output"),
      el(
        "p",
        {},
        "Where this station's tape goes. The output is always there, silent when the tape is stopped, so your switching can find it at any time. You can use both at once.",
      ),
      box(
        checkBox(
          "AES67 network stream",
          "output.aes67.enabled",
          "Stereo, 48 kHz, 1 ms packets, which every AES67 device can receive",
          true,
        ),
        n.enabled && [
          adapterReminder(),
          el(
            "div",
            { class: "row" },
            textBox("Stream name", "output.aes67.name", { maxlength: 60 }),
            textBox(
              "Multicast address",
              "output.aes67.address",
              { class: "mono", nul: 1, placeholder: "239.69.1.1" },
              "Must not be used by any other stream",
            ),
            numberBox("Port", "output.aes67.port"),
            choiceBox("Format", "output.aes67.encoding", [
              ["L24", "24-bit (normal)"],
              ["L16", "16-bit"],
            ]),
          ),
          el(
            "div",
            { class: "btns" },
            el("button", { onclick: suggestAddress }, "Suggest an address"),
            el(
              "button",
              {
                onclick: async () => {
                  try {
                    await navigator.clipboard.writeText(await api("stations/" + editingId + "/sdp"));
                    toast("Copied");
                  } catch (e) {
                    oops(e);
                  }
                },
              },
              "Copy stream description (SDP)",
            ),
          ),
          el(
            "p",
            { class: "hint" },
            "Dante devices need AES67 mode turned on, and only accept addresses that start with the prefix set in Dante Controller (239.69 unless it was changed).",
          ),
        ],
      ),
      box(
        checkBox(
          "Sound card: jack or XLR",
          "output.card.enabled",
          "The built-in jack, a USB interface or a card with XLR outputs on this PC",
          true,
        ),
        editing().output.card.enabled && [
          choiceBox(
            "Sound card",
            "output.card.device",
            soundCardChoices(devices.outputs, "output.card.device"),
            "If it is not in the list, plug it in and open this page again. Do not let Windows or other programs play sounds on this card: they would go to air.",
          ),
          numberBox(
            "Buffer (ms)",
            "output.card.bufferMs",
            { min: 3, max: 500 },
            "30 suits most sound cards. Raise it if you hear clicks.",
          ),
        ],
      ),
    ];
  },
  play() {
    return [
      el("h2", {}, "Playback"),
      box(
        radioButtons("When to play", "play.autoStart", [
          [
            false,
            "Wait for Start",
            "It stays ready and silent until Start is pressed on this page, in Companion, or sent through the API",
          ],
          [true, "Always running", "It starts with the program and repeats all the time"],
        ]),
      ),
      box(
        checkBox("Repeat the playlist", "play.repeat", "If this is off, it plays the list once and stops"),
        checkBox("Shuffle", "play.shuffle", "A different order each time through the playlist"),
        choiceBox("After Stop, the next Start plays from", "play.startFrom", [
          ["top", "The top of the playlist"],
          ["here", "Where it was stopped"],
        ]),
        checkBox(
          "Overlap tracks",
          "play.overlap",
          "Each track starts as the one before fades away, up to 10 seconds early, and silence at the start of a track is left out. For a playlist of separate songs. Tracks that end suddenly are not overlapped.",
        ),
        numberBox(
          "Jingle after every … tracks",
          "play.jingleEvery",
          { min: 0, max: 100 },
          "0 means never. Choose the jingles on the Tapes page. They play in turn.",
        ),
        numberBox("Fade out on Stop (seconds)", "play.fadeSeconds", { min: 0, max: 30, step: 0.5 }),
      ),
      box(
        el("h3", {}, "Loudness"),
        checkBox(
          "Loudness normalisation",
          "play.normalise",
          "Every tape plays at the same loudness, measured to EBU R128 when it is uploaded. The file itself is never changed, and peaks never go above -1 dBTP.",
          true,
        ),
        editing().play.normalise &&
          numberBox(
            "Target loudness (LUFS)",
            "play.targetLufs",
            { min: -40, max: -9, step: 0.5 },
            "-23 is the European broadcast standard. If your station is processed to be louder, use the level of your normal programme here. Changes are heard from the next tape.",
          ),
      ),
      box(
        numberBox(
          "Silence alarm after (seconds)",
          "play.silenceSeconds",
          { min: 0, max: 3600 },
          "0 turns the alarm off",
        ),
      ),
    ];
  },
  network() {
    return [
      el("h2", {}, "Audio network"),
      el("p", {}, "Only needed for AES67."),
      box(
        choiceBox(
          "Network adapter",
          "network.adapter",
          adapterChoices(settings.network.adapter),
          "Pick the adapter plugged in to your audio network. Avoid Wi-Fi.",
        ),
        numberBox("PTP domain", "network.ptpDomain", { min: 0, max: 127 }, "0 for nearly every network"),
      ),
      box(
        el("h3", {}, "PTP clock"),
        el("p", { class: "mono", id: "clk" }, clockText()),
        el(
          "p",
          { class: "hint" },
          "AES67 devices share one clock, sent by a master on the network. If it never syncs, check that Windows Firewall allows this program on this network.",
        ),
        textBox(
          "Only trust a clock at this address",
          "network.ptpOnlyFrom",
          { class: "mono", nul: 1, placeholder: "Anyone" },
          "Leave this empty if your network has a spare clock that takes over by itself.",
        ),
        el(
          "div",
          { class: "btns" },
          el(
            "button",
            {
              disabled: !(latest && latest.clock.from),
              onclick: () => {
                putSetting("network.ptpOnlyFrom", latest.clock.from);
                drawSettings();
              },
            },
            latest && latest.clock.from
              ? "Use the current one (" + latest.clock.from + ")"
              : "Nothing received yet",
          ),
        ),
      ),
    ];
  },
  messages() {
    const list = editing().messages,
      add = (x) => {
        list.push({
          name: "",
          enabled: true,
          via: "post",
          address: "",
          format: "text",
          song: "",
          stopped: "",
          problem: "",
          problemOver: "",
          ...x,
        });
        drawSettings();
      };
    return [
      el("h2", {}, "Messages"),
      el(
        "p",
        {},
        "Tells other equipment what this station's tape is playing, and when there is a problem. Songs are only sent while the tape plays, so it never talks over your normal now-playing text.",
      ),
      list.map((m, i) => messageBox(m, () => list.splice(i, 1))),
      box(
        el(
          "div",
          { class: "btns" },
          el(
            "button",
            {
              class: "main",
              disabled: list.length >= 8,
              onclick: () =>
                add({ name: "Now playing", format: "form", song: "title={title}&artist={artist}" }),
            },
            "Add now playing",
          ),
          el(
            "button",
            {
              disabled: list.length >= 8,
              onclick: () =>
                add({
                  name: "Studio clock",
                  via: "tcp",
                  problem: "{station}: {problem}",
                  problemOver: "{station}: emergency tape OK",
                }),
            },
            "Add problem alerts",
          ),
        ),
        el(
          "p",
          { class: "hint" },
          "The words are only a starting point: change them to what your equipment expects. These messages are not encrypted.",
        ),
      ),
    ];
  },
  stations() {
    return [
      el("h2", {}, "Stations and CPU"),
      el(
        "p",
        {},
        "One PC can play for several stations, each with its own tapes, buttons and output. If this PC fails, all of them stop together. A second PC can take over their AES67 streams: see Primary and secondary.",
      ),
      box(
        settings.stations.map((d) =>
          el(
            "div",
            { class: "unitrow", "data-id": d.id },
            el("span", { class: "mono" }, "No. " + d.id),
            el("input", {
              value: d.name,
              maxlength: 40,
              placeholder: "Station " + d.id,
              "aria-label": "Name of station " + d.id,
              oninput: (e) => {
                d.name = e.target.value;
                showSaveBar();
              },
            }),
            el("span", { class: "hint use" }),
            el(
              "div",
              { class: "btns" },
              el(
                "button",
                {
                  onclick: () => {
                    editingId = d.id;
                    openSection("output");
                  },
                },
                "Set up",
              ),
              settings.stations.length > 1 &&
                el(
                  "button",
                  {
                    onclick: () => {
                      if (
                        confirm(
                          "Remove " +
                            titleOf(d) +
                            "? When you press Save, its sound stops and its tapes are taken away. They are deleted after 7 days.",
                        )
                      ) {
                        settings.stations = settings.stations.filter((x) => x !== d);
                        drawSettings();
                      }
                    },
                  },
                  "Remove",
                ),
            ),
          ),
        ),
        el(
          "div",
          { class: "btns" },
          el(
            "button",
            { class: "main", disabled: settings.stations.length >= 16, onclick: addStation },
            "Add a station",
          ),
          el("span", { class: "hint" }, "Up to 16. A new one starts with no tapes and no output."),
        ),
      ),
      box(
        el("h3", {}, "Logos"),
        el(
          "p",
          {},
          "A station's logo is shown beside it on the Player page. With no logo, no space is left for one.",
        ),
        settings.stations.map((d) => {
          const live = latest && latest.stations.find((x) => x.id === d.id),
            v = live && live.logo;
          return el(
            "div",
            { class: "logorow", "data-logo": d.id },
            v ? logo(d.id, v) : el("div", { class: "logo none" }, "None"),
            el("b", {}, titleOf(d)),
            live
              ? el(
                  "div",
                  { class: "btns" },
                  el("button", { onclick: () => pickLogo(d.id) }, v ? "Change" : "Add a logo"),
                  v &&
                    el(
                      "button",
                      {
                        onclick: () =>
                          api("stations/" + d.id + "/logo", { method: "DELETE" }).then(
                            () => redrawWhenLogoChanges(d.id, false),
                            oops,
                          ),
                      },
                      "Remove",
                    ),
                )
              : el("span", { class: "hint" }, "Press Save first"),
          );
        }),
        el(
          "p",
          { class: "hint" },
          "PNG, JPEG, SVG or WebP. Any shape: it is fitted inside a square and never stretched. It is saved at once.",
        ),
      ),
      box(
        el("h3", {}, "Processor"),
        el("div", { class: "track wide", id: "big" }, el("i"), el("i")),
        el("p", { id: "bigtext" }),
        el(
          "p",
          { class: "hint" },
          "The orange part is this program. Checking a new upload uses more, but only what nothing else needs.",
        ),
      ),
    ];
  },
  control() {
    const c = settings.access,
      ip = (devices.adapters.find((a) => a.name === c.adapter) || {}).address || "<this PC>",
      u = "http://" + ip + ":" + c.simplePort + "/api/v1/stations/",
      row = (p, t) => el("tr", {}, el("td", { class: "mono" }, p), el("td", {}, t));
    return [
      el("h2", {}, "Switching and API"),
      el(
        "p",
        {},
        "This program plays the tape. Changing over to it is done by your switching software, which can use the addresses here to check and control it.",
      ),
      box(
        el("h3", {}, "Station numbers"),
        el(
          "p",
          {},
          "Every address has the station's number in it, and the number never changes: " +
            settings.stations.map((d) => d.id + " is " + titleOf(d)).join(", ") +
            ".",
        ),
      ),
      box(
        el("h3", {}, "Is it safe to switch to the tape?"),
        c.simplePortOn
          ? [
              el("p", {}, "Any device that can read a web address can ask. Treat no answer as not ready."),
              el(
                "table",
                { class: "streams" },
                el(
                  "tbody",
                  {},
                  row(
                    u + settings.stations[0].id + "/ready",
                    "1 when there is sound waiting and a working output",
                  ),
                  row(u + settings.stations[0].id + "/playing", "1 while it is playing"),
                  row(u + settings.stations[0].id + "/state", "playing, stopping or stopped"),
                ),
              ),
            ]
          : el(
              "p",
              {},
              "To let simple equipment ask without a key, turn on “Let equipment check without a key” in Access and security.",
            ),
      ),
      box(
        el("h3", {}, "Commands"),
        el(
          "p",
          {},
          "Sent as POST, with an operator key (Access and security, Equipment) in the X-Api-Key header. For Bitfocus Companion, use the module that came with this program instead, and paste in the connection code from Access and security.",
        ),
        el(
          "pre",
          {},
          "https://" + ip + ":" + c.port + "/api/v1/stations/" + settings.stations[0].id + "/actions/start",
        ),
        el(
          "table",
          { class: "streams" },
          el(
            "tbody",
            {},
            row("start", "Plays at once"),
            row("stop", "Fades out"),
            row("toggle", "One or the other"),
            row("restart", "From the top of the playlist"),
            row("next, previous", "One tape on or back"),
            row("play", 'A chosen tape: {"item": 2, "at": 30}'),
          ),
        ),
        el("p", { class: "hint" }, "Uploading, playlists and everything else are described in docs/API.md."),
        el(
          "div",
          { class: "btns" },
          el(
            "button",
            {
              onclick: () => openSection("access"),
            },
            "Access and security",
          ),
        ),
      ),
    ];
  },
  general() {
    return [
      el("h2", {}, "General"),
      box(
        textBox("Name shown at the top", "general.name", { maxlength: 60, placeholder: "Emergency Tape" }),
        numberBox(
          "Largest file (GB)",
          "general.maxFileGb",
          { min: 0.1, max: 1000, step: 0.1 },
          "An hour of 24-bit stereo WAV is about 1 GB. An hour of MP3 is about 0.15 GB.",
        ),
        numberBox("Web page port on this PC", "general.port", { min: 1024, max: 65535 }),
        checkBox(
          "Start when this PC is signed in to",
          "general.startWithWindows",
          "The player then starts in the background, without opening this page",
        ),
      ),
      box(
        el("h3", {}, "Program"),
        el("p", {}, "Jackfield Emergency Tape, version " + (latest ? latest.version : "")),
        el(
          "div",
          { class: "btns" },
          el(
            "button",
            {
              onclick: () =>
                confirm("Restart the player? Every station's tape stops for a few seconds.") &&
                api("restart", { method: "POST" }).catch(oops),
            },
            "Restart",
          ),
          el(
            "button",
            {
              onclick: () =>
                confirm(
                  "Stop the player completely? No station will have a backup until it is started again on the PC.",
                ) && api("stop", { method: "POST" }).catch(oops),
            },
            "Stop the program",
          ),
        ),
        el("p", { class: "hint" }, "Closing this page does not stop the player."),
      ),
    ];
  },
};

// Any picture is made into a small PNG here, so that is all the player ever has to accept. It also takes out
// anything hidden in the file, such as where a photo was taken.
const readFile = (f, as) =>
  new Promise((y, n) => {
    const r = new FileReader();
    r.onload = () => y(r.result);
    r.onerror = () => n(new Error("That file could not be read"));
    r[as](f);
  });

// Lets the person choose a picture, and sends it at once, at most 320 pixels each way
function pickLogo(id) {
  const f = el("input", {
    type: "file",
    accept: "image/png,image/jpeg,image/svg+xml,image/webp",
    onchange: async () => {
      const file = f.files[0];
      if (!file) return;
      try {
        if (file.size > 20e6) throw new Error("That picture is too big. The most is 20 MB");
        const img = new Image();
        img.src = await readFile(file, "readAsDataURL");
        try {
          await img.decode();
        } catch {
          throw new Error("That is not a picture this browser can read");
        }
        let w = img.naturalWidth || 300,
          h = img.naturalHeight || 300;
        const k = 320 / Math.max(w, h);
        if (k < 1 || file.type === "image/svg+xml") {
          w *= k;
          h *= k;
        }
        const c = el("canvas", { width: Math.max(1, Math.round(w)), height: Math.max(1, Math.round(h)) }),
          x = c.getContext("2d");
        x.imageSmoothingQuality = "high";
        x.drawImage(img, 0, 0, c.width, c.height);
        const png = await new Promise((y) => c.toBlob(y, "image/png"));
        await api("stations/" + id + "/logo", { method: "PUT", body: png });
        redrawWhenLogoChanges(id, true);
        toast("Logo saved");
      } catch (e) {
        oops(e);
      }
    },
  });
  f.click();
}

// The new logo arrives with the next status, a tenth of a second later.
function redrawWhenLogoChanges(id, want) {
  const was = (latest.stations.find((s) => s.id === id) || {}).logo;
  let n = 0;
  const t = setInterval(() => {
    const now = (latest.stations.find((s) => s.id === id) || {}).logo;
    if ((now !== was && !!now === want) || ++n > 20) {
      clearInterval(t);
      if (page === "set" && section === "stations") drawSettings();
    }
  }, 100);
}

// A new station: a copy of the first one's settings, with nothing that could disturb it. It gets a number that no
// station has, and no output, so it cannot use the same sound card or stream address.
function addStation() {
  const id = Math.max(...settings.stations.map((d) => d.id)) + 1,
    d = JSON.parse(JSON.stringify(settings.stations[0]));
  Object.assign(d, { id, name: "" });
  d.messages = [];
  d.output.card.enabled = false;
  d.output.card.device = "";
  Object.assign(d.output.aes67, { enabled: false, address: null, name: "Emergency tape " + id });
  settings.stations.push(d);
  drawSettings();
}

// The big processor bar, and what each station is doing
function drawLoad() {
  const c = latest && latest.cpu,
    b = $("big");
  if (!c || !b) return;
  cpuBar(b, c);
  setText($("bigtext"), "This PC " + c.pc.toFixed(0) + "%, this program " + c.program.toFixed(1) + "%");
  document.querySelectorAll(".unitrow").forEach((r) => {
    const d = latest.stations.find((d) => d.id === +r.dataset.id);
    setText(r.querySelector(".use"), d ? WORD[d.state] : "Press Save to start it");
  });
}

// Finds a multicast address that nothing else uses, as far as this PC can hear. It starts from this PC's own address
// (10.10.90.20 gives 239.69.90.20), and Dante accepts it because it starts with 239.69.
function suggestAddress() {
  const a = devices.adapters.find((a) => a.name === settings.network.adapter);
  const p = (a ? a.address : "0.0.1.1").split(".");
  let l = +p[3] || 1,
    x;
  do {
    x = "239.69." + p[2] + "." + l;
    l = (l % 254) + 1;
  } while (
    foundStreams.some((s) => s.address === x && !s.ours) ||
    settings.stations.some((d) => d !== editing() && d.output.aes67.address === x)
  );
  putSetting("output.aes67.address", x);
  drawSettings();
}
