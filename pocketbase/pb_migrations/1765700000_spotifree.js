// PocketBase >= 0.40.6. Run on a fresh instance; never replace existing users/data.
migrate((app) => {
  const users = app.findCollectionByNameOrId("users");
  if (users.type !== "auth" || app.countRecords(users.id) !== 0) {
    throw new Error("Spotifree setup requires an empty users auth collection; migrate existing accounts separately.");
  }
  users.fields.add(new TextField({
    name: "username", required: true, min: 3, max: 32,
    pattern: "^[A-Za-z0-9_]+$",
  }));
  users.fields.getByName("email").required = false;
  users.fields.getByName("name").max = 100;
  const avatar = users.fields.getByName("avatar");
  avatar.maxSize = 2097152;
  avatar.maxSelect = 1;
  avatar.mimeTypes = ["image/png", "image/jpeg", "image/webp"];
  avatar.protected = true;
  users.addIndex("idx_users_username", true, "username COLLATE NOCASE", "");
  users.listRule = '@request.auth.id != "" && id = @request.auth.id';
  users.viewRule = users.listRule;
  users.createRule = '@request.body.verified:isset = false';
  users.updateRule = users.listRule + ' && @request.body.verified:changed = false';
  users.deleteRule = users.listRule;
  users.manageRule = null;
  users.passwordAuth = { enabled: true, identityFields: ["username"] };
  app.save(users);

  const own = '@request.auth.id != "" && user = @request.auth.id';
  const ownerRules = {
    listRule: own, viewRule: own, createRule: own,
    updateRule: own + " && @request.body.user:changed = false",
    deleteRule: own,
  };
  function relation(name, collectionId) {
    return { type: "relation", name, collectionId, required: true, maxSelect: 1, cascadeDelete: true };
  }
  function text(name, max, required = false) {
    return { type: "text", name, max, required };
  }
  function json(name, maxSize = 2097152) {
    return { type: "json", name, required: true, maxSize };
  }
  function create(name, fields, indexes = [], rules = ownerRules) {
    const collection = new Collection({
      type: "base", name, ...rules,
      fields: [
        relation("user", users.id), ...fields,
        { type: "autodate", name: "created", onCreate: true, onUpdate: false },
        { type: "autodate", name: "updated", onCreate: true, onUpdate: true },
      ],
      indexes,
    });
    app.save(collection);
    return collection;
  }
  for (const [name, metadata] of [
    ["saved_tracks", "track"], ["saved_albums", "album"], ["saved_artists", "artist"],
  ]) {
    create(name, [text("item_id", 200, true), json(metadata)], [
      `CREATE UNIQUE INDEX idx_${name}_user_item ON ${name} (user, item_id)`,
    ]);
  }

  const playlists = create("playlists", [
    text("name", 100, true), text("description", 2000),
    { type: "url", name: "cover_url" },
  ], ["CREATE INDEX idx_playlists_user ON playlists (user)"]);
  const playlistOwner = own + " && playlist.user = @request.auth.id";
  create("playlist_tracks", [
    relation("playlist", playlists.id), text("item_id", 200, true), json("track"),
    { type: "number", name: "position", min: 0, onlyInt: true },
  ], [
    "CREATE UNIQUE INDEX idx_playlist_tracks_item ON playlist_tracks (playlist, item_id)",
    "CREATE INDEX idx_playlist_tracks_position ON playlist_tracks (playlist, position)",
  ], {
    ...ownerRules,
    listRule: playlistOwner, viewRule: playlistOwner,
    createRule: playlistOwner,
    updateRule: playlistOwner + " && @request.body.user:changed = false && @request.body.playlist:changed = false",
  });
  create("history", [text("event_id", 200, true), json("track"),
    { type: "date", name: "played_at", required: true },
  ], [
    "CREATE UNIQUE INDEX idx_history_event ON history (user, event_id)",
    "CREATE INDEX idx_history_time ON history (user, played_at)",
  ]);
  const devices = create("devices", [
    text("device_id", 200, true), text("name", 100),
    { type: "date", name: "last_seen", required: true },
  ], ["CREATE UNIQUE INDEX idx_devices_user_device ON devices (user, device_id)"]);
  // Presence is derived from last_seen, never a stale persisted online flag.
  const playbackRules = {
    listRule: own, viewRule: own,
    createRule: null, updateRule: null, deleteRule: null,
  };
  // ponytail: player writes stay locked until transactional revision/device hooks exist.
  create("playback", [
    { ...relation("device", devices.id), required: false, cascadeDelete: false },
    { type: "number", name: "revision", min: 0, onlyInt: true }, json("state"),
  ], ["CREATE UNIQUE INDEX idx_playback_user ON playback (user)"], playbackRules);
  create("commands", [
    relation("device", devices.id), text("kind", 50, true), json("payload", 65536),
    { type: "select", name: "state", required: true, maxSelect: 1, values: ["pending", "done"] },
  ], ["CREATE INDEX idx_commands_device ON commands (user, device, created)"], playbackRules);
}, () => {
  throw new Error("Automatic rollback disabled: restore a PocketBase backup to avoid deleting account data.");
});
