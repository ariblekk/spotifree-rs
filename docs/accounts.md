# Local accounts API

Spotifree accounts are independent of Spotify accounts. These endpoints read/write
SQLite only: clients submit Spotify track metadata, and play YouTube audio themselves.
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
`PATCH /v1/me` requires `name` and updates only the authenticated account's display
name, never its login username. Existing databases migrate automatically on startup;
old accounts start with their username as display name.

## Endpoints

| Method | Path | Body / result |
|---|---|---|
| GET | `/v1/me` | Local profile: `id`, `username`, `name`, `created_at` |
| PATCH | `/v1/me` | `{ "name": "Ari Haryanto" }` → updated local profile |
| GET | `/v1/me/playlists` | Playlist summaries |
| POST | `/v1/me/playlists` | `{ "name": "Favourites" }` → `id`, `name` |
| GET | `/v1/me/playlists/{id}` | `id`, `name`, paginated `items` with `track`, `added_at` |
| PATCH | `/v1/me/playlists/{id}` | `{ "name": "New name" }` |
| DELETE | `/v1/me/playlists/{id}` | Delete owned playlist and its tracks |
| POST | `/v1/me/playlists/{id}/tracks` | `{ "track": <metadata> }`; upsert by track ID, preserves added time |
| DELETE | `/v1/me/playlists/{id}/tracks/{track_id}` | Remove track |
| GET | `/v1/me/history` | Entries with `event_id`, `track`, `played_at`, newest first |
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
Request bodies are limited to 128 KiB. Metadata is a client-supplied snapshot,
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
the `spotify:track:` URI. Image URLs must use HTTPS; the backend never fetches them.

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

Clients poll `GET /v1/me/player` every ~3–5 seconds while the player is open
(and promptly on tab focus). Authenticated requests heartbeat the current device;
`online` means seen in the last 60 seconds. Poll slower or stop when not using
the player. Player data is a snapshot: the server does not advance position,
resolve YouTube videos, or issue audio commands.

Phone → PC handoff:

1. PC polls with its own session token so it appears online.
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

Errors: `400` invalid input, `401` invalid/expired local session, `404` missing or
not-owned resource, `409` duplicate username or stale playback write, `429` bounded
work/auth ceiling, `500` storage failure. No account call reaches Spotify.
