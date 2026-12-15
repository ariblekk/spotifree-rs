// @ts-check
import { defineConfig } from "astro/config";
import react from "@astrojs/react";
import { writeCspHashes } from "./scripts/csp.mjs";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";

/// Dev only: the Rust server keeps the API, which may live on another machine.
/// Proxy the REST endpoints so the browser only ever talks to Astro
/// (same-origin, so no CORS and no `ALLOWED_ORIGIN` needed):
///   BACKEND_ORIGIN=http://192.168.1.20:8080 npm run dev
const backend = process.env.BACKEND_ORIGIN ?? "http://127.0.0.1:8080";

const rest = ["/v1", "/healthz", "/stats/requests", "/admin/api"];

export default defineConfig({
  integrations: [react(), { name: "rust-csp", hooks: { "astro:build:done": writeCspHashes } }],
  vite: {
    plugins: [tailwindcss(), {
      name: "admin-page-routes",
      configureServer(server) {
        server.middlewares.use((request, _response, next) => {
          if (/^\/admin\/(?:library|editor|distribute(?:\/[a-zA-Z0-9]{1,128}(?:\/edit)?)?)\/?(?:\?|$)/.test(request.url ?? "")) {
            request.url = `/admin${new URL(request.url, "http://localhost").search}`;
          }
          next();
        });
      },
    }],
    resolve: {
      alias: {
        "@": fileURLToPath(new URL("./src", import.meta.url)),
      },
    },
    server: {
      // Listen on all interfaces, so the dev server is reachable from a phone
      // or another machine on the LAN (`http://192.168.1.20:4321`).
      host: true,
      proxy: Object.fromEntries(rest.map((path) => [path, backend])),
    },
  },
});
