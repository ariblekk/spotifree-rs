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

All account record reads and realtime subscriptions are owner-scoped. User ownership cannot be reassigned. Deleting a user cascades to their records. Avatars require a PocketBase file token from an authorized user.

**Playback and command writes are deliberately superuser-only for now.** Collections/realtime do not implement atomic revision checks, handoff, command acknowledgements or per-device authentication. Add transactional server hooks before enabling client writes. Do not unlock these rules to simulate player synchronization.

## Apply to the separate PocketBase deployment

Back up PocketBase first. This setup requires an empty `users` collection; it does not migrate existing accounts or passwords. Do not apply it over an existing application schema.

Choose one method, not both:

### Migration (preferred)

For a fresh setup, copy all files in `pb_migrations/` into the PocketBase deployment's migration directory, then run there:

```sh
./pocketbase migrate up --dir=/path/to/pb_data --migrationsDir=/path/to/pb_migrations
```

Alternatively, PocketBase applies pending migrations at startup when automigrate is enabled. Account clients use user tokens; Rust needs backend-only superuser credentials for lyrics uploads/deletes. Repeated starts skip the applied migration. Automatic rollback is disabled to prevent accidental data deletion.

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
