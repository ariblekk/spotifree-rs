# PostgreSQL storage

PostgreSQL is the only persistent storage. Set backend-only `DATABASE_URL` for
accounts, device sessions, avatars, saved items, playlists, history,
published lyrics and private drafts. Clients keep `/v1/auth/*` and `/v1/me/*` and
never access the database directly.

Without `DATABASE_URL`, catalogue/providers still work; account and persistent
lyrics operations return 503. A configured but unavailable database fails startup.

## Setup

Use PostgreSQL 17+ with a dedicated database and a non-superuser application role:

```text
postgresql://spotifree:URL_ENCODED_PASSWORD@db:5432/spotifree?sslmode=verify-full
```

Use trusted TLS certificates remotely. Do not expose port 5432 publicly or put
connection URLs in frontend variables, logs or Git. Rust reads process environment;
Docker Compose loads root `.env` and forwards `DATABASE_URL`.

Run `cargo run --bin migrate` to apply SQL migrations without starting HTTP or
contacting external providers. Server startup also applies pending migrations.
Docker images include migrations and `/usr/local/bin/migrate`:

```sh
docker run --rm --env DATABASE_URL --entrypoint /usr/local/bin/migrate IMAGE
```

Keep applied SQL migrations unchanged: SQLx verifies their checksums. Retired
schema cleanup uses a new migration and refuses to remove nonempty archives.

Passwords use Argon2id. Opaque bearer tokens are stored as SHA-256 digests,
expire after 30 days, and are revoked per device. Each account allows at most
20 sessions. Password changes revoke other sessions by default.

Avatars (maximum 2 MiB), lyrics and drafts live in PostgreSQL. Draft save never
publishes; only the private dashboard can publish. User bearer tokens cannot
write lyrics. Publish validates and locks the draft, updates published lyrics and
removes the draft within one transaction; failures preserve both previous versions.
Admin sessions stay separate: HttpOnly cookies, CSRF and 8-hour
expiry, invalidated by backend restart.

Back up using `pg_dump`; this includes avatar and lyrics contents. Regularly test
restoring into a separate database. No import, dual-write or external storage
fallback is included.

## Checks

```sh
cargo test --quiet
cargo clippy --all-targets -- -D warnings
TEST_DATABASE_URL=postgresql://... cargo test -- --ignored
```

Database checks create temporary isolated schemas for account and dashboard
flows: auth, ownership isolation, avatars, playlists/reorder, history/stats,
retired playback tombstones and unchanged legacy records, session revocation, cookie/CSRF protection,
draft/publish separation and rate limits. Use a disposable database, never a
production URL. Other ignored tests may contact public lyrics providers; use
`cargo test --bin serve -- --ignored` for database checks only.
