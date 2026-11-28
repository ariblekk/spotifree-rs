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
sensitive data. Do not serve the data directory as frontend assets. There is also a process-wide
30-attempt/minute login/signup ceiling and bounded blocking work. Passwords use
Argon2id; random bearer tokens are stored only as SHA-256 digests. Tokens expire
30 days after login. Never put tokens in URLs or logs. All account/auth responses
are `private, no-store`, including errors. Avoid browser localStorage for tokens.

## Authentication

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
login/signup 30-attempt/minute ceiling.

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
rejected). Replacing, clearing (`DELETE /v1/me/avatar` or changing `avatar_url`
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
YouTube ID when needed. Only the active device may update state. Each successful
write/transfer increments `revision`; stale revisions or non-owner state writes
receive `409`. On conflict, fetch fresh state; do not blindly retry an old write.

Clients subscribe to `GET /v1/me/events` (SSE, described below), or fall back to
polling `GET /v1/me/player` every ~3–5 seconds while the player is open
(and promptly on tab focus). Authenticated requests and SSE heartbeats heartbeat the current device;
`online` means seen in the last 60 seconds. Poll slower or stop when not using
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

## Favorites, saved albums, statistics

| Method | Path | Body / result |
|---|---|---|
| GET | `/v1/me/tracks` | Paginated `{track, added_at}` favorites |
| PUT | `/v1/me/tracks` | `{ "track": <metadata> }`, upsert, preserves original added time |
| DELETE | `/v1/me/tracks` | `{ "id": "<track-id>" }` |
| GET | `/v1/me/albums` | Paginated `{album, added_at}` saved albums |
| PUT | `/v1/me/albums` | `{ "album": {"id":"<22-character Spotify ID>","name":"Album","artists":["Artist"],"image":null} }` |
| DELETE | `/v1/me/albums` | `{ "id": "<album-id>" }` |
| GET | `/v1/me/stats` | `{total_plays, top_tracks: [{track, play_count, last_played}], top_artists: [{name, play_count}], limit, offset}` |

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
  token, pending commands, and streams. If it owned playback, pause state and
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
`{user_id, player: <snapshot>, commands: [<pending command>...]}`. Changes are
invalidation signals: refetch the relevant library/device/profile endpoints.
Messages are isolated per user, not a global activity feed. Keepalive comments
are sent every 10 seconds. Revocation is checked on each event/heartbeat.
Reconnect with bounded backoff; always accept the initial full snapshot and refetch
collections. There is no Last-Event-ID replay; SQLite state and unacknowledged
commands are authoritative. Maximum 256 simultaneous streams per process.

## Remote commands (client executes audio)

`POST /v1/me/player/commands` from any device of the same account:

```json
{"revision":1,"type":"next"}
```

Supported `type` / `value`:

| Type | Value |
|---|---|
| `play`, `pause`, `next`, `previous` | No value needed |
| `seek` | Milliseconds, 0–86400000 |
| `volume` | Number, 0–1 |
| `shuffle` | Boolean |
| `repeat` | `"off"`, `"track"`, `"context"` |

Requires the latest playback revision and an online active device. Returns
`{id, device_id, revision}`; enqueueing does not change playback revision/state.
Commands expire after 60 seconds, with at most 50 pending per account. Handoff
clears queued commands. No automatic POST retries: a retry creates a new command.
The target receives commands via SSE or `GET /v1/me/player/commands` (paginated,
FIFO, only commands addressed to the requesting device and current owner).
Each command is `{id, command:{type,value}, revision, created_at}`.

Client processes commands serially, deduplicates IDs, and verifies current ownership
before execution. `revision` is the enqueue-time state, not a mandatory exact-match
on every subsequent command (a batch can share a revision). Publish actual resulting
state with the latest revision via `PUT /v1/me/player`, then acknowledge via
`DELETE /v1/me/player/commands/{id}` using the target device's token. Only the target
can ack. On a state conflict, refetch and stop if ownership changed. Commands can be
redelivered until acknowledged: this is at-least-once delivery, not exactly-once
execution; clients should persist processed IDs to avoid duplicate next/previous
on reconnect/crash. The backend cannot guarantee audio effects across a client crash.

Optional player snapshot fields `volume`, `shuffle`, `repeat` use the same values
(defaults 1, false, `off` when omitted). Clients must send these on subsequent writes
to preserve nondefault settings. UI/player integration is still client work.

Errors: `400` invalid input, `401` invalid/expired local session, `404` missing or
not-owned resource, `409` duplicate username or stale playback write, `429` bounded
work/auth ceiling, `500` storage failure. No account call reaches Spotify.
