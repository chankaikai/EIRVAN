// Site account-page DOM tests (jsdom). Not wired into CI (the
// site has no node toolchain); run manually:
//   npm install jsdom   (anywhere, then NODE_PATH=<dir>/node_modules)
//   node tests/site-account.test.mjs
import fs from "node:fs";
import { createRequire } from "node:module";

let JSDOM;
try {
  ({ JSDOM } = await import("jsdom"));
} catch {
  const require = createRequire(import.meta.url);
  ({ JSDOM } = require("jsdom"));
}

const site = new URL("../site/", import.meta.url);
const read = (name) => fs.readFileSync(new URL(name, site), "utf8");
let pass = 0, fail = 0;
const check = (name, cond) => {
  cond ? pass++ : (fail++, console.log("FAIL", name));
};
const tick = () => new Promise((r) => setTimeout(r, 30));

// Pure helpers exported by account.js.
{
  const require = createRequire(import.meta.url);
  const helpers = require(new URL("../site/account.js", import.meta.url).pathname);
  check("avatarInitial default E", helpers.avatarInitial("Eirid_AB3K9Q") === "E");
  check("avatarInitial chinese", helpers.avatarInitial("池小池") === "池");
  check("avatarInitial empty E", helpers.avatarInitial("") === "E");
  check("usernameError ok", helpers.usernameError("池小池_01") === "");
  check("usernameError short", helpers.usernameError("x") !== "");
  check("usernameError chars", helpers.usernameError("bad name!") !== "");
  const v = helpers.entryVisibility({ entry_visibility: { show_register: false } });
  check("entryVisibility partial", v.show_login && !v.show_register && v.show_activation);
  const d = helpers.entryVisibility(null);
  check("entryVisibility default shown",
    d.show_login && d.show_register && d.show_activation);
}

function accountPage({ status, me, token }) {
  const dom = new JSDOM(read("account.html"), {
    url: "https://eirvan.pages.dev/account.html",
    runScripts: "dangerously",
    pretendToBeVisual: true,
  });
  const { window } = dom;
  window.fetch = (url) => {
    const body = String(url).includes("/public/status") ? status
      : String(url).includes("/auth/me") ? me
      : { ok: true };
    return Promise.resolve({
      ok: true, status: 200,
      text: () => Promise.resolve(JSON.stringify(body)),
      json: () => Promise.resolve(body),
    });
  };
  if (token) window.sessionStorage.setItem("eirvan-token", token);
  // jsdom lacks the form named-property getter browsers have
  // (form.email etc.); polyfill it from form.elements.
  window.document.querySelectorAll("form").forEach((form) => {
    [...form.elements].forEach((el) => {
      if (el.name && !(el.name in form))
        Object.defineProperty(form, el.name, { value: el });
    });
  });
  window.eval(read("account.js"));
  return window;
}

// Logged out, entries shown by default.
{
  const w = accountPage({ status: { ok: true, entry_visibility: {
    show_login: true, show_register: true, show_activation: true } } });
  await tick();
  check("tabs shown by default",
    !w.document.getElementById("tabLogin").hidden &&
    !w.document.getElementById("tabRegister").hidden);
  check("hidden note stays hidden",
    w.document.getElementById("entryHiddenNote").hidden);
}

// Logged out, register hidden -> login panel only.
{
  const w = accountPage({ status: { ok: true, entry_visibility: {
    show_login: true, show_register: false, show_activation: true } } });
  await tick();
  check("register tab hidden", w.document.getElementById("tabRegister").hidden);
  check("login panel shown", !w.document.getElementById("panelLogin").hidden);
}

// Logged out, both hidden -> notice, no forms.
{
  const w = accountPage({ status: { ok: true, entry_visibility: {
    show_login: false, show_register: false, show_activation: false } } });
  await tick();
  check("both hidden notice", !w.document.getElementById("entryHiddenNote").hidden);
  check("both hidden panels",
    w.document.getElementById("panelLogin").hidden &&
    w.document.getElementById("panelRegister").hidden &&
    w.document.getElementById("panelReset").hidden);
}

// Logged in: profile + letter avatar + change-password checkbox,
// unaffected by hidden entries.
{
  const me = { ok: true,
    user: { email: "a@test.com", username: "池小池_01", avatar: "",
            created_ms: 1700000000000, banned: false },
    entitlement: { entitled: false }, devices: [], device_limit: 3 };
  const w = accountPage({
    status: { ok: true, entry_visibility: {
      show_login: false, show_register: false, show_activation: false } },
    me, token: "tok",
  });
  await tick();
  const doc = w.document;
  check("me view shown despite hidden entries", !doc.getElementById("meView").hidden);
  check("username rendered", doc.getElementById("meUsername").textContent === "池小池_01");
  check("letter avatar initial", doc.getElementById("meAvatar").textContent === "池");
  check("profile input seeded",
    doc.getElementById("profileForm").username.value === "池小池_01");
  check("clear avatar hidden without image", doc.getElementById("avatarClear").hidden);
  check("logout-others checked by default",
    doc.getElementById("changePasswordForm").logout_others.checked === true);
}

// Logged in with avatar image.
{
  const png = "data:image/png;base64,iVBORw0KGgo=";
  const me = { ok: true,
    user: { email: "a@test.com", username: "Eirid_AB3K9Q", avatar: png,
            created_ms: 1700000000000, banned: false },
    entitlement: { entitled: true, permanent: true }, devices: [], device_limit: 3 };
  const w = accountPage({ status: { ok: true }, me, token: "tok" });
  await tick();
  const avatar = w.document.getElementById("meAvatar");
  check("avatar image class", avatar.classList.contains("has-image"));
  check("avatar image url", avatar.style.backgroundImage.includes("data:image/png"));
  check("clear avatar shown with image", !w.document.getElementById("avatarClear").hidden);
}

// Index nav entry visibility via app.js.
async function indexPage(visibility) {
  const dom = new JSDOM(read("index.html"), {
    url: "https://eirvan.pages.dev/",
    runScripts: "dangerously",
    pretendToBeVisual: true,
  });
  const { window } = dom;
  window.fetch = () => Promise.resolve({
    ok: true, status: 200,
    json: () => Promise.resolve({ ok: true, entry_visibility: visibility }),
    text: () => Promise.resolve("{}"),
  });
  window.eval(read("app.js"));
  window.document.dispatchEvent(new window.Event("DOMContentLoaded"));
  await tick();
  return window;
}
{
  const w = await indexPage({ show_login: false, show_register: false, show_activation: true });
  const links = [...w.document.querySelectorAll("[data-account-entry]")];
  check("index entries hidden", links.length === 2 && links.every((a) => a.hidden));
}
{
  const w = await indexPage({ show_login: true, show_register: false, show_activation: true });
  const links = [...w.document.querySelectorAll("[data-account-entry]")];
  check("index entry login only",
    links.every((a) => !a.hidden && a.textContent === "登录"));
}
{
  const w = await indexPage(undefined);
  const links = [...w.document.querySelectorAll("[data-account-entry]")];
  check("index entries default shown",
    links.every((a) => !a.hidden && a.textContent.includes("注册")));
}

console.log(`pass ${pass} fail ${fail}`);
process.exit(fail ? 1 : 0);
