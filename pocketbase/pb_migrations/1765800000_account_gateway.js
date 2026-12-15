// Additive only. Existing accounts, playlists, lyrics and files stay intact.
migrate((app) => {
  const users = app.findCollectionByNameOrId("users");
  for (const [name, max] of [["avatar_url", 2048], ["avatar_seed", 100]]) {
    if (!users.fields.getByName(name)) users.fields.add(new TextField({ name, max }));
  }
  users.authRule = null;
  // All account REST access goes through Rust. Preserve records and field IDs.
  for (const name of ["users", "saved_tracks", "saved_albums", "saved_artists", "playlists", "playlist_tracks", "history", "devices", "playback", "commands"]) {
    const collection = name === "users" ? users : app.findCollectionByNameOrId(name);
    for (const rule of ["listRule", "viewRule", "createRule", "updateRule", "deleteRule"]) collection[rule] = null;
    app.save(collection);
  }
  let sessions;
  try { sessions = app.findCollectionByNameOrId("account_sessions"); } catch (_) {}
  if (!sessions) {
    const devices = app.findCollectionByNameOrId("devices");
    app.save(new Collection({
      name: "account_sessions", type: "base",
      listRule: null, viewRule: null, createRule: null, updateRule: null, deleteRule: null,
      fields: [
        { type: "relation", name: "user", collectionId: users.id, required: true, maxSelect: 1, cascadeDelete: true },
        { type: "relation", name: "device", collectionId: devices.id, required: true, maxSelect: 1, cascadeDelete: true },
        { type: "text", name: "digest", required: true, max: 64 },
        { type: "date", name: "expires", required: true },
      ],
      indexes: ["CREATE UNIQUE INDEX idx_account_sessions_digest ON account_sessions (digest)"],
    }));
  }
  let attempts;
  try { attempts = app.findCollectionByNameOrId("account_attempts"); } catch (_) {}
  if (!attempts) app.save(new Collection({
    name: "account_attempts", type: "base",
    listRule: null, viewRule: null, createRule: null, updateRule: null, deleteRule: null,
    fields: [{ type: "text", name: "key", required: true, max: 64 },
      { type: "number", name: "start", required: true }, { type: "number", name: "count" }],
    indexes: ["CREATE UNIQUE INDEX idx_account_attempts_key ON account_attempts (key)"],
  }));
}, () => { throw new Error("Automatic rollback disabled; restore a backup instead."); });
