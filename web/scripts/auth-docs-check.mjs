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
const session = api.components.schemas.AccountSession.allOf[1];
assert.ok(session.required.includes("token") && session.required.includes("device_id"));
assert.equal(api.components.securitySchemes.bearer.scheme, "bearer");
for (const value of ["30 days", "401", "Authorization: Bearer", "revoke_other_sessions"]) {
  assert.ok(page.includes(value), `Missing auth guidance: ${value}`);
}
assert.doesNotMatch(page, /admin|csrf/i, "Public docs must not disclose private management routes or auth details");
assert.doesNotMatch(JSON.stringify(api), /admin|csrf/i, "Public OpenAPI must not disclose private management routes or auth details");
console.log("Auth docs: account endpoints/session schema, bearer auth and 401 guidance OK; private management details excluded");
