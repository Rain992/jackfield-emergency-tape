"use strict";

// Who is using the page, and every step of signing in: the first account, password, new password, setting up
// a phone and its code. The player decides which step comes next. This only shows it.

// Asks the player who we are. Shows the sign-in form if it does not know us.
let whoWeAre = {},
  signInForm = null;

// Also shows or hides what depends on it: Settings, the account button, and the warning when security is off.
async function askWhoWeAre() {
  try {
    whoWeAre = await (await fetch("/api/v1/me")).json();
  } catch {
    return;
  }
  answered = true;
  role = whoWeAre.role;
  thisPc = whoWeAre.thisPc;
  $("account").hidden = !whoWeAre.account;
  $("account").textContent = whoWeAre.name || "";
  const warn = [
    whoWeAre.signIn === "never" && "Security is off: anyone who can open this page can change everything.",
    !whoWeAre.encrypted &&
      !thisPc &&
      "This page is not encrypted: others on the network can read what is typed here.",
  ]
    .filter(Boolean)
    .join(" ");
  $("open").hidden = !warn;
  setText($("open"), warn);
  document.querySelector("header [data-page=set]").hidden = role !== "admin";
  if (!role) {
    $("lost").hidden = true;
    if (!signInForm) whoWeAre.setup ? firstTime() : signIn();
  } else {
    if (signInForm && signInForm !== "account") closeForm();
    if (role !== "admin" && page === "set") showPage("live");
  }
}

// Takes the sign-in form away
function closeForm() {
  signInForm = null;
  $("signin").hidden = true;
  $("sibox").replaceChildren();
}

// One box that every step of signing in is shown in. `go` runs when it is sent.
function signInStep(kind, title, parts, button, go, extra) {
  signInForm = kind;
  $("signin").hidden = false;
  const err = el("p", { id: "sierr", role: "alert" }),
    b = el("button", { class: "main", type: "submit" }, button);
  $("sibox").replaceChildren(
    el("h2", {}, title),
    ...parts.flat().filter(Boolean),
    err,
    el("div", { class: "btns" }, b, extra),
  );
  $("signin").onsubmit = async (e) => {
    e.preventDefault();
    if (b.disabled) return;
    b.disabled = true;
    err.textContent = "";
    try {
      await go();
    } catch (x) {
      err.textContent = x.message;
    } finally {
      b.disabled = false;
    }
  };
  const f = $("sibox").querySelector("input:not([type=checkbox])");
  if (f) f.focus();
}

// A box to type in on the sign-in form
const signInField = (id, label, a = {}, hint) =>
  labelled(label, el("input", { id, spellcheck: "false", autocapitalize: "none", ...a }), hint);
const PASSWORD_HINT =
  "At least 12 characters (15 without the phone app). Four or five words that do not belong together are strong and easy to remember.";

// The new password, if both boxes have the same
const samePasswordTwice = () => {
  if ($("sinew").value !== $("sinew2").value) throw new Error("The two passwords are not the same");
  return $("sinew").value;
};

// The two boxes for a new password
const newPasswordBoxes = () => [
  signInField("sinew", "New password", { type: "password", autocomplete: "new-password" }, PASSWORD_HINT),
  signInField("sinew2", "The same again", { type: "password", autocomplete: "new-password" }),
];

// The very first start: make the first admin account, or choose to run without security. Only this PC may do it.
function firstTime() {
  signInStep(
    "setup",
    "Make your admin account",
    [
      el(
        "p",
        {},
        "This is the first start. Make the account that controls everything. You can add accounts for other people afterwards.",
      ),
      signInField("siname", "Username", { autocomplete: "username" }),
      newPasswordBoxes(),
      tickBox(
        "Also ask for a code from my phone",
        "Recommended. Uses a free authenticator app, and works with no internet. A stolen password is then no use by itself.",
        { id: "sitwo", checked: true },
      ),
    ],
    "Make account",
    async () => {
      const username = $("siname").value,
        password = samePasswordTwice();
      await api("setup", { method: "POST", json: { username, password, twoStep: $("sitwo").checked } });
      await sendSignIn({ username, password });
    },
    el(
      "button",
      {
        type: "button",
        onclick: async () => {
          if (
            confirm(
              "Run without any security? Anyone who can open this page will be able to stop the backup, delete tapes and change everything. You can turn it on later in Settings.",
            )
          )
            try {
              await api("setup", { method: "POST", json: { username: "", password: "", noSignIn: true } });
              location.reload();
            } catch (e) {
              oops(e);
            }
        },
      },
      "Run without security",
    ),
  );
}

// The ordinary sign-in form
function signIn() {
  signInStep(
    "signin",
    "Sign in",
    [
      whoWeAre.setup === false &&
        !thisPc &&
        !whoWeAre.encrypted &&
        el("p", { class: "hint" }, "This connection is not encrypted."),
      signInField("siname", "Username", { autocomplete: "username" }),
      signInField("sipass", "Password", { type: "password", autocomplete: "current-password" }),
    ],
    "Sign in",
    () => sendSignIn({ username: $("siname").value, password: $("sipass").value }),
  );
}

// Sends what we have. The player answers with what it needs next.
async function sendSignIn(x) {
  const r = await api("sign-in", { method: "POST", json: x });
  const again = el(
    "button",
    {
      type: "button",
      onclick: () => {
        signInForm = null;
        signIn();
      },
    },
    "Start again",
  );
  if (r.next === "new-password")
    signInStep(
      "new",
      "Choose your own password",
      [el("p", {}, "The password you were given only works once."), newPasswordBoxes()],
      "Use this password",
      async () => {
        const p = samePasswordTwice();
        await sendSignIn({ ...x, newPassword: p });
      },
      again,
    );
  else if (r.next === "set-up") {
    const p = x.newPassword || x.password,
      u =
        "otpauth://totp/" +
        encodeURIComponent("Emergency Tape:" + x.username) +
        "?secret=" +
        r.secret +
        "&issuer=Emergency%20Tape";
    signInStep(
      "phone",
      "Set up your phone",
      [
        el(
          "p",
          {},
          "1. Open an authenticator app on your phone, such as Google Authenticator, Microsoft Authenticator or Aegis. 2. Scan this code. 3. Type the six numbers that the app shows.",
        ),
        el("div", { class: "qr" }, qr(u)),
        el(
          "details",
          {},
          el("summary", {}, "Cannot scan it?"),
          el("p", {}, "Type this into the app as a key, time based:"),
          el("div", { class: "secret", style: "font-size:16px" }, r.secret.match(/.{4}/g).join(" ")),
        ),
        codeBox(),
      ],
      "Sign in",
      () => sendSignIn({ username: x.username, password: p, code: $("sicode").value }),
      again,
    );
  } else if (r.next === "code") {
    const p = x.newPassword || x.password;
    signInStep(
      "code",
      "Enter the code",
      [
        el("p", {}, "Type the six numbers that your authenticator app shows now."),
        codeBox(),
        el("p", { class: "hint" }, "Lost your phone? An admin can reset your sign-in."),
      ],
      "Sign in",
      () => sendSignIn({ username: x.username, password: p, code: $("sicode").value }),
      again,
    );
  } else {
    closeForm();
    lastHeard = Date.now();
    await askWhoWeAre();
    if (!socket) connect();
  }
}

// The box for the six numbers from the phone. The phone may show them with a space, so there is room for seven.
const codeBox = () =>
  signInField("sicode", "Code", {
    class: "mono",
    inputmode: "numeric",
    autocomplete: "one-time-code",
    maxlength: 7,
  });

// The person's own name at the top: change the password, or sign out
$("account").onclick = () =>
  signInStep(
    "account",
    whoWeAre.name,
    [
      el("h3", {}, "Change your password"),
      signInField("siold", "Password now", { type: "password", autocomplete: "current-password" }),
      newPasswordBoxes(),
    ],
    "Change password",
    async () => {
      await api("password", {
        method: "POST",
        json: { password: $("siold").value, newPassword: samePasswordTwice() },
      });
      closeForm();
      toast("Password changed. Other places were signed out");
    },
    [
      el(
        "button",
        {
          type: "button",
          onclick: async () => {
            await api("sign-out", { method: "POST" }).catch(() => {});
            location.reload();
          },
        },
        "Sign out",
      ),
      el("button", { type: "button", onclick: closeForm }, "Close"),
    ],
  );
