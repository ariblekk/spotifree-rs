"""Run: python pocketbase/check_schema.py /path/to/pocketbase[.exe]. No server needed."""
from contextlib import closing
import json
import pathlib
import sqlite3
import subprocess
import sys
import tempfile

root = pathlib.Path(__file__).resolve().parent
names = {
    "users", "saved_tracks", "saved_albums", "saved_artists", "playlists",
    "playlist_tracks", "history", "devices", "playback", "commands", "lyrics", "lyrics_drafts", "account_sessions", "account_attempts",
}
with tempfile.TemporaryDirectory(prefix="spotifree-pb-") as directory:
    command = [sys.argv[1], "migrate", "up", "--dev=false", "--dir", directory,
               "--migrationsDir", str(root / "pb_migrations")]
    subprocess.run(command, check=True, capture_output=True)
    # Dashboard JSON uses PocketBase's same collection importer; validate it too.
    import_dir = pathlib.Path(directory) / "import_migrations"
    import_dir.mkdir()
    schema = (root / "collections.json").read_text(encoding="utf-8")
    exported = json.loads(schema)
    assert {item["name"] for item in exported} == names
    assert all("secret" not in item for item in exported)
    (import_dir / "1765700000_import.js").write_text(
        "migrate((app) => { app.importCollections(" + schema + ", false); });",
        encoding="utf-8",
    )
    subprocess.run([sys.argv[1], "migrate", "up", "--dev=false", "--dir",
                    str(pathlib.Path(directory) / "import_data"), "--migrationsDir",
                    str(import_dir)], check=True, capture_output=True)
    # Repeated startup must not recreate collections or reset data.
    subprocess.run(command, check=True, capture_output=True)
    with closing(sqlite3.connect(pathlib.Path(directory) / "data.db")) as db:
        db.row_factory = sqlite3.Row
        collections = {row["name"]: dict(row) for row in db.execute("SELECT * FROM _collections")}
        assert names <= collections.keys()
        for name in names:
            row = collections[name]
            fields = {f["name"]: f for f in json.loads(row["fields"])}
            if name in {"account_sessions", "account_attempts"}:
                assert all(row[key] is None for key in ("listRule", "viewRule", "createRule", "updateRule", "deleteRule"))
                continue
            assert {"created", "updated"} <= fields.keys(), name
            if name == "lyrics_drafts":
                assert all(row[key] is None for key in ("listRule", "viewRule", "createRule", "updateRule", "deleteRule"))
                assert fields["text"]["max"] == 262144
                assert any("UNIQUE INDEX" in i and "(track_id)" in i for i in json.loads(row["indexes"]))
                continue
            if name == "lyrics":
                assert row["listRule"] == row["viewRule"] == ""
                assert all(row[key] is None for key in ("createRule", "updateRule", "deleteRule"))
                assert fields["track_id"]["required"] and fields["track_id"]["max"] == 64
                assert fields["file"]["required"] and fields["file"]["maxSelect"] == 1
                assert fields["file"]["maxSize"] == 262144
                assert fields["file"]["mimeTypes"] == ["text/plain"]
                assert not fields["file"]["protected"]
                assert any("UNIQUE INDEX" in i and "(track_id)" in i for i in json.loads(row["indexes"]))
                continue
            assert all(row[key] is None for key in ("listRule", "viewRule", "createRule", "updateRule", "deleteRule")), name
            if name == "users":
                assert not fields["email"]["required"]
                assert fields["avatar"]["protected"]
                assert json.loads(row["options"])["passwordAuth"]["identityFields"] == ["username"]
                assert json.loads(row["options"])["authRule"] is None
                assert any("COLLATE NOCASE" in i for i in json.loads(row["indexes"]))
            else:
                assert fields["user"]["collectionId"] == collections["users"]["id"]
                if name in {"playback", "commands"}:
                    assert all(row[key] is None for key in ("createRule", "updateRule", "deleteRule"))
            if name == "playlist_tracks":
                assert fields["playlist"]["collectionId"] == collections["playlists"]["id"]
            if name in {"playback", "commands"}:
                assert fields["device"]["collectionId"] == collections["devices"]["id"]
        assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
print("PocketBase schema: 14 collections, private account rules, lyrics files, indexes and repeat migration OK")
