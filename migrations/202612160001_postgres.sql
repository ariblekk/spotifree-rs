CREATE TABLE accounts (
    id text PRIMARY KEY,
    username text NOT NULL,
    password_hash text NOT NULL,
    name text NOT NULL,
    avatar_url text,
    avatar_seed text,
    avatar bytea CHECK (octet_length(avatar) <= 2097152),
    avatar_type text,
    created_at bigint NOT NULL
);
CREATE UNIQUE INDEX accounts_username ON accounts (lower(username));
CREATE TABLE account_devices (
    id text PRIMARY KEY,
    user_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name text NOT NULL,
    last_seen bigint NOT NULL
);
CREATE TABLE account_sessions (
    digest text PRIMARY KEY,
    user_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    device_id text NOT NULL UNIQUE REFERENCES account_devices(id) ON DELETE CASCADE,
    expires_at bigint NOT NULL
);
CREATE INDEX account_sessions_user ON account_sessions(user_id);
CREATE TABLE account_records (
    collection text NOT NULL CHECK (collection IN ('saved_tracks','saved_albums','saved_artists','playlists','playlist_tracks','history','playback')),
    id text NOT NULL,
    user_id text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    data jsonb NOT NULL CHECK (jsonb_typeof(data) = 'object'),
    created_at bigint NOT NULL,
    updated_at bigint NOT NULL,
    PRIMARY KEY(collection, id)
);
CREATE INDEX account_records_user ON account_records(user_id, collection, created_at, id);
CREATE UNIQUE INDEX saved_items_unique ON account_records(collection, user_id, (data->>'item_id'))
    WHERE collection IN ('saved_tracks','saved_albums','saved_artists');
CREATE UNIQUE INDEX playlist_tracks_unique ON account_records(user_id, (data->>'playlist'), (data->>'item_id')) WHERE collection = 'playlist_tracks';
CREATE UNIQUE INDEX history_event_unique ON account_records(user_id, (data->>'event_id')) WHERE collection = 'history';
CREATE UNIQUE INDEX playback_user_unique ON account_records(user_id) WHERE collection = 'playback';
CREATE TABLE auth_attempts (
    key text PRIMARY KEY,
    start_at bigint NOT NULL,
    count integer NOT NULL CHECK (count >= 0)
);
CREATE TABLE published_lyrics (
    id text PRIMARY KEY,
    track_id text NOT NULL UNIQUE,
    filename text NOT NULL,
    text text NOT NULL CHECK (octet_length(text) <= 262144)
);
CREATE TABLE lyrics_drafts (
    id text PRIMARY KEY,
    track_id text NOT NULL UNIQUE,
    filename text NOT NULL,
    text text NOT NULL CHECK (octet_length(text) <= 262144)
);
-- Import original rows/files too: never silently discard legacy-only fields.
CREATE TABLE pocketbase_archive (
    collection text NOT NULL,
    id text NOT NULL,
    data jsonb NOT NULL,
    files jsonb NOT NULL DEFAULT '{}',
    PRIMARY KEY(collection, id)
);
