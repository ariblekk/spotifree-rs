# Local accounts API

Spotifree accounts are independent of Spotify accounts. These endpoints read/write
SQLite only: clients submit Spotify or YouTube track metadata, and play YouTube audio themselves.
No Spotify token, audio download, streaming, automatic metadata refresh, or server-side
player is involved. The existing web UI is not yet connected to these endpoints.

## Start and persistence

Run `cargo run -- serve`. `DATABASE_PATH` defaults to `data/spotifree.db`.
SQLite uses WAL and foreign keys. Docker images use `/data/spotifree.db`; both Compose
files mount a named volume there, including with a read-only container filesystem.
Back up with SQLite's online backup command (`sqlite3 data/spotifree.db ".backup backup.db"`),
or stop the server before copying the database. Do not copy a live `.db` alone and
ignore its WAL. Do not share the database over a network filesystem or between replicas.

Use HTTPS in production and restrict `ALLOWED_ORIGIN`. Public signup is enabled;
apply request limits at the trusted reverse proxy. Restrict filesystem permissions
on the database directory; all metadata, history, and password hashes are local
sensitive data. Do not serve the data directory as frontend assets. Authentication
attempts are limited per client IP (30/minute shared across login, signup, password
change, and account deletion); login also allows 10/minute per normalized username,
including unknown usernames and successful attempts. Limits are process-local fixed
60-second windows, reset on restart, with bounded memory and blocking work. A limit
returns `429` with `Retry-After: 60`; limiter capacity exhaustion returns `503`.
Passwords use
Argon2id; random bearer tokens are stored only as SHA-256 digests. Tokens expire
30 days after login. Never put tokens in URLs or logs. All account/auth responses
are `private, no-store`, including errors. Avoid browser localStorage for tokens.

## Production security checklist

- Terminate HTTPS at the reverse proxy; restrict direct backend access and set
  `TRUSTED_PROXY_IPS` only for controlled proxies. `ALLOWED_ORIGIN` is a browser
  restriction, not authentication or a firewall. Add edge limits for signup and uploads.
- Use the production Compose non-root/read-only/capability restrictions. Protect
  `.env` and the database directory with OS permissions; never log bearer tokens.
  `.dockerignore` excludes env files, private-key files, and `.bak` files from builds.
- Use a dedicated MinIO credential restricted to `avatars/*` in the avatar bucket.
  Permit anonymous reads only, never anonymous writes or access to the MinIO console.
  Serve uploads on a separate origin with correct image MIME types and `nosniff`.
- Image validation is currently magic-byte-only. Full decoding, dimension limits,
  and re-encoding remain a separate hardening task; do not claim uploads are sanitized.

## Authentication

By default, limits use the TCP peer IP and ignore forwarded headers. Behind a reverse
proxy, set `TRUSTED_PROXY_IPS` to a comma-separated list of exact proxy IP addresses
(IPv4/IPv6, no CIDR). Only trusted peers may supply `X-Forwarded-For`; the chain is
walked right-to-left until the first untrusted address. Invalid or duplicate headers
fall back to the TCP peer. Configure proxies to overwrite the header or append the
actual peer, and block direct access where appropriate. Never trust public client IPs
or a shared/uncontrolled proxy. Empty/unset means no trusted proxies. Multiple users
behind the same NAT share the IP budget; use edge protection for distributed abuse
or multiple replicas. Wrong password and unknown username return the same `401` body
and both take the Argon2 path. Registration still reports `409` for taken usernames.

```sh
curl -X POST http://localhost:8080/v1/auth/register \
  -H 'Content-Type: application/json' \
  -d '{"username":"alice","password":"a-long-unique-password","device_name":"Phone"}'

curl -X POST http://localhost:8080/v1/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"username":"alice","password":"a-long-unique-password","device_name":"Phone"}'
```

Register accepts an optional `name` (display name) and returns `{id, username, name}`;
if omitted, `name` defaults to the username. Login returns `{token, token_type, expires_at, device_id}`.
Login separately on PC with `device_name: "PC"` to get its own token and device ID.
Each login is a device session (maximum 20 per account). Send
`Authorization: Bearer <token>` on every endpoint below. `POST /v1/auth/logout`
revokes the current token; if it owned playback, playback is paused and ownership cleared.
Passwords are 12–128 bytes; usernames are 3–32 ASCII letters/digits/underscores,
case-insensitive. `device_name` is required and at most 80 bytes.
Display `name` supports Unicode, must be nonblank, at most 100 UTF-8 bytes, and
cannot contain control characters. Leading/trailing whitespace is trimmed.
`PATCH /v1/me` accepts any subset of `name`, `avatar_url` (HTTPS URL up to 2048
bytes, or `null` to clear), and `avatar_seed` (1–100 bytes trimmed, no control
chars, or `null` to clear); at least one field is required. Never changes login
username. Existing databases migrate automatically on startup; old accounts start
with their username as display name and `null` avatar fields.

`PATCH /v1/me/password` verifies `current_password` (Argon2id), updates to
`new_password` (12–128 bytes), and revokes all other device sessions by default
(`revoke_other_sessions: true`, pausing playback if another device owned it).
`DELETE /v1/me` requires `{"password": "<current password>"}` and cascades all
user data plus cleans up any MinIO-uploaded avatar. Both endpoints share the
per-IP 30-attempt/minute authentication budget.

### Avatar uploads (self-hosted MinIO)

Set `MINIO_ENDPOINT`, `MINIO_BUCKET`, `MINIO_ACCESS_KEY`, and `MINIO_SECRET_KEY`
(plus optional `MINIO_PUBLIC_URL` and `MINIO_REGION`, default `us-east-1`).
Configure the MinIO bucket policy for public read on `avatars/*` so browsers can
display `avatar_url` directly. If MinIO env vars are unset, `PUT`/`POST /v1/me/avatar`
returns `503`, while `avatar_url` and `avatar_seed` via `PATCH /v1/me` still work.

```sh
curl -X PUT http://localhost:8080/v1/me/avatar \
  -H 'Authorization: Bearer <local-token>' \
  --data-binary @avatar.png
```

Uploads accept raw PNG, JPEG, or WebP bytes (magic-byte verified, max 2 MiB; SVG
rejected). Uploads retain a storage-work permit during the MinIO request and recheck
the session inside the save transaction; revoked/expired sessions cannot commit an
avatar, and their newly uploaded object is removed best-effort. Signed storage
requests never follow redirects; configure the final MinIO API URL, without URL
credentials, query parameters, or fragments. Image decoding/dimension checks are
not implemented: magic bytes alone do not guarantee a valid image. Replacing, clearing (`DELETE /v1/me/avatar` or changing `avatar_url`
via `PATCH /v1/me`), or deleting the account removes the previous MinIO object.

## Endpoints

| Method | Path | Body / result |
|---|---|---|
| GET | `/v1/me` | Local profile: `id`, `username`, `name`, `avatar_url`, `avatar_seed`, `created_at` |
| PATCH | `/v1/me` | Update any subset of `name`, `avatar_url` (HTTPS URL or `null`), `avatar_seed` (string or `null`) → updated profile |
| DELETE | `/v1/me` | `{ "password": "<current password>" }` → permanently deletes account, sessions, playlists, history, library, and MinIO avatar |
| PATCH | `/v1/me/password` | `{ "current_password": "...", "new_password": "...", "revoke_other_sessions": true }` |
| PUT / POST | `/v1/me/avatar` | Raw PNG/JPEG/WebP image body (up to 2 MiB) → uploads to self-hosted MinIO, updates `avatar_url`, deletes previous MinIO object |
| DELETE | `/v1/me/avatar` | Clears `avatar_url` and deletes managed MinIO object → updated profile |
| GET | `/v1/me/playlists` | Playlist summaries |
| POST | `/v1/me/playlists` | `{ "name": "Favourites" }` → `id`, `name` |
| GET | `/v1/me/playlists/{id}` | `id`, `name`, paginated `items` with `track`, `added_at` |
| PATCH | `/v1/me/playlists/{id}` | `{ "name": "New name" }` |
| DELETE | `/v1/me/playlists/{id}` | Delete owned playlist and its tracks |
| POST | `/v1/me/playlists/{id}/tracks` | `{ "track": <metadata> }`; upsert by track ID, preserves added time |
| DELETE | `/v1/me/playlists/{id}/tracks/{track_id}` | Remove track |
| GET | `/v1/me/history` | Entries (`event_id`, `track`, `played_at`, newest first) plus O(1) `total` count |
| POST | `/v1/me/history` | `{ "event_id": "unique-play-event", "track": <metadata>, "played_at": <Unix seconds> }` |
| DELETE | `/v1/me/history` | Clear caller's history |
| GET | `/v1/me/export` | Whole account as one JSON document: `exported_at`, `profile`, `playlists` (with ordered `tracks`), `history`, `saved`, `devices`, `player`. Password hash, session token digests and the MinIO object key are never included |
| GET | `/v1/me/devices` | Session devices: `id`, `name`, `last_seen`, `online` |
| GET | `/v1/me/player` | `{ device_id, revision, state, updated_at, server_time }` |
| PUT | `/v1/me/player` | `{ "revision": <last revision>, "state": <state> }` |
| PUT | `/v1/me/player/device` | `{ "revision": <last revision>, "device_id": <target device ID> }` |

List endpoints accept `limit=1..100` (default 20) and `offset=0..100000`.
Responses contain `items`, `limit`, `offset`; request another page until fewer
than `limit` items are returned. Timestamps use Unix seconds; playback position
and track duration use milliseconds. History event IDs are client-generated,
1–64 letters/digits/`-`/`_`, unique per listening event. Retrying the same event
is idempotent. Record once per listening event, not on every player tick.
Request bodies are limited to 128 KiB (2 MiB for raw image uploads on `/v1/me/avatar`). Metadata is a client-supplied snapshot,
validated for shape, not verified against Spotify. Treat names as plain text.

Track metadata matches the public search model:

```json
{
  "id": "23NgAzXBCwZdtwBn5hQzD5",
  "name": "Song",
  "artists": ["Artist"],
  "album": "Album",
  "image": "https://i.scdn.co/image/example",
  "duration_ms": 200000
}
```

`album`, `image`, and `duration_ms` can be omitted/null. The backend constructs
the `spotify:track:` URI. `source` defaults to `spotify` (22 alphanumeric characters).
For YouTube/YouTube Music use `source: "youtube"` and the 11-character video ID
(letters/digits/`-`/`_`); URI becomes `youtube:video:<id>`. All track-bearing
endpoints (favorites, playlists, history, player, queue) accept both sources.
Image URLs must use HTTPS; the backend never fetches them.

## Client playback / device handoff contract

Initial state is `{}` with `device_id: null`, revision `0`. A client may claim
unowned playback using `PUT /v1/me/player`. Example body:

```json
{
  "revision": 0,
  "state": {
    "track": {
      "id": "23NgAzXBCwZdtwBn5hQzD5",
      "name": "Song",
      "artists": ["Artist"]
    },
    "youtube_id": "dQw4w9WgXcQ",
    "position_ms": 12000,
    "playing": true,
    "queue": []
  }
}
```

Queue is at most 100 track metadata snapshots; the client resolves each track's
YouTube ID when needed. Only the active device may write full state via
`PUT /v1/me/player`. Each successful write, selection, play/pause, remote edit,
or transfer increments `revision`; stale revisions or non-owner full-state
writes receive `409`. On conflict, fetch fresh state; do not blindly retry an old write.

Clients subscribe to `GET /v1/me/events` (SSE, described below), or fall back to
polling `GET /v1/me/player` every ~3–5 seconds while the player is open
(and promptly on tab focus). Authenticated requests and SSE heartbeats heartbeat the current device;
`online` means seen in the last 60 seconds. An owning device that stops pinging
(app closed, sleep, network loss) is released by the server: `GET /v1/me/player`
returns `device_id: null` with `playing: false` and an incremented `revision`, so
other devices stop mirroring a dead player and may claim playback normally.
Poll slower or stop when not using
the player. Player data is a snapshot: the server does not advance position,
resolve YouTube videos, or execute audio commands.

Phone → PC handoff:

1. PC subscribes to SSE (or polls) with its own session token so it appears online.
2. Phone pauses locally and saves its exact current position via `PUT /v1/me/player`.
3. Use the returned revision to `PUT /v1/me/player/device` with PC's device ID.
4. PC sees ownership and the higher revision, loads/seeks YouTube, then plays if
   `state.playing` is true. It may require a user gesture due to browser autoplay rules.
5. Every client MUST pause immediately when fresh state belongs to another device.
   After network failure, pause rather than assuming continued ownership.

Transfers preserve the saved state/position; the target must be an online session
of the same account. A client may select itself to take over a stale device.
Polling has a handoff delay; this is not sample-accurate or guaranteed gapless
playback. UI/player polling and YouTube integration still need implementing in clients.

### Select a song without switching devices

Use `PUT /v1/me/player/selection` when a phone selects a song for the active PC,
 or vice versa. Authenticate with the selecting device's bearer token. Send the
current `revision` and `device_id` from `GET /v1/me/player`:

```json
{
  "revision": 12,
  "device_id": "active-device-id",
  "track": { "id": "4uLU6hMCjMI75M1A2tKUQC", "name": "Example", "artists": ["Artist"] },
  "queue": []
}
```

`track` uses the same metadata format as a player write; `queue` is required
and accepts up to 100 upcoming tracks. Success returns the updated snapshot:
`device_id` stays unchanged, `revision` increments, and `state` has
`selection: true`, `playing: true`, `position_ms: 0`, and `youtube_id: null`.
The active client handles each new selection revision once, resolves the track,
and plays it. The selecting client does not start local audio.

A stale revision or changed active device returns `409`; an offline target is
rejected. Refresh the snapshot instead of taking over automatically. Use
`PUT /v1/me/player/device` only when the user explicitly switches output.

### Remote queue and radio

`PUT /v1/me/player/remote` changes the active device's playback without moving
ownership. Send the current `revision` and `device_id` plus any of:

```json
{
  "revision": 12,
  "device_id": "active-device-id",
  "queue": [ { "id": "next-track-id", "name": "Next", "artists": ["Artist"] } ],
  "radio_seed": { "id": "seed-track-id", "name": "Seed", "artists": ["Artist"] }
}
```

- `queue` replaces the upcoming queue (up to 100 snapshots) without touching the current track.
- `radio_seed` restarts the active player in radio mode from that seed with an empty queue.

At least one field is required. Success keeps `device_id`, increments `revision`,
and sets the matching flag in `state` (`remote_queue`, `remote_radio`). The
active client applies each flagged change once and then saves its real state
with `PUT /v1/me/player`, which clears the flags and persists
`radio_enabled`/`radio_seed`. Stale revisions or a changed active device return
`409`; an offline target is rejected.

## Favorites, saved albums, favorite artists, statistics

| Method | Path | Body / result |
|---|---|---|
| GET | `/v1/me/tracks` | Paginated `{track, added_at}` favorites |
| PUT | `/v1/me/tracks` | `{ "track": <metadata> }`, upsert, preserves original added time |
| DELETE | `/v1/me/tracks` | `{ "id": "<track-id>" }` |
| GET | `/v1/me/albums` | Paginated `{album, added_at}` saved albums |
| PUT | `/v1/me/albums` | `{ "album": {"id":"<22-character Spotify ID>","name":"Album","artists":["Artist"],"image":null} }` |
| DELETE | `/v1/me/albums` | `{ "id": "<album-id>" }` |
| GET | `/v1/me/artists` | Paginated `{artist, added_at}` favorite artists, newest saved first |
| PUT | `/v1/me/artists` | `{ "artist": {"id":"<22-character Spotify ID>","name":"Artist","image":null} }` → `{"ok":true}` |
| DELETE | `/v1/me/artists` | `{ "id": "<artist-id>" }` → `{"ok":true}`, idempotent |
| GET | `/v1/me/stats` | `{total_plays, top_tracks: [{track, play_count, last_played}], top_artists: [{name, play_count}], limit, offset}` |

Favorite artists are local snapshots, not Spotify follows. IDs must be 22 ASCII
alphanumeric characters; name is nonblank, at most 300 UTF-8 bytes with no control
characters. Optional `image` is HTTPS (max 2048 bytes) or null. The backend adds
`uri: "spotify:artist:<id>"` and never calls Spotify for these operations. Repeated
PUT updates metadata without duplicating or changing `added_at`. GET accepts the
usual limit/offset parameters. Collections are private per account, persist in
SQLite, and cascade on account deletion. No schema migration is needed.

All lists/statistics use the same limit/offset pagination. Stats count unique history
events across all devices, not playback seconds. Artist counts use exact artist names
(snapshot artists are strings, not canonical artist IDs), count each credited artist
once per event, and do not merge Spotify/YouTube track IDs. Clearing history clears
stats. These are local collections, not Spotify account mutations.

## Playlist metadata and ordering

Create/PATCH a playlist with optional `description` (0–2000 bytes, no controls) and
`image` (HTTPS URL up to 2048 bytes, or null to clear). This stores a cover URL,
not an uploaded file. GET list/detail responses include both. Name is required
on create, optional on PATCH; at least one metadata field must be supplied on PATCH.
Tracks append at the end; upserts preserve order. Detail items include `position`.
Existing playlists migrate automatically, preserving their prior added-time/ID order.

`PUT /v1/me/playlists/{id}/tracks/reorder`:

```json
{"range_start":0,"range_length":1,"insert_before":3}
```

Indices are zero-based; `insert_before` refers to the original list (length means
append). The example moves the first track after the original third track.
`range_length` defaults to 1. Moving within the selected range is a no-op. All
positions are updated atomically. Concurrent reorder requests are serialized;
last committed request wins. No duplicate track IDs in a playlist.

## Device management

- `PATCH /v1/me/devices/{id}` with `{"name":"My PC"}` (1–80 bytes).
- `DELETE /v1/me/devices/{id}` revokes that local session, including its bearer
  token and streams. If it owned playback, pause state and
  clear ownership. You may revoke your own session. Only owned devices are accessible.

## SSE push events

`GET /v1/me/events` requires the same Authorization header. Use `fetch` streaming
in a browser: native `EventSource` cannot supply bearer headers. Never use a token
query parameter. Configure reverse proxies to disable buffering/compression for
`text/event-stream`, and permit long-lived connections.

```sh
curl -N http://localhost:8080/v1/me/events -H 'Authorization: Bearer <local-token>'
```

Events: `sync` on connection/reconnection or server queue overflow; `change` after
successful account mutations; `heartbeat` every 15 seconds; `revoked` then close
on invalid/expired session; `retry` then close on storage pressure. Data is
`{user_id, player: <snapshot>}`. Changes are
invalidation signals: refetch the relevant library/device/profile endpoints.
Messages are isolated per user, not a global activity feed. Keepalive comments
are sent every 10 seconds. Revocation is checked on each event/heartbeat.
Reconnect with bounded backoff; always accept the initial full snapshot and refetch
collections. There is no Last-Event-ID replay; SQLite state is authoritative.
Maximum 256 simultaneous streams per process.

## Playback destination and local audio output

Use `GET /v1/me/devices` to list account devices and `PUT /v1/me/player/device`
to select an online playback destination. The selected client resumes the stored
track/position; the previous owner must stop audio on ownership change. Transfer
does not continuously advance the stored position: the active client must save it
before handoff. If another device initiates transfer, it uses the last saved snapshot.

TWS, Bluetooth speakers, and the phone speaker are local OS audio outputs, not
account sessions. Discover/select them with the client's platform audio routing
facilities (browser support varies). No backend endpoint is needed for Bluetooth.

Remote command queues are retired: authenticated `GET`/`POST /v1/me/player/commands`
and `DELETE /v1/me/player/commands/{id}` return `410 Gone`. Stop sending/polling or
acknowledging commands; SSE data no longer contains `commands`. Legacy queue tables
are retained but unused. To pause or resume the current song without transferring
ownership, send `PUT /v1/me/player/playing` with `{ "revision": 12, "device_id": "active-device-id", "playing": false }` (`true` to resume). The same target and revision checks as selection apply. The active client applies the new snapshot (`state.transport: true`) and saves its actual state via `PUT /v1/me/player`.

Optional player snapshot fields `volume` (0–1), `shuffle` (boolean), `repeat`
(`off`, `track`, `context`) default to 1, false, `off` when omitted. Clients must send these on subsequent writes
to preserve nondefault settings. UI/player integration is still client work.

Errors: `400` invalid input, `401` invalid/expired local session, `404` missing or
not-owned resource, `409` duplicate username or stale playback write, `410` retired remote commands, `429` bounded
work/auth ceiling, `500` storage failure. No account call reaches Spotify.
