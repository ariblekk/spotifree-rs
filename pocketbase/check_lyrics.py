"""Run: python pocketbase/check_lyrics.py /path/to/pocketbase[.exe]. Disposable HTTP check."""
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

root = pathlib.Path(__file__).resolve().parent
with tempfile.TemporaryDirectory(prefix="spotifree-lyrics-") as directory:
    # Install only lyrics, without touching an existing account schema.
    migrations = pathlib.Path(directory) / "migrations"
    migrations.mkdir()
    (migrations / "1765700100_lyrics.js").write_bytes(
        (root / "pb_migrations/1765700100_lyrics.js").read_bytes())
    args = [str(pathlib.Path(sys.argv[1]).resolve()), "--dev=false", "--dir", directory,
            "--migrationsDir", str(migrations)]
    subprocess.run([args[0], "migrate", "up", *args[1:]], check=True, capture_output=True)
    subprocess.run([args[0], "superuser", "upsert", "test@example.com", "test-password-123456",
                    *args[1:]], check=True, capture_output=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{sock.getsockname()[1]}"
    base = "http://" + address
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen([args[0], "serve", "--http", address, *args[1:]], stdout=log, stderr=log)
        try:
            def request(path, method="GET", data=None, token="", content_type="application/json"):
                if isinstance(data, dict):
                    data = json.dumps(data).encode()
                headers = {"Content-Type": content_type}
                if token:
                    headers["Authorization"] = "Bearer " + token
                req = urllib.request.Request(base + path, data=data, method=method, headers=headers)
                try:
                    with urllib.request.urlopen(req, timeout=5) as response:
                        return response.status, response.read()
                except urllib.error.HTTPError as error:
                    return error.code, error.read()

            for _ in range(100):
                try:
                    if request("/api/health")[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(.05)
            else:
                raise AssertionError("PocketBase did not start")
            status, body = request("/api/collections/_superusers/auth-with-password", "POST",
                                   {"identity": "test@example.com", "password": "test-password-123456"})
            assert status == 200, body
            token = json.loads(body)["token"]
            update_env = {**os.environ, "POCKETBASE_URL": base,
                          "POCKETBASE_SUPERUSER_EMAIL": "test@example.com",
                          "POCKETBASE_SUPERUSER_PASSWORD": "test-password-123456"}
            def update_collections():
                subprocess.run([sys.executable, str(root / "update_collections.py")],
                               env=update_env, check=True, capture_output=True)
            update_collections()  # Creates missing drafts; updates existing lyrics.
            drafts = "/api/collections/lyrics_drafts/records"
            status, body = request(drafts, "POST", {"track_id": "abc123", "filename": "draft.txt", "text": ""}, token)
            assert status == 200, body
            draft_path = drafts + "/" + json.loads(body)["id"]
            assert request(drafts)[0] in (403, 404), "draft list must stay private"
            assert request(draft_path)[0] in (403, 404)
            assert request(draft_path, "PATCH", {"text": "Private words"})[0] in (400, 403, 404)
            assert request(draft_path, "PATCH", {"text": "Private words"}, token)[0] == 200
            update_collections()
            assert json.loads(request(draft_path, token=token)[1])["text"] == "Private words", "schema update preserves drafts"
            assert request(draft_path)[0] in (403, 404), "repeat update keeps drafts private"
            assert request(draft_path, "DELETE", token=token)[0] == 204
            records = "/api/collections/lyrics/records"
            assert request(records, "POST", {"track_id": "abc123"})[0] in (400, 403)
            def upload(method, path, text):
                boundary = "spotifree-check-boundary"
                parts = []
                for name, value in (("track_id", "abc123"), ("filename", "song.lrc"), ("file", text)):
                    extra = '; filename="song.lrc"\r\nContent-Type: text/plain' if name == "file" else ""
                    parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"{extra}\r\n\r\n{value}\r\n')
                data = ("".join(parts) + f"--{boundary}--\r\n").encode()
                return request(path, method, data, token, "multipart/form-data; boundary=" + boundary)
            status, body = upload("POST", records, "[00:01.00]Hello")
            assert status == 200, body
            record = json.loads(body)
            path = records + "/" + record["id"]
            # Repeat update with live record/file and custom field; IDs and data survive.
            schema_path = "/api/collections/lyrics"
            schema = json.loads(request(schema_path, token=token)[1])
            custom = {"name": "custom_note", "type": "text"}
            assert request(schema_path, "PATCH", {"fields": schema["fields"] + [custom]}, token)[0] == 200
            assert request(path, "PATCH", {"custom_note": "Keep me"}, token)[0] == 200
            update_collections()
            assert json.loads(request(path)[1])["custom_note"] == "Keep me"
            updated_schema = json.loads(request(schema_path, token=token)[1])
            assert updated_schema["id"] == schema["id"]
            assert {f["name"]: f["id"] for f in updated_schema["fields"] if f["name"] != "custom_note"} == {f["name"]: f["id"] for f in schema["fields"]}
            status, body = request("/api/files/lyrics/" + record["id"] + "/" + record["file"])
            assert status == 200 and body == b"[00:01.00]Hello", body
            assert request(records)[0] == 200
            assert request(path, "PATCH", {"filename": "changed.txt"})[0] in (400, 403, 404)
            assert upload("POST", records, "[00:01.00]Duplicate")[0] == 400
            status, body = upload("PATCH", path, "[00:02.00]Replacement")
            assert status == 200, body
            updated = json.loads(body)
            assert request("/api/files/lyrics/" + updated["id"] + "/" + updated["file"])[1] == b"[00:02.00]Replacement"
            assert request(path, "DELETE")[0] in (403, 404)
            assert request(path, "DELETE", token=token)[0] == 204
            assert not json.loads(request(records)[1])["items"]
        finally:
            process.terminate()
            process.wait(timeout=10)
print("PocketBase lyrics: schema update/create/repeat, record/file/custom-field preservation, private drafts and public lyrics CRUD OK")
