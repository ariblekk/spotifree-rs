// Independent of account collections; safe to install alone on an existing instance.
migrate((app) => {
  app.save(new Collection({
    type: "base", name: "lyrics",
    // Published lyrics are public; only superusers may write or upload.
    listRule: "", viewRule: "",
    createRule: null, updateRule: null, deleteRule: null,
    fields: [
      { type: "text", name: "track_id", required: true, max: 64, pattern: "^[A-Za-z0-9]+$" },
      { type: "text", name: "filename", required: true, max: 120, pattern: "^[^/\\\\]+\\.([lL][rR][cC]|[tT][xX][tT])$" },
      { type: "file", name: "file", required: true, maxSelect: 1, maxSize: 262144,
        mimeTypes: ["text/plain"], protected: false },
      { type: "autodate", name: "created", onCreate: true, onUpdate: false },
      { type: "autodate", name: "updated", onCreate: true, onUpdate: true },
    ],
    indexes: ["CREATE UNIQUE INDEX idx_lyrics_track ON lyrics (track_id)"],
  }));
}, () => {
  throw new Error("Automatic rollback disabled: restore a PocketBase backup instead of deleting uploaded lyrics.");
});
