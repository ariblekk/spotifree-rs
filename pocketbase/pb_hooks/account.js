// Legacy account contract. All multi-record writes and revision checks share a DB transaction.
const fail = (status, message) => { throw { status, message }; };
const now = () => Math.floor(Date.now() / 1000);
const date = (seconds) => new Date(seconds * 1000).toISOString();
const seconds = (value) => Math.floor(Date.parse(value) / 1000) || 0;
const own = (user) => ({ user });
function text(value, max, empty = false) {
  if (typeof value !== "string" || (!empty && !value.trim()) || toBytes(value).length > max || /[\x00-\x1f\x7f]/.test(value)) fail(400, "invalid text");
  return value.trim();
}
function id(value) {
  if (typeof value !== "string" || !/^[A-Za-z0-9_-]{1,200}$/.test(value)) fail(400, "invalid id");
  return value;
}
function url(value) {
  if (value == null || value === "") return "";
  if (typeof value !== "string" || value.length > 2048 || !/^https:\/\/[^\s/]+(?:\/[^\s]*)?$/.test(value)) fail(400, "invalid HTTPS URL");
  return value;
}
function password(value) {
  if (typeof value !== "string" || toBytes(value).length < 8 || toBytes(value).length > 128 || value.includes("\x00")) fail(400, "password must be 8-128 bytes");
  return value;
}
function find(app, collection, filter, params) {
  const rows = app.findRecordsByFilter(collection, filter, "", 1, 0, params || {});
  return rows.length ? rows[0] : null;
}
function list(app, collection, filter, sort, limit, offset, params) {
  return Array.from(app.findRecordsByFilter(collection, filter, sort, limit, offset, params || {}));
}
function create(app, collection, values) {
  const record = new Record(app.findCollectionByNameOrId(collection));
  for (const key of Object.keys(values)) record.set(key, values[key]);
  app.save(record);
  return record;
}
function update(app, record, values) {
  for (const key of Object.keys(values)) record.set(key, values[key]);
  app.save(record);
  return record;
}
function owned(app, collection, recordId, user) {
  const record = find(app, collection, "id = {:id} && user = {:user}", { id: id(recordId), user });
  if (!record) fail(404, "not found");
  return record;
}
function profile(user) {
  return { id: user.id, username: user.getString("username"), name: user.getString("name"),
    avatar_url: user.getString("avatar") ? "/v1/me/avatar" : user.getString("avatar_url") || null,
    avatar_seed: user.getString("avatar_seed") || null, created_at: seconds(user.getString("created")) };
}
function track(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(400, "invalid track");
  const source = value.source || "spotify";
  const trackId = id(value.id);
  if (!(source === "spotify" && /^[A-Za-z0-9]{22}$/.test(trackId)) && !(source === "youtube" && /^[A-Za-z0-9_-]{11}$/.test(trackId))) fail(400, "invalid track id/source");
  if (!Array.isArray(value.artists) || !value.artists.length || value.artists.length > 50) fail(400, "invalid artists");
  const artists = value.artists.map(v => text(v, 300));
  const duration = value.duration_ms == null ? null : value.duration_ms;
  if (duration !== null && (!Number.isSafeInteger(duration) || duration < 0 || duration > 86400000)) fail(400, "invalid duration_ms");
  return { id: trackId, source, uri: source === "spotify" ? `spotify:track:${trackId}` : `youtube:video:${trackId}`,
    name: text(value.name, 300), artists, album: value.album == null ? null : text(value.album, 300),
    image: url(value.image) || null, duration_ms: duration };
}
function metadata(kind, value) {
  if (kind === "track") return track(value);
  if (!value || !/^[A-Za-z0-9]{22}$/.test(value.id)) fail(400, "invalid item id");
  const out = { id: value.id, name: text(value.name, 300), uri: `spotify:${kind}:${value.id}`, image: url(value.image) || null };
  if (kind === "album") {
    if (!Array.isArray(value.artists) || !value.artists.length || value.artists.length > 50) fail(400, "invalid artists");
    out.artists = value.artists.map(v => text(v, 300));
  }
  return out;
}
function page(query) {
  const limit = query.limit === undefined ? 20 : Number(query.limit);
  const offset = query.offset === undefined ? 0 : Number(query.offset);
  if (!Number.isInteger(limit) || limit < 1 || limit > 100 || !Number.isInteger(offset) || offset < 0 || offset > 100000) fail(400, "invalid pagination");
  return { limit, offset };
}
function rate(app, key, limit) {
  const digest = $security.sha256(key);
  let record = find(app, "account_attempts", "key = {:key}", { key: digest });
  if (!record) {
    // Bound persistent limiter storage; only expired buckets may be pruned.
    app.db().newQuery("DELETE FROM account_attempts WHERE start < {:start}").bind({ start: now() - 60 }).execute();
    if (app.countRecords("account_attempts") >= 4096) fail(503, "authentication busy; retry later");
    record = create(app, "account_attempts", { key: digest, start: now(), count: 0 });
  }
  if (now() - record.getInt("start") >= 60) { record.set("start", now()); record.set("count", 0); }
  if (record.getInt("count") >= limit) fail(429, "too many authentication attempts; retry in one minute");
  update(app, record, { count: record.getInt("count") + 1 });
}
function login(app, user, body) {
  const name = text(body.device_name || "Web", 80);
  const expired = list(app, "account_sessions", "user = {:user} && expires <= {:expires}", "", 100, 0, { user: user.id, expires: date(now()) });
  for (const session of expired) { app.delete(app.findRecordById("devices", session.getString("device"))); }
  if (app.countRecords("account_sessions", $dbx.exp("user = {:user}", own(user.id))) >= 20) fail(429, "too many device sessions");
  const device = create(app, "devices", { user: user.id, device_id: $security.randomString(32), name, last_seen: date(now()) });
  const token = $security.randomString(64);
  create(app, "account_sessions", { user: user.id, device: device.id, digest: $security.sha256(token), expires: date(now() + 30 * 86400) });
  return { ...profile(user), user: profile(user), token, token_type: "Bearer", device_id: device.id, expires_at: now() + 30 * 86400 };
}
function auth(app, token) {
  if (!token) fail(401, "authentication required");
  const session = find(app, "account_sessions", "digest = {:digest} && expires > {:expires}", { digest: $security.sha256(token), expires: date(now()) });
  if (!session) fail(401, "invalid or expired session");
  const user = app.findRecordById("users", session.getString("user"));
  const device = owned(app, "devices", session.getString("device"), user.id);
  // Release an expired owner before this request renews its heartbeat.
  if (now() - seconds(device.getString("last_seen")) >= 60) {
    const current = find(app, "playback", "user = {:user}", own(user.id));
    if (current && current.getString("device") === device.id) {
      update(app, current, { device: "", state: { ...jsonField(current, "state"), playing: false }, revision: current.getInt("revision") + 1 });
    }
  }
  update(app, device, { last_seen: date(now()) });
  return { user, device, session };
}
function deviceJson(record) {
  return { id: record.id, name: record.getString("name"), last_seen: seconds(record.getString("last_seen")), online: now() - seconds(record.getString("last_seen")) < 60 };
}
function jsonField(record, key) { return JSON.parse(record.getString(key) || "null"); }
function playback(app, user) {
  let record = find(app, "playback", "user = {:user}", own(user));
  if (!record) record = create(app, "playback", { user, state: { playing: false }, revision: 0 });
  const deviceId = record.getString("device");
  if (deviceId) {
    const device = find(app, "devices", "id = {:id} && user = {:user}", { id: deviceId, user });
    if (!device || !deviceJson(device).online) {
      const state = jsonField(record, "state") || {};
      update(app, record, { device: "", state: { ...state, playing: false }, revision: record.getInt("revision") + 1 });
    }
  }
  return record;
}
function playerJson(record) {
  return { device_id: record.getString("device") || null, revision: record.getInt("revision"), state: record.getInt("revision") === 0 ? {} : jsonField(record, "state") || {},
    updated_at: seconds(record.getString("updated")), server_time: now() };
}
function release(app, user, deviceId) {
  const record = playback(app, user);
  if (record.getString("device") === deviceId) update(app, record, { device: "", state: { ...jsonField(record, "state"), playing: false }, revision: record.getInt("revision") + 1 });
}
function queue(value) {
  if (!Array.isArray(value) || value.length > 100) fail(400, "invalid queue");
  return value.map(track);
}
function state(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(400, "invalid player state");
  const out = {};
  if (value.track != null) out.track = track(value.track);
  if (value.youtube_id != null && !/^[A-Za-z0-9_-]{11}$/.test(value.youtube_id)) fail(400, "invalid youtube_id");
  out.youtube_id = value.youtube_id || null;
  out.position_ms = value.position_ms === undefined ? 0 : value.position_ms;
  if (!Number.isSafeInteger(out.position_ms) || out.position_ms < 0 || out.position_ms > 86400000) fail(400, "invalid position_ms");
  if (typeof value.playing !== "boolean") fail(400, "invalid playing");
  out.playing = value.playing; out.queue = queue(value.queue || []);
  out.volume = value.volume === undefined ? 1 : value.volume;
  if (typeof out.volume !== "number" || !Number.isFinite(out.volume) || out.volume < 0 || out.volume > 1) fail(400, "invalid volume");
  out.shuffle = value.shuffle === undefined ? false : value.shuffle;
  if (typeof out.shuffle !== "boolean") fail(400, "invalid shuffle");
  out.repeat = value.repeat || "off";
  if (!["off", "track", "context"].includes(out.repeat)) fail(400, "invalid repeat");
  if (value.radio_enabled !== undefined) {
    if (typeof value.radio_enabled !== "boolean") fail(400, "invalid radio_enabled");
    out.radio_enabled = value.radio_enabled;
  }
  if (value.radio_seed != null) out.radio_seed = track(value.radio_seed);
  return out;
}
function playerRoute(app, ctx, method, path, body) {
  const user = ctx.user.id;
  const record = playback(app, user);
  if (path === "/v1/me/player" && method === "GET") return playerJson(record);
  if (path.startsWith("/v1/me/player/commands")) fail(410, "remote command queue retired; use player revision endpoints");
  if (method !== "PUT") fail(405, "method not allowed");
  if (!Number.isSafeInteger(body.revision)) fail(400, "revision required");
  if (body.revision !== record.getInt("revision")) fail(409, "stale playback revision");
  let deviceId = record.getString("device");
  let next = jsonField(record, "state") || {};
  if (path === "/v1/me/player") {
    if (deviceId && deviceId !== ctx.device.id) fail(409, "playback belongs to another device");
    next = state(body.state); deviceId = ctx.device.id;
  } else if (path === "/v1/me/player/device") {
    const target = owned(app, "devices", body.device_id, user);
    if (!deviceJson(target).online) fail(409, "target device offline");
    deviceId = target.id;
  } else {
    if (!deviceId || body.device_id !== deviceId) fail(409, "active device changed");
    const target = owned(app, "devices", deviceId, user);
    if (!deviceJson(target).online) fail(409, "target device offline");
    // Clear one-shot flags before applying another remote action.
    next = { ...next }; for (const key of ["selection", "transport", "remote_queue", "remote_radio"]) delete next[key];
    if (path === "/v1/me/player/playing") {
      if (typeof body.playing !== "boolean") fail(400, "playing required");
      next.playing = body.playing; next.transport = true;
    } else if (path === "/v1/me/player/selection") {
      next = { ...next, track: track(body.track), queue: queue(body.queue), youtube_id: null, position_ms: 0, playing: true, selection: true };
    } else if (path === "/v1/me/player/remote") {
      if (body.queue === undefined && body.radio_seed === undefined) fail(400, "queue or radio_seed required");
      if (body.queue !== undefined) { next.queue = queue(body.queue); next.remote_queue = true; }
      if (body.radio_seed !== undefined) {
        next = { ...next, track: track(body.radio_seed), radio_seed: track(body.radio_seed), radio_enabled: true,
          queue: [], position_ms: 0, youtube_id: null, playing: true, remote_radio: true };
      }
    } else fail(404, "unknown player path");
  }
  update(app, record, { device: deviceId, state: next, revision: record.getInt("revision") + 1 });
  return playerJson(record);
}
function saved(app, ctx, method, kind, body, query) {
  const collection = `saved_${kind}s`, user = ctx.user.id, paging = page(query);
  if (method === "GET") return { ...paging, items: list(app, collection, "user = {:user}", "-created,-id", paging.limit, paging.offset, own(user)).map(r => ({ [kind]: jsonField(r, kind), added_at: seconds(r.getString("created")) })) };
  if (method === "PUT") {
    const value = metadata(kind, body[kind]);
    const record = find(app, collection, "user = {:user} && item_id = {:id}", { user, id: value.id });
    if (record) update(app, record, { [kind]: value }); else create(app, collection, { user, item_id: value.id, [kind]: value });
    return { ok: true };
  }
  if (method === "DELETE") {
    const record = find(app, collection, "user = {:user} && item_id = {:id}", { user, id: id(body.id) });
    if (record) app.delete(record);
    return { ok: true };
  }
  fail(405, "method not allowed");
}
function playlistJson(record) {
  return { id: record.id, name: record.getString("name"), description: record.getString("description"), image: record.getString("cover_url") || null, created_at: seconds(record.getString("created")) };
}
function playlistRoute(app, ctx, method, path, body, query) {
  const user = ctx.user.id, parts = path.split("/").slice(4), paging = page(query);
  if (!parts.length) {
    if (method === "GET") return { ...paging, items: list(app, "playlists", "user = {:user}", "-created,-id", paging.limit, paging.offset, own(user)).map(playlistJson) };
    if (method === "POST") return playlistJson(create(app, "playlists", { user, name: text(body.name, 100), description: text(body.description || "", 2000, true), cover_url: url(body.image) }));
    fail(405, "method not allowed");
  }
  const playlist = owned(app, "playlists", parts[0], user);
  const params = { user, playlist: playlist.id };
  if (parts.length === 1) {
    if (method === "GET") return { ...playlistJson(playlist), ...paging, items: list(app, "playlist_tracks", "user = {:user} && playlist = {:playlist}", "position,created,id", paging.limit, paging.offset, params)
      .map(r => ({ track: jsonField(r, "track"), added_at: seconds(r.getString("created")), position: r.getInt("position") })) };
    if (method === "DELETE") { app.delete(playlist); return { ok: true }; }
    if (method === "PATCH") {
      const patch = {};
      if (body.name !== undefined) patch.name = text(body.name, 100);
      if (body.description !== undefined) patch.description = text(body.description, 2000, true);
      if (body.image !== undefined) patch.cover_url = url(body.image);
      if (!Object.keys(patch).length) fail(400, "nothing to update");
      return playlistJson(update(app, playlist, patch));
    }
  }
  if (parts[1] === "tracks" && parts.length === 2 && method === "POST") {
    const value = track(body.track);
    const found = find(app, "playlist_tracks", "user = {:user} && playlist = {:playlist} && item_id = {:item}", { ...params, item: value.id });
    if (found) update(app, found, { track: value });
    else {
      const tail = list(app, "playlist_tracks", "user = {:user} && playlist = {:playlist}", "-position", 1, 0, params);
      create(app, "playlist_tracks", { ...params, item_id: value.id, track: value, position: tail.length ? tail[0].getInt("position") + 1 : 0 });
    }
    return { ok: true };
  }
  if (parts[1] === "tracks" && parts[2] === "reorder" && parts.length === 3 && method === "PUT") {
    const rows = list(app, "playlist_tracks", "user = {:user} && playlist = {:playlist}", "position,created,id", 10000, 0, params);
    if (rows.length === 10000) fail(400, "playlist too large to reorder");
    const start = body.range_start, length = body.range_length === undefined ? 1 : body.range_length, before = body.insert_before;
    if (![start, length, before].every(Number.isInteger) || start < 0 || length < 1 || start + length > rows.length || before < 0 || before > rows.length) fail(400, "invalid reorder range");
    if (before < start || before > start + length) {
      const moved = rows.splice(start, length); rows.splice(before > start ? before - length : before, 0, ...moved);
      rows.forEach((row, position) => update(app, row, { position }));
    }
    return { ok: true };
  }
  if (parts[1] === "tracks" && parts.length === 3 && method === "DELETE") {
    const found = find(app, "playlist_tracks", "user = {:user} && playlist = {:playlist} && item_id = {:item}", { ...params, item: id(parts[2]) });
    if (found) app.delete(found);
    return { ok: true };
  }
  fail(405, "method not allowed");
}
function historyRoute(app, ctx, method, body, query) {
  const user = ctx.user.id, paging = page(query);
  if (method === "GET") return { ...paging, total: app.countRecords("history", $dbx.exp("user = {:user}", own(user))),
    items: list(app, "history", "user = {:user}", "-played_at,-id", paging.limit, paging.offset, own(user)).map(r => ({ event_id: r.getString("event_id"), track: jsonField(r, "track"), played_at: seconds(r.getString("played_at")) })) };
  if (method === "POST") {
    const eventId = id(body.event_id), value = track(body.track), played = body.played_at === undefined ? now() : body.played_at;
    if (!Number.isSafeInteger(played) || played < 0 || played > now() + 300) fail(400, "invalid played_at");
    const existing = find(app, "history", "user = {:user} && event_id = {:event}", { user, event: eventId });
    if (!existing) create(app, "history", { user, event_id: eventId, track: value, played_at: date(played) });
    return { ok: true };
  }
  if (method === "DELETE") {
    app.db().newQuery("DELETE FROM history WHERE user = {:user}").bind(own(user)).execute();
    return { ok: true };
  }
  fail(405, "method not allowed");
}
function all(app, collection, user, sort = "created,id") {
  const result = []; let offset = 0;
  // Bounded output: never silently truncate account exports/statistics.
  while (offset < 100000) {
    const rows = list(app, collection, "user = {:user}", sort, 500, offset, own(user));
    result.push(...rows); if (rows.length < 500) return result; offset += 500;
  }
  fail(413, "account too large for synchronous export/statistics");
}
function stats(app, ctx, query) {
  const rows = all(app, "history", ctx.user.id), tracks = Object.create(null), artists = Object.create(null), paging = page(query);
  for (const row of rows) {
    const value = jsonField(row, "track"), key = `${value.source || "spotify"}:${value.id}`, played = seconds(row.getString("played_at"));
    if (!tracks[key]) tracks[key] = { track: value, play_count: 0, last_played: 0 };
    tracks[key].play_count++; tracks[key].last_played = Math.max(tracks[key].last_played, played);
    for (const name of new Set(value.artists || [])) artists[name] = (artists[name] || 0) + 1;
  }
  return { total_plays: rows.length, ...paging,
    top_tracks: Object.values(tracks).sort((a,b) => b.play_count - a.play_count || b.last_played - a.last_played).slice(paging.offset, paging.offset + paging.limit),
    top_artists: Object.keys(artists).map(name => ({ name, play_count: artists[name] })).sort((a,b) => b.play_count - a.play_count).slice(paging.offset, paging.offset + paging.limit) };
}
function exportAccount(app, ctx) {
  const user = ctx.user.id;
  const playlistTracks = all(app, "playlist_tracks", user, "position,created,id");
  return { exported_at: now(), profile: profile(ctx.user),
    playlists: all(app, "playlists", user).map(row => ({ ...playlistJson(row), tracks: playlistTracks.filter(r => r.getString("playlist") === row.id).map(r => ({ track: jsonField(r, "track"), added_at: seconds(r.getString("created")), position: r.getInt("position") })) })),
    history: all(app, "history", user).map(r => ({ event_id: r.getString("event_id"), track: jsonField(r, "track"), played_at: seconds(r.getString("played_at")) })),
    saved: Object.fromEntries(["track", "album", "artist"].map(kind => [`${kind}s`, all(app, `saved_${kind}s`, user).map(r => ({ [kind]: jsonField(r, kind), added_at: seconds(r.getString("created")) }))])),
    devices: all(app, "devices", user).map(deviceJson), player: playerJson(playback(app, user)) };
}
function dispatch(app, e, method, path, body, query, token) {
  if (path === "/v1/auth/register" && method === "POST") {
    const username = text(body.username, 32);
    if (!/^[A-Za-z0-9_]{3,32}$/.test(username)) fail(400, "invalid username");
    const secret = password(body.password);
    if ((body.passwordConfirm !== undefined && body.passwordConfirm !== secret) || (body.password_confirm !== undefined && body.password_confirm !== secret)) fail(400, "password confirmation mismatch");
    if (find(app, "users", "username:lower = {:name}", { name: username.toLowerCase() })) fail(409, "username already exists");
    const user = create(app, "users", { username, name: body.name === undefined ? username : text(body.name, 100), password: secret, passwordConfirm: secret });
    return login(app, user, body);
  }
  if (path === "/v1/auth/login" && method === "POST") {
    const username = text(body.username || body.identity || body.email, 254), secret = password(body.password);
    // Same password-work path for unknown usernames; never reveal account existence.
    const dummy = new Record(app.findCollectionByNameOrId("users"));
    dummy.setPassword($security.randomString(32));
    const user = find(app, "users", "username:lower = {:name}", { name: username.toLowerCase() });
    const valid = (user || dummy).validatePassword(secret);
    if (!user || !valid) fail(401, "invalid credentials");
    return login(app, user, body);
  }
  const ctx = auth(app, token), user = ctx.user.id;
  if (path === "/v1/auth/logout" && method === "POST") {
    release(app, user, ctx.device.id); app.delete(ctx.device); return { ok: true };
  }
  if (path === "/v1/me") {
    if (method === "GET") return profile(ctx.user);
    if (method === "PATCH") {
      const patch = {};
      if (body.name !== undefined) patch.name = text(body.name, 100);
      if (Object.prototype.hasOwnProperty.call(body, "avatar_url")) { patch.avatar_url = url(body.avatar_url); patch.avatar = null; }
      if (Object.prototype.hasOwnProperty.call(body, "avatar_seed")) patch.avatar_seed = body.avatar_seed == null ? "" : text(body.avatar_seed, 100);
      if (!Object.keys(patch).length) fail(400, "name, avatar_url, or avatar_seed required");
      return profile(update(app, ctx.user, patch));
    }
    if (method === "DELETE") {
      if (typeof body.password !== "string" || !ctx.user.validatePassword(body.password)) fail(401, "invalid credentials");
      app.delete(ctx.user); return { ok: true };
    }
  }
  if (path === "/v1/me/password" && ["PATCH", "POST"].includes(method)) {
    const current = body.current_password || body.old_password || body.oldPassword;
    const secret = password(body.new_password || body.newPassword || body.password);
    if (typeof current !== "string" || !ctx.user.validatePassword(current)) fail(401, "invalid credentials");
    if (body.passwordConfirm !== undefined && body.passwordConfirm !== secret) fail(400, "password confirmation mismatch");
    update(app, ctx.user, { password: secret });
    if (body.revoke_other_sessions !== false) {
      for (const device of all(app, "devices", user)) if (device.id !== ctx.device.id) { release(app, user, device.id); app.delete(device); }
    }
    return { ok: true };
  }
  if (path === "/v1/me/avatar") {
    if (method === "DELETE") return profile(update(app, ctx.user, { avatar: null, avatar_url: "" }));
    if (["PUT", "POST"].includes(method)) {
      const bytes = toBytes(e.request.body);
      if (!bytes.length || bytes.length > 2097152) fail(400, "avatar must be 1 byte to 2 MiB");
      let ext;
      if (bytes.length >= 8 && Array.from(bytes.slice(0,8)).join(",") === "137,80,78,71,13,10,26,10") ext = "png";
      else if (bytes.length >= 3 && bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255) ext = "jpg";
      else if (bytes.length >= 12 && toString(bytes.slice(0,4)) === "RIFF" && toString(bytes.slice(8,12)) === "WEBP") ext = "webp";
      else fail(400, "avatar must be PNG, JPEG, or WebP");
      return profile(update(app, ctx.user, { avatar: $filesystem.fileFromBytes(bytes, `avatar.${ext}`), avatar_url: "" }));
    }
    if (method === "GET") return { avatarUser: ctx.user };
  }
  const kind = { "/v1/me/tracks": "track", "/v1/me/albums": "album", "/v1/me/artists": "artist" }[path];
  if (kind) return saved(app, ctx, method, kind, body, query);
  if (path === "/v1/me/playlists" || path.startsWith("/v1/me/playlists/")) return playlistRoute(app, ctx, method, path, body, query);
  if (path === "/v1/me/history") return historyRoute(app, ctx, method, body, query);
  if (path === "/v1/me/stats" && method === "GET") return stats(app, ctx, query);
  if (path === "/v1/me/export" && method === "GET") return exportAccount(app, ctx);
  if (path === "/v1/me/devices" && method === "GET") return { items: all(app, "devices", user).map(deviceJson) };
  if (path.startsWith("/v1/me/devices/")) {
    const device = owned(app, "devices", path.slice(15), user);
    if (method === "PATCH") return deviceJson(update(app, device, { name: text(body.name, 80) }));
    if (method === "DELETE") { release(app, user, device.id); app.delete(device); return { ok: true }; }
  }
  if (path === "/v1/me/player" || path.startsWith("/v1/me/player/")) return playerRoute(app, ctx, method, path, body);
  if (path === "/v1/me/events" && method === "GET") return { event: { user_id: user, player: playerJson(playback(app, user)) } };
  fail(404, "unknown account API path");
}
module.exports = {
  handle(e) {
    e.response.header().set("X-Blexsy-Gateway", "1");
    e.response.header().set("Cache-Control", "private, no-store");
    try {
      const method = e.request.method, path = "/" + e.request.pathValue("path");
      const token = e.request.header.get("X-Account-Token");
      const query = {};
      for (const key of ["limit", "offset"]) {
        const value = e.request.url.query().get(key);
        if (value !== "") query[key] = value;
      }
      let body = {};
      if (["POST", "PUT", "PATCH", "DELETE"].includes(method) && path !== "/v1/me/avatar") {
        const raw = toString(e.request.body);
        if (toBytes(raw).length > 131072) fail(413, "JSON body exceeds 128 KiB");
        try { body = raw ? JSON.parse(raw) : {}; } catch (_) { fail(400, "invalid JSON"); }
        if (!body || typeof body !== "object" || Array.isArray(body)) fail(400, "JSON object required");
      }
      // Commit rate counts independently, including failed authentication requests.
      if ((path.startsWith("/v1/auth/") && path !== "/v1/auth/logout") || path === "/v1/me/password" || (path === "/v1/me" && method === "DELETE")) {
        e.app.runInTransaction(app => {
          rate(app, `ip:${e.request.header.get("X-Account-IP")}`, 30);
          if (path === "/v1/auth/login") rate(app, `name:${String(body.username || body.identity || "").toLowerCase()}`, 10);
        });
      }
      let result;
      e.app.runInTransaction(app => { result = dispatch(app, e, method, path, body, query, token); });
      if (result.avatarUser) {
        const user = result.avatarUser, filename = user.getString("avatar");
        if (!filename) fail(404, "avatar not found");
        const fs = e.app.newFilesystem(); let reader;
        try {
          reader = fs.getReader(user.baseFilesPath() + "/" + filename);
          return e.blob(200, /\.png$/i.test(filename) ? "image/png" : /\.webp$/i.test(filename) ? "image/webp" : "image/jpeg", toBytes(reader));
        } finally { if (reader) reader.close(); fs.close(); }
      }
      if (result.event) {
        // ponytail: reconnecting SSE snapshots, no replay queue; client reconnects
        // after retry interval (or polls player) for cross-process changes.
        return e.blob(200, "text/event-stream", toBytes(`retry: 3000\nevent: sync\ndata: ${JSON.stringify(result.event)}\n\n`));
      }
      return e.json(200, result);
    } catch (err) {
      if (err && Number.isInteger(err.status)) {
        if (err.status === 429) e.response.header().set("Retry-After", "60");
        return e.json(err.status, { error: err.message });
      }
      console.error("account gateway failed", String(err));
      return e.json(500, { error: "account storage request failed" });
    }
  },
};
