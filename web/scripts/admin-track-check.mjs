import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const vercel = JSON.parse(readFileSync(new URL("../vercel.json", import.meta.url), "utf8"));
assert.deepEqual(vercel.rewrites.find(rule => rule.source === "/admin/api/:path*"), {
  source: "/admin/api/:path*",
  destination: "https://blexsy.blek.my.id/admin/api/:path*",
});

const entry = { track_id: "abc123", filename: "song.lrc", text: "[00:01.00]Hello\n[00:02.00]World", draft: false };
const track = { id: "abc123", name: "Song", artists: ["Artist"], album: "Album", duration_ms: 120000, image: null };
const states = ["csrf", false, false, "", [entry], "", null, "", [], false, "", "", { view: "distribute", track: "", edit: false }, "", null, {}, 20];
let cursor = 0, effects = [], timers = [], confirm = true, failRead = false;
const calls = [], listeners = {};
const location = { pathname: "/admin/distribute", search: "", get href() { return `https://example.test${this.pathname}${this.search}`; } };
const history = { pushState: (_, __, url) => { const next = new URL(url, location.href); location.pathname = next.pathname; location.search = next.search; } };
history.replaceState = history.pushState;
const dialog = { open: false, showModal() { this.open = true; }, close() { this.open = false; } };
const jsx = (type, props) => ({ type, props });
function load(file, require) {
  const module = { exports: {} };
  vm.runInNewContext(ts.transpileModule(readFileSync(new URL(file, import.meta.url), "utf8"), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX },
  }).outputText, {
    module, exports: module.exports, require, AbortController, URLSearchParams, TextEncoder, TextDecoder,
    window: { location, history, confirm: () => confirm, addEventListener: (name, fn) => { listeners[name] = fn; }, removeEventListener: name => { delete listeners[name]; }, setTimeout: fn => { timers.push(fn); return timers.length; }, clearTimeout() {} },
    fetch: async (url, options) => {
      calls.push({ url, options });
      if (failRead && url === "/admin/api/lyrics/abc123" && options.method === "GET") return { ok: false, status: 502, json: async () => ({ error: "Cannot read file" }) };
      return { ok: true, status: ["PUT", "POST", "DELETE"].includes(options?.method) ? 204 : 200,
        json: async () => url.startsWith("/v1/search") ? { tracks: [track] } : url === "/admin/api/lyrics/abc123" ? entry : [entry] };
    },
  });
  return module.exports;
}
const base = name => name === "react/jsx-runtime" ? { jsx, jsxs: jsx, Fragment: "fragment" } : name === "@/components/ui/button" ? { Button: "button" } : new Proxy({}, { get: (_, key) => key });
const sidebar = load("../src/components/admin/AdminSidebar.tsx", base);
const header = load("../src/components/admin/AdminSiteHeader.tsx", base);
const page = load("../src/screens/AdminPage.tsx", name => name === "react" ? {
  useState: () => { const i = cursor++; return [states[i], value => { states[i] = typeof value === "function" ? value(states[i]) : value; }]; },
  useRef: () => ({ current: dialog }), useEffect: effect => effects.push(effect),
} : name === "@/components/admin/AdminSidebar" ? sidebar : name === "@/components/admin/AdminSiteHeader" ? header
  : name === "@/lib/api" ? { apiUrl: path => path, duration: () => "2:00", detail: async () => ({ trackUnion: {} }) }
    : name === "@/lib/normalize" ? { normalizeTrack: () => ({ name: "Song", artists: [{ name: "Artist" }], album: { name: "Album", year: 2026 }, image: null }) } : base(name));
function nodes(node) {
  if (!node || typeof node !== "object") return [];
  if (typeof node.type === "function") return nodes(node.type(node.props));
  return [node, ...[node.props?.children].flat(Infinity).flatMap(nodes)];
}
function render() { cursor = 0; effects = []; return nodes(page.default()); }
const settle = () => new Promise(resolve => setImmediate(resolve));
const button = (tree, label) => tree.find(node => node.type === "button" && (node.props.children === label || node.props.children?.includes?.(label)));
const inlineSave = tree => tree.find(node => node.type === "button" && node.props.form === "release-lyrics-edit");
let tree = render();
assert.equal(nodes(tree.find(node => node.type === "nav")).filter(node => node.type === "button").length, 2);
button(tree, "Add release").props.onClick();
assert.equal(dialog.open, true, "Add release opens native modal, not /editor");
tree = render();
const search = tree.find(node => node.type === "input" && node.props.placeholder === "Song title or artist…");
search.props.onChange({ target: { value: "Song" } });
tree = render();
effects[2](); timers.shift()(); await settle();
assert.match(calls.at(-1).url, /\/v1\/search/);
tree = render();
const modal = tree.find(node => node.type === "dialog");
assert.equal(modal.props["aria-labelledby"], "release-dialog-title");
nodes(modal).find(node => node.type === "button" && node.props.children !== "Close").props.onClick();
await settle();
assert.equal(dialog.open, false);
assert.equal(location.pathname, "/admin/distribute/abc123/edit");
assert.ok(!calls.some(call => call.options?.method === "PUT"), "existing track opens without overwriting it");
tree = render(); effects[5](); await settle(); tree = render(); effects[6](); tree = render();
assert.equal(tree.find(node => node.props?.id === "release-lyrics-text").props.value, entry.text, "edit keeps raw timestamps");
assert.equal(inlineSave(tree).props.disabled, true);
assert.ok(!/bg-card|blur/.test(tree.find(node => node.props?.["aria-label"] === "Release details").props.className));
tree.find(node => node.props?.id === "release-lyrics-text").props.onChange({ target: { value: "[00:01.00]Updated" } });
tree = render(); assert.equal(inlineSave(tree).props.disabled, false); effects[7]();
let warned = false; listeners.beforeunload({ preventDefault() { warned = true; } }); assert.ok(warned);
confirm = false; button(tree, "Cancel").props.onClick(); assert.equal(states[12].edit, true);
location.pathname = "/admin"; listeners.popstate(); assert.equal(location.pathname, "/admin/distribute/abc123/edit");
confirm = true;
tree.find(node => node.props?.id === "release-lyrics-edit").props.onSubmit({ preventDefault() {} }); await settle();
assert.equal(calls.find(call => call.options?.method === "PUT").url, "/admin/api/drafts/abc123");
assert.equal(states[14].draft, true); assert.equal(states[12].edit, true, "Save draft stays in editor");
assert.ok(!calls.some(call => call.url.endsWith("/publish")), "save never publishes");
tree = render(); assert.equal(inlineSave(tree).props.disabled, true); assert.ok(button(tree, "Publish"));
button(tree, "Publish").props.onClick(); await settle();
assert.equal(states[14].draft, false); assert.equal(location.pathname, "/admin/distribute/abc123");
const published = calls.find(call => call.url.endsWith("/publish")); assert.equal(published.options.method, "POST"); assert.equal(published.options.headers["X-Admin-CSRF"], "csrf");
tree = render(); assert.equal(tree.find(node => node.type === "pre").props.children, "Updated");
// New track creates an empty private draft before entering ID/edit.
states[4] = []; states[8] = [track]; tree = render();
nodes(tree.find(node => node.type === "dialog")).find(node => node.type === "button" && node.props.children !== "Close").props.onClick(); await settle();
assert.deepEqual(JSON.parse(calls.filter(call => call.url === "/admin/api/drafts/abc123").at(-1).options.body), { filename: "abc123.txt", text: "" });
// Deep links, errors and old bookmarks.
location.pathname = "/admin/distribute/abc123/edit"; tree = render(); effects[4](); assert.equal(states[12].edit, true);
failRead = true; tree = render(); effects[5](); await settle(); assert.equal(states[14], null); assert.equal(states[3], "Cannot read file");
location.pathname = "/admin/library"; tree = render(); effects[4](); assert.equal(location.pathname, "/admin/distribute");
console.log("Admin release flow: modal search, ID/edit, private draft save, explicit Publish, raw LRC, dirty guards, URLs and CSRF OK");
