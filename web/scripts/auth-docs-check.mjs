// Run from repo root: node web/scripts/auth-docs-check.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const page = readFileSync(new URL("../src/screens/DocsPage.tsx", import.meta.url), "utf8");
const api = JSON.parse(readFileSync(new URL("../public/openapi.json", import.meta.url), "utf8"));
for (const path of ["/v1/auth/register", "/v1/auth/login", "/v1/auth/logout", "/v1/me", "/v1/me/password", "/v1/me/avatar"]) {
  assert.ok(page.includes(path), `Missing documented path: ${path}`);
  assert.ok(api.paths[path], `Missing OpenAPI path: ${path}`);
}
for (const action of ["register", "login"]) {
  const op = api.paths[`/v1/auth/${action}`].post;
  assert.equal(op.responses["200"].content["application/json"].schema.$ref, "#/components/schemas/AccountSession");
  assert.deepEqual(op.requestBody.content["application/json"].schema.required, ["username", "password"]);
}
const metadata = api.paths["/v1/lyrics"].get;
assert.ok(page.includes('path="/v1/lyrics"'));
assert.deepEqual(metadata.parameters.filter(p => p.required).map(p => p.name), ["title", "artist"]);
assert.deepEqual(metadata.parameters.map(p => p.name), ["title", "artist", "album", "duration_secs", "isrc"]);
assert.deepEqual(metadata.responses["200"].content, api.paths["/v1/track/{id}/lyrics"].get.responses["200"].content);
assert.equal(metadata.parameters.find(p => p.name === "duration_secs").schema.maximum, 86400);
assert.ok(metadata.responses["400"]);
assert.equal(api.paths["/v1/track/{id}/related"], undefined);
assert.equal(api.paths["/v1/me/password"].post, undefined);
assert.equal(api.paths["/v1/me/avatar"].post, undefined);
assert.doesNotMatch(page, /\/related/);
const session = api.components.schemas.AccountSession.allOf[1];
assert.ok(session.required.includes("token") && session.required.includes("device_id"));
assert.equal(api.components.securitySchemes.bearer.scheme, "bearer");
for (const value of ["30 days", "401", "Authorization: Bearer", "revoke_other_sessions"]) {
  assert.ok(page.includes(value), `Missing auth guidance: ${value}`);
}
assert.doesNotMatch(page, /admin|csrf/i, "Public docs must not disclose private management routes or auth details");
assert.doesNotMatch(JSON.stringify(api), /admin|csrf/i, "Public OpenAPI must not disclose private management routes or auth details");
for (const [path, item] of Object.entries(api.paths).filter(([path]) => path === "/v1/me/player" || path.startsWith("/v1/me/player/"))) {
  for (const operation of Object.values(item)) {
    assert.equal(operation.deprecated, true, path);
    assert.deepEqual(operation.security, [], path);
    assert.ok(operation.responses["410"], path);
    assert.equal(operation.responses["200"], undefined, path);
  }
}
const retired = api.paths["/v1/me/player"].get.responses["410"].content["application/json"].schema;
assert.equal(retired.properties.code.const, "remote_playback_deprecated");
assert.equal(retired.properties.retryable.const, false);
assert.ok(page.includes("remote_playback_deprecated"));
assert.ok(!api.paths["/v1/me/events"].get.description.includes("or poll /v1/me/player"));
console.log("Auth docs: account endpoints/session schema, bearer auth, 401 guidance and retired remote contract OK; private management details excluded");
