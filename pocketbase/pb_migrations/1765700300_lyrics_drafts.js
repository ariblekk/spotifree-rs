// Draft text stays private; the public lyrics collection is unchanged.
migrate((app) => {
  app.save(new Collection({
    type: "base", name: "lyrics_drafts",
    listRule: null, viewRule: null,
    createRule: null, updateRule: null, deleteRule: null,
    fields: [
      { type: "text", name: "track_id", required: true, max: 64, pattern: "^[A-Za-z0-9]+$" },
      { type: "text", name: "filename", required: true, max: 120, pattern: "^[^/\\\\]+\\.([lL][rR][cC]|[tT][xX][tT])$" },
      { type: "text", name: "text", max: 262144 },
      { type: "autodate", name: "created", onCreate: true, onUpdate: false },
      { type: "autodate", name: "updated", onCreate: true, onUpdate: true },
    ],
    indexes: ["CREATE UNIQUE INDEX idx_lyrics_drafts_track ON lyrics_drafts (track_id)"],
  }));
}, () => {
  throw new Error("Automatic rollback disabled: restore a PocketBase backup instead of deleting drafts.");
});
