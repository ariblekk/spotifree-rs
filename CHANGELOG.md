# Changelog

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versions use [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Private `/admin` lyrics dashboard with Spotifree track search, UTF-8 LRC/TXT
  upload/edit/delete, HttpOnly sessions, CSRF protection and login throttling.
  Files live in a separate PocketBase `lyrics` collection; uploaded lyrics take
  priority over providers. Backend-only PocketBase credentials authorize writes.
- `GET /v1/track/{id}/lyrics` resolves lyrics server-side (lrc.red by ISRC, then
  LRCLIB) and caches them for 6 hours. The UI calls it instead of reaching the
  providers from the browser, so a visitor's IP no longer reaches them.
- `GET /openapi.json` publishes an OpenAPI 3.1 description of every endpoint.
- `GET /livez` (process only) and `/readyz` (upstream readiness) split what
  `/healthz` conflated, so a restart policy is not tied to Spotify being reachable.

### Changed

- Accounts moved to **PocketBase**. Users, sessions, saved tracks/albums/artists,
  playlists, history, playback handoff, device presence and avatar uploads are
  PocketBase collections (`pocketbase/pb_migrations/`), reached by the browser
  through the PocketBase SDK. The Rust binary serves catalogue, donations and lyrics admin;
  persistent lyrics files also live in PocketBase. Set `POCKETBASE_URL` and the UI build-time
  `PUBLIC_POCKETBASE_URL` to the PocketBase origin.
- UI build moved from Vite to Astro (static output). Routes are file-based under
  `web/src/pages/`, each page mounts its React screen as an island, and the
  build-time API variable is now `PUBLIC_API_BASE` instead of `VITE_API_BASE`.

### Security

- Exclude environment files, private-key containers, and local `.bak` files from
  Docker build contexts.

### Deprecated

- Remote command queue endpoints now return `410 Gone`; SSE no longer includes
  `commands`. Online account-device selection and revision-checked playback handoff
  remain supported. TWS/Bluetooth/speaker output selection stays client/OS-side.
  Legacy command tables are retained but no longer used.

### Removed

- `/v1/me*` endpoints, Profile UI, CLI `me`, and user credential support due to
  Spotify upstream rate limits. Public catalogue features remain available.

### Added

- Authentication rate limits per IP (30/minute) and normalized login username
  (10/minute), replacing the global ceiling. Optional exact `TRUSTED_PROXY_IPS`
  safely resolves `X-Forwarded-For`; throttled auth responses include `Retry-After`.
- Local favorite artists via `GET`/`PUT`/`DELETE /v1/me/artists`: validated Spotify
  artist snapshots, paginated per-account storage, idempotent saves/removal, and
  metadata updates preserving original added time using existing SQLite collections.
- O(1) `total` history count on `GET /v1/me/history` (and `total_plays` on
  `GET /v1/me/stats`), backed by a maintained `users.history_count` counter with
  automatic backfill migration so clients never scan or paginate all history to
  get the total.
- Account profile & lifecycle: `avatar_url` and `avatar_seed` on `GET`/`PATCH /v1/me`,
  self-hosted MinIO avatar upload/delete (`PUT`/`POST`/`DELETE /v1/me/avatar` with
  AWS SigV4 signing, PNG/JPEG/WebP magic-byte validation up to 2 MiB, and automatic
  old-object cleanup), password rotation (`PATCH /v1/me/password` with optional
  other-session revocation), and password-confirmed account deletion (`DELETE /v1/me`).

- Local favorites (`/v1/me/tracks`), saved albums, history-based top track/artist
  counts, playlist descriptions/cover URLs and atomic range reordering.
- Authenticated account SSE events and device rename/revoke endpoints. Clients
  execute playback; SSE supports reconnect snapshots, not event-log replay.
- YouTube/YouTube Music track snapshots (`source: youtube`, 11-character video ID)
  alongside existing Spotify tracks across playlist, history, favorites, and player.

- Local account display `name`: optional at registration, returned by `GET /v1/me`,
  editable with `PATCH /v1/me`. Existing SQLite accounts migrate safely with username
  as their initial name.

- SQLite-backed Spotifree accounts (Argon2id passwords, hashed bearer sessions),
  private playlists with Spotify metadata snapshots, idempotent listening history,
  device heartbeats, and revision-checked playback handoff state. No Spotify
  credentials/upstream calls; YouTube playback remains client-side.
- Persistent SQLite volumes in Docker Compose and `DATABASE_PATH` configuration.
  API contract: `docs/accounts.md`; client UI/player integration is not included.

- `cargo run -- serve` starts the HTTP server; `cargo run --bin serve` remains supported.
- `VITE_API_BASE`: build-time env var for the UI. Unset keeps requests relative
  (same-origin, used by the all-in-one image and the Vite dev proxy); set it to
  the API URL when the UI is hosted on its own, e.g. Vercel or Cloudflare Pages.
- CORS for separately hosted UIs: origins listed in `ALLOWED_ORIGIN` get
  `Access-Control-Allow-Origin` plus `Vary: Origin`, and `OPTIONS` preflights are
  answered (or refused, for unlisted origins) before routing.
- `Dockerfile.full` keeps the all-in-one image; `Dockerfile` now builds the API
  only and copies nothing from `web/`.
- In-process TTL cache for upstream answers (search 30s, suggest 60s, track 2m,
  credits 1h, recommendations 5m, album/artist/playlist 5m, charts 15m).
- Singleflight: concurrent misses for one cache key share a single upstream call.
- Server-side collection paging — albums through to the end, playlists up to 1000
  items — merged into the normal response.
- Retry on a rotated web-player deployment: a missed persisted hash, `401`, or
  `PersistedQueryNotFound` triggers one rediscovery and one retry.
- `/healthz` now reports `warm`, `hashes`, `token_valid`, `token_expires_in_ms`,
  `cache_entries`, `cache_hits`, `cache_misses`, `uptime_secs`, `cache_bytes`,
  and answers `503` until a build is discovered.
- Graceful shutdown on Ctrl-C / `SIGTERM`, with `stop_grace_period: 15s` in the
  production compose file.
- Cacheable `Cache-Control` per endpoint so browsers and Cloudflare can cache API
  answers, plus a "Behind Cloudflare" cache-rules guide in the README.
- Unknown `/v1/*` paths answer `404 {"error":"unknown API path"}` instead of the
  SPA shell.
- Versioned `/v1` API endpoints:
  - `GET /v1/search/suggest?q=<term>`: search suggestion chips.
  - `GET /v1/track/{id}/credits`: track contributors and sources.
  - `GET /v1/track/{id}/recommendations`: track recommendations.
  - `GET /v1/artist/{id}/discography`: artist discography filtered by release type.
  - `GET /v1/browse`: curated browse categories.
  - `GET /v1/genre/{id}`: genre pages with subgenres, playlists, and releases.
- Client-side lyrics retrieval via `lrc.red` with fallback to `lrclib.net`.
- Donate page: dynamic QRIS through a payment gateway (`qris.blek.my.id`), with
  `POST /v1/donate/qris`, `GET /v1/donate/qris/{id}` polling and a `GET /v1/donate`
  capability probe. The gateway key stays on the server (`QRIS_BASE_URL` /
  `QRIS_API_KEY`); the card hides when it is unset. Saweria stays as a fallback.
- `POST /v1/donate/webhook`: receives `payment.settled` from the gateway, verifies
  the `X-Gateway-Signature` HMAC-SHA256 over `{timestamp}.{body}` (5-minute replay
  window, constant-time compare) and records the bill in memory, so polling
  answers `paid` instantly. Register it in the gateway dashboard.
- "Play on YouTube" direct action on track details.
- Search suggestion chips on the search page.
- `GET /v1/charts/{id|global}` (and `/v1/charts`): ranked chart plus trending
  songs, popular albums and artists. Markets are limited to `id` and `global`;
  `top=daily|alltime` picks the expanded chart and rows are capped at 50. Cached
  for 15 minutes.

### Changed

- QRIS donations now use the gateway's structured `POST /v1/payments` contract
  (`order`, `payment`, invoice number, due date), send required `Client-Id`,
  display its final unique-code amount, and cancel abandoned pending bills.
- `Session` is shared and serves requests concurrently (token and discovery are
  synchronized internally; no global mutex).
- Web-player build is discovered at startup and refreshed every 30 minutes in the
  background; the anonymous token is pre-fetched at boot.
- Bundle downloads and chunk fetches run in parallel.
- Responses are brotli/gzip-compressed.
- Server CSP header updated to allow direct browser lyrics fetches from `https://lrc.red` and `https://lrclib.net`.
- README trimmed to the essentials.
- UI typography is self-hosted Geist (body) and Geist Mono (code), replacing the
  TeX Gyre Heros webfont.
- Documentation page moved to `/docs` with curl/JS/Python tabs.
- Donate page keeps only Saweria, with a simpler responsive layout (QRIS removed).
- A plain primary-colour square favicon (`/favicon.svg`) is served and cached
  immutably.
- Dark theme: near-black background, bone-white text, lime `#ccf05b` accents.
- The primary accent is lime (`#ccf05b`) with dark text on top; `--ring`,
  scrollbars and the favicon follow the same colour.
- Detail pages are more responsive: artist headers use a compact social-media
  layout (cover on left, title on right on mobile), desktop sidebar proportions
  adjusted, and lyrics render at 48px on desktop.
- New `/charts` page: a 50-row chart table with rank movement and play counts,
  Indonesia/Global and Daily/All-time toggles, movers, trending, popular albums
  and artists.

### Removed

- Backend lyrics route (`GET /v1/lyrics/{id}`) removed to eliminate upstream blocking and reduce server load; lyrics are now fetched directly by the browser.
- Raw LRC toggle view in frontend; replaced with clean plain text presentation.
- Rate limiting and the concurrency cap (the reverse proxy / CDN owns that now).
- Podcasts from search results, models, CLI, server filters, and frontend.
- The UI footer.

### Fixed

- Leading empty lines and gap at the top of lyrics display caused by stripped LRC headers.
- Spacing above Artist Pick card on artist detail view (`mt-8`).
- Charts: `monthly` always returned the wrong chart (Spotify publishes no
  monthly chart playlist, so the selector fell through to the first entry) and
  `global` returned the local charts renamed with global artwork. The chart is
  now picked by chart family and market, and the label follows the market asked
  for.
- Entries whose play count was missing reported `plays: 0` from the fallback
  attribute instead of falling back to the per-chart count.
- Large albums and playlists were silently truncated at 50 / 100 items; they are
  now paged and merged.
- `/healthz` reported `ok: true` even when the build was not discovered.

## [0.1.0] - 2026-11-14

Initial commit (863d4fd): anonymous authorization, persisted-query execution, and
typed search over tracks, artists, albums, and playlists, with a Vite + React SPA
served by `src/bin/serve.rs`.
