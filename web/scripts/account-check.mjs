import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const states = [];
let cursor = 0;
const calls = [];
let fail = false;
const track = {
  id: "23NgAzXBCwZdtwBn5hQzD5",
  name: "Song",
  artists: ["Artist"],
};
const module = { exports: {} };
const code = ts.transpileModule(
  readFileSync(
    new URL("../src/components/AccountPanel.tsx", import.meta.url),
    "utf8",
  ),
  {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      jsx: ts.JsxEmit.ReactJSX,
    },
  },
).outputText;
vm.runInNewContext(code, {
  module,
  exports: module.exports,
  require: (name) =>
    name === "react"
      ? {
          useState: (initial) => {
            const index = cursor++;
            if (!(index in states)) states[index] = initial;
            return [
              states[index],
              (value) => {
                states[index] = value;
              },
            ];
          },
        }
      : name === "@/lib/api"
        ? { apiUrl: (path) => path }
        : {},
  fetch: async (path, options) => {
    calls.push({ path, ...options });
    return {
      ok: !fail,
      status: fail ? 401 : 200,
      json: async () =>
        fail
          ? { error: "Session expired" }
          : path.endsWith("/login")
            ? { token: "secret" }
            : path.includes("?limit=")
              ? { items: [{ track, added_at: 1 }] }
              : { ok: true },
    };
  },
});
function render() {
  cursor = 0;
  return module.exports.useAccount();
}
await render().login("alice", "long-password", true);
assert.deepEqual(
  calls.slice(0, 3).map((c) => c.path),
  ["/v1/auth/register", "/v1/auth/login", "/v1/me/tracks?limit=20&offset=0"],
);
assert.equal(render().token, "secret");
assert.equal(render().favorites[0].track.name, "Song");
await render().save(track);
assert.equal(calls.at(-2).method, "PUT");
assert.equal(JSON.parse(calls.at(-2).body).track.id, track.id);
await render().remove(track.id);
assert.equal(calls.at(-2).method, "DELETE");
await render().page(20);
assert.equal(calls.at(-1).path, "/v1/me/tracks?limit=20&offset=20");
assert.ok(calls.every((c) => c.cache === "no-store"));
assert.equal(calls.at(-1).headers.Authorization, "Bearer secret");
fail = true;
await render().page(0);
assert.equal(render().token, "");
assert.equal(render().favorites.length, 0);
assert.equal(render().message, "Session expired");
fail = false;
await render().login("alice", "long-password", false);
await render().logout();
assert.equal(calls.at(-1).path, "/v1/auth/logout");
assert.equal(render().token, "");
console.log("Account checks passed");
