# spotifree-rs

Unofficial Spotify client in Rust. No API key, developer account, or premium —
it talks to the same backend the Spotify web player uses.

Independent implementation of the observed protocol, inspired by
[spotipyFree](https://github.com/TzurSoffer/spotipyFree) (MIT) /
[SpotAPI](https://github.com/Aran404/SpotAPI) (GPL-3.0), not a port of their code.

## How it works

1. Read the `appServerConfig` payload from `open.spotify.com` for the current
   `clientVersion` and bundle hashes.
2. Download the `web-player` bundle (and route chunks) and extract the **TOTP
   secret** and the **persisted GraphQL query hashes**.
3. Generate the TOTP, get an anonymous token, and run persisted GraphQL
   operations against `api-partner.spotify.com/pathfinder/v2/query`.

Hashes and the TOTP secret rotate with every deployment, so everything is
discovered at runtime.

## Usage

```bash
cargo run -- search "Blinding Lights" --limit 3
cargo run -- search lofi --limit 5 --json
cargo run -- token
cargo run -- query searchDesktop '{"searchTerm":"lofi","offset":0,"limit":5}'
```

## Library

```rust
use spotifree_rs::Session;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = Session::new().await?;
    let results = session.search("lofi", 5).await?;

    for track in &results.tracks {
        println!("{} — {}", track.name, track.artists.join(", "));
    }

    Ok(())
}
```

`Session::query(operation, variables)` runs any discovered operation and returns
its raw `data`, so unmodelled operations are still reachable.

## Web UI and API

The frontend is an Astro app in `web/` (React islands under `src/screens`),
served by `src/bin/serve.rs` from `web/dist`.

```bash
cd web && npm install && npm run build   # -> web/dist
cargo run -- serve                    # http://localhost:8080
curl "http://localhost:8080/v1/search?q=lofi&limit=5"
```

For UI work, run the Rust server and Astro side by side (Astro proxies to
`BACKEND_ORIGIN`, default `http://127.0.0.1:8080`):

```bash
cargo run -- serve        # terminal 1
cd web && npm run dev        # terminal 2 -> http://localhost:4321
```

When serving the UI from Rust, deploy the whole `web/dist` (including the generated
`csp-hashes.json`) and restart the server after each UI build so its CSP matches the new assets.
`/openapi.json` is embedded in the API binary and does not require a UI build.

With Docker: `docker compose up -d --build` (http://localhost:8080).

### PostgreSQL storage

Set backend-only `DATABASE_URL` for accounts, device sessions, avatars, lyrics
and drafts. Existing auth/account API contracts stay unchanged. PostgreSQL is the
only persistent storage; without it, account and dashboard writes return 503.
SQL migrations run at startup; `cargo run --bin migrate` initializes schema offline.
See [PostgreSQL setup and checks](postgres/README.md).

### Hosting the UI separately

`Dockerfile` builds the API only; `Dockerfile.full` bundles the UI too. To host
the UI elsewhere (Vercel, Cloudflare Pages):

```bash
cd web
PUBLIC_API_BASE=https://api.example.com npm run build   # -> web/dist
```

Then set `ALLOWED_ORIGIN=https://ui.example.com` on the container. Listed origins
get CORS headers (with `Vary: Origin`) and `OPTIONS` preflights are answered.
With `PUBLIC_API_BASE` unset the UI calls relative URLs, which is what the
all-in-one image and the Astro dev proxy both need.

For Vercel, set **Root Directory** to `web`. Its `vercel.json` proxies
`/admin/api/*` to `https://blexsy.blek.my.id` so private session cookies stay
same-origin. Change that destination for another Rust deployment. Redeploy after
changing rewrites; `PUBLIC_API_BASE` and `BACKEND_ORIGIN` do not configure this
production proxy. A session check should return JSON `401` before login, not
Vercel HTML `404`. Never place backend credentials in Vercel's public variables.

| Endpoint                                                        | Returns                                                                                                                                                    |
| --------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /v1/search?q=<term>&limit=<1-100>&offset=<n>&type=<kinds>` | `SearchResults` JSON                                                                                                                                       |
| `GET /v1/search/suggest?q=<term>`                               | search suggestion chips JSON                                                                                                                               |
| `GET /v1/track/{id}`                                            | pathfinder `trackUnion` JSON                                                                                                                               |
| `GET /v1/track/{id}/credits`                                    | contributors and sources JSON                                                                                                                              |
| `GET /v1/track/{id}/lyrics`                                     | `{ isrc, lyrics }` — `kind` (`plain`/`synced`/`instrumental`), `plain` and/or `synced` LRC; `null` on a miss                                               |
| `GET /v1/track/{id}/recommendations`                            | recommended tracks JSON                                                                                                                                    |
| `GET /v1/album/{id}`                                            | pathfinder `albumUnion` JSON (full track list)                                                                                                             |
| `GET /v1/artist/{id}`                                           | pathfinder `artistUnion` JSON (profile + discography)                                                                                                      |
| `GET /v1/artist/{id}/discography`                               | artist releases (all, album, single, compilation)                                                                                                          |
| `GET /v1/playlist/{id}`                                         | pathfinder `playlistV2` JSON (items, up to 1000)                                                                                                           |
| `GET /v1/browse`                                                | browse / explore categories list (`id`, `title`, `color`, `image_url`)                                                                                     |
| `GET /v1/genre/{id}`                                            | curated genre page with sections (`playlists`, `releases`, subgenres)                                                                                      |
| `GET /v1/charts/{id\|global}?top=<daily\|alltime>`              | 50 ranked rows + `trending` / `popular_albums` / `popular_artists`                                                                                         |
| `GET /v1/donate`                                                | `{ qris, amounts, max }` — whether QRIS is configured, plus presets                                                                                        |
| `POST /v1/donate/qris` `{"amount":25000}`                       | dynamic QRIS bill: `qris_id`, final `amount` including unique code, `qris_code`, `expires_at`                                                              |
| `GET /v1/donate/qris/{id}`                                      | `{ paid, status }` for polling a bill                                                                                                                      |
| `POST /v1/donate/qris/{id}/cancel`                              | cancel a pending bill and release its unique amount slot                                                                                                   |
| `POST /v1/donate/webhook`                                       | gateway callback (`payment.settled`), HMAC-SHA256 verified                                                                                                 |
| `GET /healthz`, `/readyz`                                       | `warm`, `hashes`, `token_valid`, `uptime_secs`, `cache_bytes`, cache counters; `503` until warm                                                            |
| `GET /livez`                                                    | `200` whenever the process answers; use it for restart policies                                                                                            |
| `GET /openapi.json`                                             | OpenAPI 3.1 description of every endpoint                                                                                                                  |
| `GET /`, `/docs`, `/charts`, `/donate`, `/detail?...`           | SPA pages                                                                                                                                                  |

`type` accepts `track,artist,album,playlist` and filters sections server-side.
Detail endpoints return Spotify's object as-is. Failed upstream calls answer
`502`, bad params `400`, unknown `/v1/*` paths `404` — all as `{"error": "..."}`.

## Lyrics by metadata

YouTube radio and other clients can request lyrics without a Spotify ID:

```sh
curl --get "http://localhost:8080/v1/lyrics" \
  --data-urlencode "title=Halo" \
  --data-urlencode "artist=Beyoncé" \
  --data-urlencode "duration_secs=262"
```

`title` and `artist` are required; `album`, `duration_secs` (whole seconds,
1–86400) and `isrc` (12 characters, no separators) are optional. Text is trimmed,
nonempty, at most 256 UTF-8 bytes per field, with no control characters. Invalid,
duplicate or unknown query fields return JSON 400. Use song/artist metadata, not
video IDs or channel names. No login, Spotify lookup or database lookup required.

Response stays `{ "isrc": null, "lyrics": ... }`; `isrc` echoes normalized input
when supplied. Providers return synced lyrics only; a miss or provider outage is
200 with `lyrics: null`. Results are cached internally for 6 hours; HTTP responses
use `private, no-store`. This endpoint does not search published uploads by title;
use `GET /v1/track/{id}/lyrics` for Spotify IDs and their published fallback.
See `/docs` and `/openapi.json` for query rules and client examples.

## Endpoint policy

Canonical routes are `GET /v1/track/{id}/recommendations`,
`PATCH /v1/me/password`, and `PUT /v1/me/avatar`. The removed `/related` route
returns JSON 404; POST password/avatar aliases are no longer supported (405 for
authenticated requests). Update clients to use the canonical routes.
`/healthz` and `/readyz` are supported readiness aliases;
`/livez` is process liveness. Readiness also probes configured PostgreSQL with a
2-second timeout. Use `/livez` for restart checks, `/readyz` for routing traffic.
Error responses and all health probes use `Cache-Control: no-store`.

## Configuration

Catalogue endpoints are public: no application API key or login required.
Protect public deployments at the edge (Cloudflare rate limiting / WAF) or on a
private network. Accounts, saved tracks/albums/artists, playlists, history,
device sessions and avatars live in **PostgreSQL**, accessed only through the
Rust backend. Clients use one API base and opaque bearer sessions at `/v1/auth/*`
and `/v1/me/*`; they never connect to the database directly.
Account/profile UI is not mounted in this web app; those endpoints remain available to clients.
Remote playback is removed. `/v1/me/player` and all its subpaths remain as
`410 Gone` responses with `code: "remote_playback_deprecated"` and `retryable: false`.
Clients must stop remote polling/retries and use local playback. Account/library
SSE remains supported without playback state. Legacy playback records are retained
but never read or changed; no database cleanup migration is required.

| Variable             | Default             | Effect                                                                                                       |
| -------------------- | ------------------- | ------------------------------------------------------------------------------------------------------------ |
| `ALLOWED_ORIGIN`     | unset = any         | Comma-separated UI origins allowed to call the API cross-site (also enables CORS + preflight)                  |
| `BIND`               | `0.0.0.0`           | Listen address; use `127.0.0.1` for local-only                                                                |
| `DATABASE_URL`       | unset               | Backend-only PostgreSQL connection URL; enables accounts and persistent lyrics |
| `FRONTEND_DIR`       | `web/dist`          | Directory holding the built frontend (unused when it is not present)                                          |
| `QRIS_BASE_URL`      | unset               | Payment gateway base URL, e.g. `https://qris.blek.my.id`                                                       |
| `QRIS_CLIENT_ID`     | unset               | Gateway Merchant ID (`MCH-...`); required together with `QRIS_API_KEY`                                         |
| `QRIS_API_KEY`       | unset               | Gateway secret (`sk_live_...`). Used server-side for direct API auth and webhook HMAC; never reaches the browser |

Every response gets `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy:
no-referrer` and a restrictive CSP; upstream error bodies are never returned.

## Lyrics dashboard (PostgreSQL storage)

Open `/admin` on the frontend. Public pages still have no user login/register panel.
Set `ADMIN_EMAIL` and a unique `ADMIN_PASSWORD` (16–256 bytes) in the backend environment;
both blank disables admin login. These credentials are separate from account passwords.
Never use a `PUBLIC_` prefix for secrets. Rust reads process environment, not `.env`
automatically; Docker Compose loads the root `.env` and passes these variables.

Search and select a Spotifree track, then upload UTF-8 `.lrc` (timestamped) or `.txt`
files up to 256 KiB. The dashboard supports preview/edit, replace confirmation, listing
(first 1000), and deletion. Uploads take priority at `GET /v1/track/{id}/lyrics`, returning
`source: "blexsy"`; absent uploads query BiniLyrics, lrc.red, BetterLyrics and
LyricsPlus concurrently (word-sync first, then line-sync, ties in that order),
with LRCLIB as the final fallback. Unsynced provider results are discarded;
no synced match returns `lyrics: null`. Published lyrics stay unchanged.
Word timings use enhanced LRC in `synced`.
Lyrics responses use
`private, no-store`. Remove Cloudflare cache overrides for lyrics and purge old responses.

Set backend `DATABASE_URL`; credentials never reach `web/.env` or the browser.
Published lyrics and private drafts are separate PostgreSQL tables. Draft save
never publishes. Authenticated storage failures return `error` and `code` fields:
missing configuration (503), database failure (500), or invalid stored lyrics (500).
A configured but broken stored file returns an error, not a silent provider fallback.
Without `DATABASE_URL`, uploads are disabled and public providers still work.
Back up PostgreSQL with `pg_dump`; avatars, lyrics and drafts are included.

Admin sessions use HttpOnly, SameSite=Strict cookies, CSRF tokens and an 8-hour expiry;
restarting the backend or changing credentials invalidates sessions. Login is limited to
10 attempts/minute globally per process; use edge rate limits as well. HTTPS is required
with default `ADMIN_COOKIE_SECURE=true`. For local HTTP development only, set it to
`false`, restart the backend, and access `/admin` through Astro's `/admin/api` proxy.
If the frontend is hosted separately, route `/admin/api/*` to the backend on the frontend's
origin (cookies are intentionally same-origin); do not point admin calls at `PUBLIC_API_BASE`.

Lyrics are managed only through `/admin`; user accounts cannot upload or review lyrics.
The contributor dashboard and submission endpoints are removed.

## Performance

- In-process TTL cache (search 30s, track 2m, album/artist/playlist 5m, charts
  15m, lyrics 6h); concurrent misses for the same key share one upstream call.
- Collections are paged server-side (albums to the end, playlists up to 1000), so
  a large album is not cut off.
- Build discovered at startup and refreshed every 30 min; responses
  brotli/gzip-compressed; session serves requests concurrently.
- On a rotated deployment the session rediscovers once and retries, instead of
  serving a window of `502`s.

## Behind Cloudflare

The origin sends cacheable headers. Configure **Caching → Cache Rules** with
an explicit public catalogue allowlist, never all of `/v1/*`. The rules below
are mutually exclusive; keep the private bypass rule last so it wins over any
other matching Cache Rules.

For an existing deployment:

1. Disable or delete blanket `/v1/*` cache rules, including legacy Page Rules
   and any Worker cache logic that caches private responses.
2. Add the rules below. For eligible responses, respect origin Cache-Control;
   do not set an Edge TTL that ignores `private` or `no-store`. Keep query
   strings in the cache key so searches and pagination cannot share answers.
3. Put the payments bypass rule last. Check for broader rules outside this
   table that could also match these endpoints.
4. After changing the rules, use **Caching → Configuration → Purge Everything**
   if a blanket rule was previously active. This clears cached content across
   the zone and temporarily increases origin traffic.
5. Request `/v1/donate` twice through the public hostname. Both responses must
   carry `Cache-Control: no-store`, no `Age` header, and no `CF-Cache-Status:
   HIT`, `STALE`, `UPDATING`, or `REVALIDATED`. A `DYNAMIC` or `BYPASS` cache
   status is acceptable. Keep account and dashboard responses out of shared caches too.

| Rule             | Expression                                                                                                                                                                                                                                                                                                                                                                                                                                           | Cache    | Edge TTL                |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- | ----------------------- |
| Static assets    | `starts_with(http.request.uri.path, "/assets/")`                                                                                                                                                                                                                                                                                                                                                                                                     | Eligible | Respect origin (1 year) |
| Public catalogue | `http.request.method in {"GET" "HEAD"} and (http.request.uri.path in {"/v1/search" "/v1/search/suggest" "/v1/browse"} or starts_with(http.request.uri.path, "/v1/track/") or starts_with(http.request.uri.path, "/v1/album/") or starts_with(http.request.uri.path, "/v1/artist/") or starts_with(http.request.uri.path, "/v1/playlist/") or starts_with(http.request.uri.path, "/v1/genre/") or starts_with(http.request.uri.path, "/v1/charts/"))` | Eligible | Respect origin          |
| Payments         | `http.request.uri.path in {"/v1/donate"} or starts_with(http.request.uri.path, "/v1/donate/")`                                                                                                                                                                                                                                                                                                                                                       | Bypass   | —                       |
| Health           | `http.request.uri.path in {"/healthz" "/readyz" "/livez"}`                                                                                                                                                                                                                                                                                                                                                                                           | Bypass   | —                       |
| SPA shell        | `http.request.uri.path in {"/" "/detail" "/docs" "/donate"}`                                                                                                                                                                                                                                                                                                                                                                                         | Bypass   | —                       |

Only catalogue responses are public and keyed by full URL. Never add a blanket
cache rule for `/v1/*` or override origin `private` / `no-store` directives.
Payment responses use `no-store`. Remove old blanket rules and purge any
previously cached private responses. Also enable **Brotli**, **Tiered Cache**,
and **Cache Deception Armor**, and keep the origin port behind a Tunnel or
firewall rule.

## Caveats

- Not an official API. Spotify may change or block it at any time; the bundle
  parsing is inherently fragile.
- Browser user agent over standard rustls TLS; if Spotify fingerprints TLS, a
  BoringSSL client (`wreq`) becomes necessary.
- Use at your own risk with regard to Spotify's terms of service.
