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
| `/v1/auth/*`, `/v1/me*`                                         | Local account, playlist, favorite track/artist, saved album, history and playback-state storage; [API contract](docs/accounts.md), no Spotify token needed |
| `GET /v1/me/export`                                             | the whole account as one JSON document (profile, playlists, history, saved items, devices, playback), secrets excluded                                     |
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

## Configuration

Catalogue endpoints are public: no application API key or login required.
Protect public deployments at the edge (Cloudflare rate limiting / WAF) or on a
private network. Local Spotifree accounts use SQLite independently of Spotify;
see [accounts, playlists, history, and device state API](docs/accounts.md).
The search UI supports local registration, login, logout, and paginated favorite
tracks (save from search results, remove from the favorites list). Tokens stay in
memory only: reloading or leaving the page requires login again. Playlists and
playback/device synchronization are not yet wired to the UI.

| Variable            | Default               | Effect                                                                                                                                                                                    |
| ------------------- | --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ALLOWED_ORIGIN`    | unset = any           | Comma-separated UI origins allowed to call the API cross-site (also enables CORS + preflight)                                                                                             |
| `BIND`              | `0.0.0.0`             | Listen address; use `127.0.0.1` for local-only                                                                                                                                            |
| `DATABASE_PATH`     | `data/spotifree.db`   | Local account SQLite file; Docker uses `/data/spotifree.db` on a persistent volume                                                                                                        |
| `TRUSTED_PROXY_IPS` | unset = none          | Exact comma-separated reverse proxy IPs allowed to supply `X-Forwarded-For` for auth limits (30/IP/minute, login also 10/username/minute); [proxy setup](docs/accounts.md#authentication) |
| `FRONTEND_DIR`      | `web/dist`            | Directory holding the built frontend (unused when it is not present)                                                                                                                      |
| `QRIS_BASE_URL`     | unset                 | Payment gateway base URL, e.g. `https://qris.blek.my.id`                                                                                                                                  |
| `QRIS_CLIENT_ID`    | unset                 | Gateway Merchant ID (`MCH-...`); required together with `QRIS_API_KEY`                                                                                                                    |
| `QRIS_API_KEY`      | unset                 | Gateway secret (`sk_live_...`). Used server-side for direct API auth and webhook HMAC; never reaches the browser                                                                          |
| `S3_ENDPOINT`       | unset                 | Self-hosted S3-compatible endpoint (e.g. `http://s3:9000` or `https://s3.example.com`) for `/v1/me/avatar` uploads                                                                       |
| `S3_BUCKET`         | unset                 | S3 bucket name for avatars (bucket should allow public read for `avatars/*`)                                                                                                             |
| `S3_ACCESS_KEY`     | unset                 | S3 access key (required with `S3_ENDPOINT`, `S3_BUCKET`, `S3_SECRET_KEY`)                                                                                                                |
| `S3_SECRET_KEY`     | unset                 | S3 secret key (server-side AWS SigV4 signing only)                                                                                                                                       |
| `S3_PUBLIC_URL`     | `{endpoint}/{bucket}` | Public base URL returned in `avatar_url` (e.g. `https://cdn.example.com/spotifree-avatars`)                                                                                               |
| `S3_REGION`         | `us-east-1`           | S3 region for SigV4 signing                                                                                                                                                              |

Every response gets `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy:
no-referrer` and a restrictive CSP; upstream error bodies are never returned.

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
3. Put the accounts/auth/payments bypass rule last. Check for broader rules
   outside this table that could also match these endpoints.
4. After changing the rules, use **Caching → Configuration → Purge Everything**
   if a blanket rule was previously active. This clears cached content across
   the zone and temporarily increases origin traffic.
5. Request `/v1/me` without a token twice through the public hostname. Both
   responses must be `401` with `Cache-Control: private, no-store`, no `Age`
   header, and no `CF-Cache-Status: HIT`, `STALE`, `UPDATING`, or `REVALIDATED`.
   Repeat for `/v1/auth/unknown` (expected `404`). A `DYNAMIC` or `BYPASS` cache
   status is acceptable. If either response is cached, do not expose accounts
   until the remaining cache rule or Worker is fixed.

| Rule                     | Expression                                                                                                                                                                                                                                                                                                                                                                                                                                           | Cache    | Edge TTL                |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- | ----------------------- |
| Static assets            | `starts_with(http.request.uri.path, "/assets/")`                                                                                                                                                                                                                                                                                                                                                                                                     | Eligible | Respect origin (1 year) |
| Public catalogue         | `http.request.method in {"GET" "HEAD"} and (http.request.uri.path in {"/v1/search" "/v1/search/suggest" "/v1/browse"} or starts_with(http.request.uri.path, "/v1/track/") or starts_with(http.request.uri.path, "/v1/album/") or starts_with(http.request.uri.path, "/v1/artist/") or starts_with(http.request.uri.path, "/v1/playlist/") or starts_with(http.request.uri.path, "/v1/genre/") or starts_with(http.request.uri.path, "/v1/charts/"))` | Eligible | Respect origin          |
| Accounts, auth, payments | `http.request.uri.path in {"/v1/me" "/v1/auth" "/v1/donate"} or starts_with(http.request.uri.path, "/v1/me/") or starts_with(http.request.uri.path, "/v1/auth/") or starts_with(http.request.uri.path, "/v1/donate/")`                                                                                                                                                                                                                               | Bypass   | —                       |
| Health                   | `http.request.uri.path in {"/healthz" "/readyz" "/livez"}`                                                                                                                                                                                                                                                                                                                                                                                           | Bypass   | —                       |
| SPA shell                | `http.request.uri.path in {"/" "/detail" "/docs" "/donate"}`                                                                                                                                                                                                                                                                                                                                                                                         | Bypass   | —                       |

Only catalogue responses are public and keyed by full URL. Never add a blanket
cache rule for `/v1/*` or override origin `private` / `no-store` directives.
Account/auth responses (including errors) use `private, no-store`; payment
responses use `no-store`. Remove old blanket rules and purge any previously
cached private responses before exposing accounts. Also enable **Brotli**,
**Tiered Cache**, and **Cache Deception Armor**, and keep the origin port behind
a Tunnel or firewall rule.

## Caveats

- Not an official API. Spotify may change or block it at any time; the bundle
  parsing is inherently fragile.
- Browser user agent over standard rustls TLS; if Spotify fingerprints TLS, a
  BoringSSL client (`wreq`) becomes necessary.
- Use at your own risk with regard to Spotify's terms of service.
