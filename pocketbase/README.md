# Spotifree PocketBase schema

PocketBase runs separately from the Rust app. Requires PocketBase **0.40.6 or newer**; schema tested with 0.40.6.

| Collection | Purpose |
| --- | --- |
| `users` | Username/password auth, display name, protected avatar (PNG/JPEG/WebP, 2 MiB) |
| `saved_tracks` | Saved track snapshots; unique `(user, item_id)` |
| `saved_albums` | Saved album snapshots; unique `(user, item_id)` |
| `saved_artists` | Saved artist snapshots; unique `(user, item_id)` |
| `playlists` | Private playlist name, description, cover URL |
| `playlist_tracks` | Track snapshots and integer position; playlist must belong to the same user |
| `history` | Track snapshot, event ID, played time; unique `(user, event_id)` |
| `devices` | Device ID, name, last heartbeat; derive presence from `last_seen` |
| `playback` | One playback state/revision per user, related active device |
| `commands` | Target device, command kind/payload, pending/done state |
| `lyrics` | Public lyrics files, unique Spotify `track_id`; superuser-only uploads/writes |
| `lyrics_drafts` | Private lyrics drafts, unique `track_id`; superuser-only reads/writes |

Account collection REST rules and direct users auth are locked. Frontend calls Rust only;
Rust authenticates to the private `/api/blexsy/v1/*` hook using backend superuser credentials.
Hooks validate revocable per-device bearer sessions, ownership, inputs and playback revisions
inside PocketBase transactions. Deleting a user cascades to account records. Protected avatar
bytes pass through `/v1/me/avatar`, never a PocketBase URL/token in the browser.

## Upgrade existing accounts to the backend gateway

Back up PocketBase. Keep existing accounts/passwords/files; do not re-import the base schema.

1. Copy **only** `pb_migrations/1765800000_account_gateway.js` to the deployment's migration directory if the base account schema was already imported manually. Do not copy/re-run `1765700000_spotifree.js` over populated users.
2. Copy both `pb_hooks/account.pb.js` and `pb_hooks/account.js` into the deployment's hooks directory.
3. Run `pocketbase migrate up` using the deployment's existing data/migration directories, then restart PocketBase with that hooks directory. Migration adds private `account_sessions`/`account_attempts` and optional profile fields; locks direct account REST/auth without deleting records. Fresh installs use all migrations.
4. Set Rust `POCKETBASE_URL`, `POCKETBASE_SUPERUSER_EMAIL`, `POCKETBASE_SUPERUSER_PASSWORD`; rebuild/restart Rust and web. Remote PocketBase requires HTTPS. Keep PocketBase behind network access controls so only Rust/admin can reach it.

Web no longer needs `PUBLIC_POCKETBASE_URL` or SDK. Existing users log in again; old PocketBase
JWTs and deleted SQLite sessions are not gateway sessions. Account IDs/passwords in PocketBase
remain unchanged. Former SQLite account data requires separate migration; nothing deletes it.

Legacy account paths cover profile/name, raw avatar PUT/POST/DELETE, password PATCH/POST,
account deletion, saved tracks/albums/artists, playlists/order, history/stats/export,
devices and revision-based player selection/transport/remote/handoff. Retired command queue
keeps `410 Gone`. `/v1/me/events` emits an authenticated `sync` snapshot and closes with
`retry: 3000`; reconnect after that interval or poll player. No long-lived change stream/replay.
Avatar checks use magic bytes and PocketBase MIME/size validation, not decode/re-encode.
Clients manage gateway bearer tokens; account/profile UI is not mounted in this web app.
Admin cookie/CSRF remains separate.

Runnable end-to-end gateway check (disposable local server, never production):

```sh
python pocketbase/check_accounts.py /path/to/pocketbase
```

## Apply to the separate PocketBase deployment

Back up PocketBase first. This setup requires an empty `users` collection; it does not migrate existing accounts or passwords. Do not apply it over an existing application schema.

Choose one method, not both:

### Migration (preferred)

For a fresh setup, copy all files in `pb_migrations/` into the PocketBase deployment's migration directory, then run there:

```sh
./pocketbase migrate up --dir=/path/to/pb_data --migrationsDir=/path/to/pb_migrations
```

Alternatively, PocketBase applies pending migrations at startup when automigrate is enabled. Also install `pb_hooks/`. Account clients use gateway bearer sessions; Rust needs backend-only superuser credentials for accounts and lyrics. Repeated starts skip the applied migration. Automatic rollback is disabled to prevent accidental data deletion.

### Dashboard import

Log into the separate PocketBase dashboard as superuser. Open **Settings > Import collections**, select `collections.json`, review changes, and import. Keep **Delete missing collections disabled**. Import config updates the default empty `users` auth collection and creates eleven base collections; do not import into populated collections.

The JSON contains schema only, not credentials or auth signing secrets. Dashboard import does not record the JS migration as applied; do not subsequently install that migration on the same database.

## Add lyrics to an existing deployment

Back up PocketBase. Apply **only** the lyrics migrations you need
(`pb_migrations/1765700100_lyrics.js`, plus `1765700300_lyrics_drafts.js` for draft
support) if the account schema is already installed (including via dashboard import).
Alternatively import the matching collection from `collections.json` with **Delete
missing collections disabled**. Do not re-import the full account schema over
populated users. Choose migration or JSON import, not both.

Set backend `POCKETBASE_URL`, `POCKETBASE_SUPERUSER_EMAIL`, and
`POCKETBASE_SUPERUSER_PASSWORD`. `/admin` login still uses separate `ADMIN_EMAIL` /
`ADMIN_PASSWORD`; PocketBase credentials never reach browsers. Public list/view and file
reads are intentional for published lyrics; create/update/delete rules stay locked.
Files live in PocketBase's `pb_data/storage`, or its S3 storage configured under
**Settings > Files storage**. No separate bucket setup is needed for default local storage.
Old backend lyric files remain untouched; re-upload them through `/admin`.

## Update lyrics collections directly

Back up PocketBase before changing schemas. From the repository root:

```sh
python pocketbase/update_collections.py
```

Uses `POCKETBASE_URL`, `POCKETBASE_SUPERUSER_EMAIL`, and
`POCKETBASE_SUPERUSER_PASSWORD` from the repository `.env`; environment variables
have priority. For another file:

```sh
python pocketbase/update_collections.py --env-file .env.production
```

Creates or updates **only** `lyrics` and `lyrics_drafts` through the running
PocketBase API. Preserves existing collection/field IDs, custom fields/indexes,
records, files, and unrelated account collections. Incompatible field types stop
the update. Re-running is safe; requests run sequentially, not as one transaction.
Remote servers require HTTPS. Credentials and tokens are never printed.

`lyrics_drafts` has locked rules for every operation; only the Rust backend's
superuser can read/write drafts. Admin **Save draft** stays private; **Publish**
copies validated text into public `lyrics`. Existing published text stays live
while its replacement is drafted.

Use this script instead of installing the same lyrics migrations afterward;
API updates do not mark JS migrations as applied. Existing account migrations
must not be rerun or imported over populated users.

## Admin-only lyrics

Lyrics uploads, edits and deletion use `/admin` only. Blexsy account authentication and
account collections stay separate; user tokens do not grant lyrics write access.
Contributor dashboard, submission endpoints and review queue have been removed.

Fresh installs no longer create `lyric_submissions`. If an earlier deployment already
installed it, leave its records and protected files intact. No rollback or deletion is
performed. Keep client create/update/delete rules locked and **Delete missing collections
disabled** during imports so existing data is preserved.

## Runnable check

Python standard library only. Schema check needs no server; lyrics check starts and stops a disposable local PocketBase:

```sh
python pocketbase/check_schema.py /path/to/pocketbase
python pocketbase/check_lyrics.py /path/to/pocketbase
```

Runs real PocketBase migrations twice against a disposable database; checks collection fields, ownership rules, relations, indexes and database integrity.
