use super::*;

pub(super) fn migrate(db: &Connection) -> rusqlite::Result<()> {
    for (table, column, definition) in [
        ("playlists", "description", "TEXT NOT NULL DEFAULT ''"),
        ("playlists", "image", "TEXT"),
        ("playlist_tracks", "position", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let exists: bool = db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name=?)"),
            [column],
            |r| r.get(0),
        )?;
        if !exists {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition};"
            ))?;
            if column == "position" {
                db.execute_batch("WITH ranked AS (SELECT rowid AS rid,row_number() OVER(PARTITION BY playlist_id ORDER BY added_at,track_id)-1 AS pos FROM playlist_tracks) UPDATE playlist_tracks SET position=(SELECT pos FROM ranked WHERE rid=playlist_tracks.rowid);")?;
            }
        }
    }
    db.execute_batch("CREATE TABLE IF NOT EXISTS saved_items (
        user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        kind TEXT NOT NULL, item_id TEXT NOT NULL, metadata TEXT NOT NULL, added_at INTEGER NOT NULL,
        PRIMARY KEY(user_id,kind,item_id));
        CREATE TABLE IF NOT EXISTS commands (
        seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
        user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        device_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        revision INTEGER NOT NULL, payload TEXT NOT NULL, created_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS commands_device ON commands(device_id,seq);")
}

pub(super) fn image(value: &Value) -> Result<(), ApiError> {
    if value.is_null() {
        return Ok(());
    }
    let url = value
        .as_str()
        .filter(|s| s.len() <= 2048 && !s.chars().any(char::is_control))
        .and_then(|s| reqwest::Url::parse(s).ok())
        .ok_or_else(|| bad("invalid image URL"))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(bad("image must use HTTPS"));
    }
    Ok(())
}
fn album(data: &Value) -> ApiResult {
    let id = text(data, "id", 22)?;
    if id.len() != 22 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(bad("invalid Spotify album ID"));
    }
    let name = text(data, "name", 500)?;
    let artists = data["artists"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 30)
        .ok_or_else(|| bad("invalid album artists"))?;
    if artists.iter().any(|v| {
        v.as_str()
            .is_none_or(|s| s.trim().is_empty() || s.len() > 300 || s.chars().any(char::is_control))
    }) {
        return Err(bad("invalid artist name"));
    }
    image(&data["image"])?;
    Ok(
        json!({"id":id,"uri":format!("spotify:album:{id}"),"name":name,"artists":artists,"image":data["image"]}),
    )
}
fn playlist_metadata(input: &Value) -> ApiResult {
    let mut fields = json!({});
    if input.get("name").is_some() {
        fields["name"] = json!(text(input, "name", 200)?);
    }
    if let Some(v) = input.get("description") {
        if v.as_str()
            .is_none_or(|s| s.len() > 2000 || s.chars().any(char::is_control))
        {
            return Err(bad("invalid description"));
        }
        fields["description"] = v.clone();
    }
    if let Some(v) = input.get("image") {
        image(v)?;
        fields["image"] = v.clone();
    }
    Ok(fields)
}

pub(super) fn dispatch(
    db: &mut Connection,
    method: &str,
    path: &str,
    user: &str,
    device: &str,
    input: &Value,
    limit: i64,
    offset: i64,
) -> Option<ApiResult> {
    if matches!(path, "/v1/me/tracks" | "/v1/me/albums") {
        return Some(collection(db, method, path, user, input, limit, offset));
    }
    if path == "/v1/me/stats" {
        return Some(stats(db, user, limit, offset));
    }
    if path == "/v1/me/playlists" || path.starts_with("/v1/me/playlists/") {
        return Some(playlists(db, method, path, user, input, limit, offset));
    }
    if let Some(id) = path.strip_prefix("/v1/me/devices/") {
        return Some(device_update(db, method, user, id, input));
    }
    if path == "/v1/me/player/commands" || path.starts_with("/v1/me/player/commands/") {
        return Some(commands(
            db, method, path, user, device, input, limit, offset,
        ));
    }
    None
}
fn collection(
    db: &mut Connection,
    method: &str,
    path: &str,
    user: &str,
    input: &Value,
    limit: i64,
    offset: i64,
) -> ApiResult {
    let kind = if path.ends_with("tracks") {
        "track"
    } else {
        "album"
    };
    match method {
        "GET" => {
            let mut stmt=db.prepare("SELECT metadata,added_at FROM saved_items WHERE user_id=? AND kind=? ORDER BY added_at DESC,item_id LIMIT ? OFFSET ?")?;
            let values = stmt
                .query_map(params![user, kind, limit, offset], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let items=values.into_iter().map(|(s,t)|Ok(json!({kind:serde_json::from_str::<Value>(&s).map_err(|_|bad("stored metadata invalid"))?,"added_at":t}))).collect::<Result<Vec<_>,ApiError>>()?;
            Ok(json!({"items":items,"limit":limit,"offset":offset}))
        }
        "PUT" => {
            let data = if kind == "track" {
                track(&input[kind])?
            } else {
                album(&input[kind])?
            };
            db.execute("INSERT INTO saved_items VALUES(?,?,?,?,?) ON CONFLICT(user_id,kind,item_id) DO UPDATE SET metadata=excluded.metadata",params![user,kind,data["id"].as_str(),data.to_string(),now()])?;
            Ok(json!({"ok":true}))
        }
        "DELETE" => {
            let id = text(input, "id", 22)?;
            if !identifier(id) {
                return Err(bad("invalid item ID"));
            }
            db.execute(
                "DELETE FROM saved_items WHERE user_id=? AND kind=? AND item_id=?",
                params![user, kind, id],
            )?;
            Ok(json!({"ok":true}))
        }
        _ => Err(missing()),
    }
}
fn stats(db: &Connection, user: &str, limit: i64, offset: i64) -> ApiResult {
    let total: i64 = db.query_row("SELECT history_count FROM users WHERE id=?", [user], |r| {
        r.get(0)
    })?;
    let tracks = rows(
        db,
        "SELECT json_object('track',json(metadata),'play_count',count(*),'last_played',max(played_at)) FROM history WHERE user_id=? GROUP BY coalesce(json_extract(metadata,'$.source'),'spotify'),json_extract(metadata,'$.id') ORDER BY count(*) DESC,max(played_at) DESC,json_extract(metadata,'$.id') LIMIT ? OFFSET ?",
        user,
        limit,
        offset,
    )?;
    // ponytail: artists are names in existing snapshots, not canonical IDs; add artist IDs when upstream snapshots supply them.
    let artists = rows(
        db,
        "SELECT json_object('name',artist,'play_count',count(*)) FROM (SELECT DISTINCT h.event_id,a.value AS artist FROM history h,json_each(h.metadata,'$.artists') a WHERE h.user_id=?) GROUP BY artist ORDER BY count(*) DESC,artist LIMIT ? OFFSET ?",
        user,
        limit,
        offset,
    )?;
    Ok(
        json!({"total_plays":total,"top_tracks":tracks["items"],"top_artists":artists["items"],"limit":limit,"offset":offset}),
    )
}
fn playlists(
    db: &mut Connection,
    method: &str,
    path: &str,
    user: &str,
    input: &Value,
    limit: i64,
    offset: i64,
) -> ApiResult {
    if path == "/v1/me/playlists" {
        if method == "GET" {
            return rows(
                db,
                "SELECT json_object('id',id,'name',name,'description',description,'image',image,'created_at',created_at) FROM playlists WHERE user_id=? ORDER BY created_at DESC,id LIMIT ? OFFSET ?",
                user,
                limit,
                offset,
            );
        }
        let name = text(input, "name", 200)?;
        let meta = playlist_metadata(input)?;
        let id = random_id()?;
        db.execute("INSERT INTO playlists(id,user_id,name,created_at,description,image) VALUES(?,?,?,?,?,?)",params![id,user,name,now(),meta["description"].as_str().unwrap_or(""),meta["image"].as_str()])?;
        return Ok(
            json!({"id":id,"name":name,"description":meta["description"].as_str().unwrap_or(""),"image":meta["image"]}),
        );
    }
    let tail = path.strip_prefix("/v1/me/playlists/").ok_or_else(missing)?;
    let parts: Vec<_> = tail.split('/').collect();
    let id = parts[0];
    if !identifier(id) {
        return Err(bad("invalid playlist ID"));
    }
    let owned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM playlists WHERE id=? AND user_id=?)",
        params![id, user],
        |r| r.get(0),
    )?;
    if !owned {
        return Err(missing());
    }
    match (method, parts.as_slice()) {
        ("GET", [_]) => {
            let mut result = rows(
                db,
                "SELECT json_object('track',json(metadata),'added_at',added_at,'position',position) FROM playlist_tracks WHERE playlist_id=? ORDER BY position,track_id LIMIT ? OFFSET ?",
                id,
                limit,
                offset,
            )?;
            let (name, description, image): (String, String, Option<String>) = db.query_row(
                "SELECT name,description,image FROM playlists WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            result["id"] = json!(id);
            result["name"] = json!(name);
            result["description"] = json!(description);
            result["image"] = json!(image);
            Ok(result)
        }
        ("PATCH", [_]) => {
            let meta = playlist_metadata(input)?;
            if meta.as_object().unwrap().is_empty() {
                return Err(bad("name, description or image required"));
            }
            let tx = db.transaction()?;
            for field in ["name", "description", "image"] {
                if let Some(v) = meta.get(field) {
                    tx.execute(
                        &format!("UPDATE playlists SET {field}=? WHERE id=?"),
                        params![v.as_str(), id],
                    )?;
                }
            }
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("DELETE", [_]) => {
            db.execute("DELETE FROM playlists WHERE id=?", [id])?;
            Ok(json!({"ok":true}))
        }
        ("POST", [_, "tracks"]) => {
            let meta = track(&input["track"])?;
            db.execute("INSERT INTO playlist_tracks(playlist_id,track_id,metadata,added_at,position) VALUES(?,?,?,?,(SELECT coalesce(max(position),-1)+1 FROM playlist_tracks WHERE playlist_id=?)) ON CONFLICT(playlist_id,track_id) DO UPDATE SET metadata=excluded.metadata",params![id,meta["id"].as_str(),meta.to_string(),now(),id])?;
            Ok(json!({"ok":true}))
        }
        ("PUT", [_, "tracks", "reorder"]) => {
            let start = input["range_start"]
                .as_u64()
                .filter(|n| *n <= 100_000)
                .ok_or_else(|| bad("invalid range_start"))? as usize;
            let before = input["insert_before"]
                .as_u64()
                .filter(|n| *n <= 100_000)
                .ok_or_else(|| bad("invalid insert_before"))? as usize;
            let length = input
                .get("range_length")
                .map_or(Some(1), Value::as_u64)
                .filter(|n| *n > 0 && *n <= 100_000)
                .ok_or_else(|| bad("invalid range_length"))? as usize;
            let tx = db.transaction()?;
            let mut ids = {
                let mut stmt=tx.prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id=? ORDER BY position,track_id")?;
                stmt.query_map([id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            if start + length > ids.len() || before > ids.len() {
                return Err(bad("reorder range out of bounds"));
            }
            if !(start..=start + length).contains(&before) {
                let moved: Vec<_> = ids.drain(start..start + length).collect();
                let target = if before > start {
                    before - length
                } else {
                    before
                };
                ids.splice(target..target, moved);
            }
            for (pos, track) in ids.iter().enumerate() {
                tx.execute(
                    "UPDATE playlist_tracks SET position=? WHERE playlist_id=? AND track_id=?",
                    params![pos as i64, id, track],
                )?;
            }
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("DELETE", [_, "tracks", track]) => {
            db.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id=? AND track_id=?",
                params![id, track],
            )?;
            Ok(json!({"ok":true}))
        }
        _ => Err(missing()),
    }
}
fn device_update(
    db: &mut Connection,
    method: &str,
    user: &str,
    id: &str,
    input: &Value,
) -> ApiResult {
    if !identifier(id) {
        return Err(bad("invalid device ID"));
    }
    let tx = db.transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE user_id=? AND id=? AND expires_at>?)",
        params![user, id, now()],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(missing());
    }
    match method {
        "PATCH" => {
            let name = text(input, "name", 80)?;
            tx.execute(
                "UPDATE sessions SET device_name=? WHERE id=?",
                params![name, id],
            )?;
        }
        "DELETE" => {
            tx.execute("UPDATE playback SET revision=revision+1,state=json_set(state,'$.playing',json('false')),updated_at=? WHERE user_id=? AND device_id=?",params![now(),user,id])?;
            tx.execute("DELETE FROM sessions WHERE id=?", [id])?;
        }
        _ => return Err(missing()),
    }
    tx.commit()?;
    Ok(json!({"ok":true}))
}

pub(super) fn pending(
    db: &Connection,
    user: &str,
    device: &str,
    limit: i64,
    offset: i64,
) -> ApiResult {
    let mut stmt=db.prepare("SELECT c.id,c.payload,c.revision,c.created_at FROM commands c JOIN playback p ON p.user_id=c.user_id AND p.device_id=c.device_id WHERE c.user_id=? AND c.device_id=? AND c.created_at> ? ORDER BY c.seq LIMIT ? OFFSET ?")?;
    let values = stmt
        .query_map(params![user, device, now() - 60, limit, offset], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let items=values.into_iter().map(|(id,payload,revision,created)|Ok(json!({"id":id,"command":serde_json::from_str::<Value>(&payload).map_err(|_|bad("stored command invalid"))?,"revision":revision,"created_at":created}))).collect::<Result<Vec<_>,ApiError>>()?;
    Ok(json!({"items":items,"limit":limit,"offset":offset}))
}
fn commands(
    db: &mut Connection,
    method: &str,
    path: &str,
    user: &str,
    device: &str,
    input: &Value,
    limit: i64,
    offset: i64,
) -> ApiResult {
    if method == "GET" {
        return pending(db, user, device, limit, offset);
    }
    if method == "DELETE" {
        let id = path
            .strip_prefix("/v1/me/player/commands/")
            .filter(|s| identifier(s))
            .ok_or_else(missing)?;
        if db.execute(
            "DELETE FROM commands WHERE id=? AND user_id=? AND device_id=?",
            params![id, user, device],
        )? == 0
        {
            return Err(missing());
        }
        return Ok(json!({"ok":true}));
    }
    let kind = text(input, "type", 16)?;
    let value = match kind {
        "play" | "pause" | "next" | "previous" => Value::Null,
        "seek" => json!(
            input["value"]
                .as_u64()
                .filter(|n| *n <= 86_400_000)
                .ok_or_else(|| bad("seek value must be milliseconds"))?
        ),
        "volume" => json!(
            input["value"]
                .as_f64()
                .filter(|n| *n >= 0.0 && *n <= 1.0)
                .ok_or_else(|| bad("volume value must be 0..1"))?
        ),
        "shuffle" => json!(
            input["value"]
                .as_bool()
                .ok_or_else(|| bad("shuffle value must be boolean"))?
        ),
        "repeat" => json!(
            input["value"]
                .as_str()
                .filter(|s| matches!(*s, "off" | "track" | "context"))
                .ok_or_else(|| bad("repeat must be off, track or context"))?
        ),
        _ => return Err(bad("unsupported command type")),
    };
    let revision = input["revision"]
        .as_i64()
        .filter(|n| *n >= 0)
        .ok_or_else(|| bad("revision required"))?;
    let tx = db.transaction()?;
    let active: Option<String> = tx
        .query_row(
            "SELECT device_id FROM playback WHERE user_id=? AND revision=?",
            params![user, revision],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let target = active.ok_or_else(conflict)?;
    let online: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND user_id=? AND expires_at>? AND last_seen>=?)",params![target,user,now(),now()-60],|r|r.get(0))?;
    if !online {
        return Err(bad("active device is offline"));
    }
    tx.execute("DELETE FROM commands WHERE created_at<=?", [now() - 60])?;
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM commands WHERE user_id=?",
        [user],
        |r| r.get(0),
    )?;
    if count >= 50 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "command queue full",
        ));
    }
    let id = random_id()?;
    tx.execute("INSERT INTO commands(id,user_id,device_id,revision,payload,created_at) VALUES(?,?,?,?,?,?)",params![id,user,target,revision,json!({"type":kind,"value":value}).to_string(),now()])?;
    tx.commit()?;
    Ok(json!({"id":id,"device_id":target,"revision":revision}))
}
