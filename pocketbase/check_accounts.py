"""Disposable end-to-end gateway check. python pocketbase/check_accounts.py /path/to/pocketbase"""
import base64
import concurrent.futures
import json
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

root = pathlib.Path(__file__).resolve().parent
with tempfile.TemporaryDirectory(prefix="spotifree-accounts-") as directory:
    args = [str(pathlib.Path(sys.argv[1]).resolve()), "--dev=false", "--dir", directory,
            "--migrationsDir", str(root / "pb_migrations"), "--hooksDir", str(root / "pb_hooks")]
    subprocess.run([args[0], "migrate", "up", *args[1:]], check=True, capture_output=True)
    subprocess.run([args[0], "migrate", "up", *args[1:]], check=True, capture_output=True)
    subprocess.run([args[0], "superuser", "upsert", "test@example.com", "test-password-123456", *args[1:]], check=True, capture_output=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = f"127.0.0.1:{sock.getsockname()[1]}"
    base = "http://" + address
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen([args[0], "serve", "--http", address, *args[1:]], stdout=log, stderr=log)
        try:
            admin = ""
            def request(path, method="GET", data=None, token="", gateway=True):
                headers = {"Content-Type": "application/octet-stream" if isinstance(data, bytes) else "application/json"}
                if not isinstance(data, bytes) and data is not None:
                    data = json.dumps(data).encode()
                if gateway:
                    path = "/api/blexsy" + path
                    headers.update({"Authorization": "Bearer " + admin, "X-Account-Token": token, "X-Account-IP": "127.0.0.1"})
                req = urllib.request.Request(base + path, data=data, method=method, headers=headers)
                try:
                    with urllib.request.urlopen(req, timeout=10) as response:
                        content = response.read()
                        return response.status, json.loads(content) if "json" in response.headers.get("Content-Type", "") else content
                except urllib.error.HTTPError as error:
                    return error.code, error.read().decode()
            for _ in range(100):
                try:
                    if request("/api/health", gateway=False)[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(.05)
            else:
                raise AssertionError("PocketBase did not start")
            status, body = request("/api/collections/_superusers/auth-with-password", "POST", {"identity": "test@example.com", "password": "test-password-123456"}, gateway=False)
            assert status == 200, body
            admin = body["token"]
            def ok(path, method="GET", data=None, token=""):
                status, body = request(path, method, data, token)
                assert status == 200, (path, status, body)
                return body
            assert request("/api/collections/users/records", "POST", {"username": "bypass", "password": "password-123456", "passwordConfirm": "password-123456"}, gateway=False)[0] in (400, 403)
            assert request("/api/blexsy/v1/me", gateway=False)[0] in (401, 403)
            credentials = {"username": "alice", "password": "password-123456", "device_name": "Phone"}
            alice = ok("/v1/auth/register", "POST", credentials)
            token = alice["token"]
            assert ok("/v1/me", token=token)["username"] == "alice"
            assert request("/api/collections/users/auth-with-password", "POST", {"identity": "alice", "password": credentials["password"]}, gateway=False)[0] in (400, 403)
            assert request("/v1/me")[0] == 401
            assert request("/v1/me", token=admin)[0] == 401
            optional = ok("/v1/me", "PATCH", {"avatar_seed": "alice-seed", "avatar_url": "https://example.com/avatar.png"}, token)
            assert optional["avatar_seed"] == "alice-seed" and optional["avatar_url"] == "https://example.com/avatar.png"
            assert ok("/v1/me", "PATCH", {"avatar_seed": None, "avatar_url": None}, token)["avatar_url"] is None
            assert request("/v1/me/tracks?limit=101", token=token)[0] == 400
            assert request("/v1/me", "PATCH", {"name": "é" * 51}, token)[0] == 400
            assert ok("/v1/me", "PATCH", {"name": "Alice Edited"}, token)["name"] == "Alice Edited"
            assert request("/v1/me", "PATCH", {"name": " "}, token)[0] == 400
            png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWQAAAABJRU5ErkJggg==")
            assert ok("/v1/me/avatar", "PUT", png, token)["avatar_url"] == "/v1/me/avatar"
            assert ok("/v1/me/avatar", token=token) == png
            assert request("/v1/me/avatar", "PUT", b"<svg/>", token)[0] == 400
            assert ok("/v1/me/avatar", "DELETE", token=token)["avatar_url"] is None
            value = {"id": "23NgAzXBCwZdtwBn5hQzD5", "name": "Song", "artists": ["Singer"]}
            ok("/v1/me/tracks", "PUT", {"track": value}, token)
            ok("/v1/me/tracks", "PUT", {"track": value}, token)
            assert len(ok("/v1/me/tracks", token=token)["items"]) == 1
            playlist = ok("/v1/me/playlists", "POST", {"name": "Mix"}, token)
            path = "/v1/me/playlists/" + playlist["id"]
            ok(path + "/tracks", "POST", {"track": value}, token)
            assert ok(path, token=token)["items"][0]["track"]["name"] == "Song"
            bob = ok("/v1/auth/register", "POST", {**credentials, "username": "bob"})
            assert request(path, token=bob["token"])[0] == 404
            assert request("/v1/me/avatar", token=bob["token"])[0] == 404
            ok("/v1/me/history", "POST", {"event_id": "event1", "track": value}, token)
            ok("/v1/me/history", "POST", {"event_id": "event1", "track": value}, token)
            assert ok("/v1/me/history", token=token)["total"] == 1
            assert ok("/v1/me/stats", token=token)["total_plays"] == 1
            pc = ok("/v1/auth/login", "POST", {**credentials, "device_name": "PC"})
            player = ok("/v1/me/player", "PUT", {"revision": 0, "state": {"track": value, "playing": True}}, token)
            assert request("/v1/me/player", "PUT", {"revision": 0, "state": {"playing": False}}, token)[0] == 409
            assert request("/v1/me/player", "PUT", {"revision": 1, "state": {"playing": False}}, pc["token"])[0] == 409
            player = ok("/v1/me/player/device", "PUT", {"revision": 1, "device_id": pc["device_id"]}, token)
            player = ok("/v1/me/player/playing", "PUT", {"revision": 2, "device_id": pc["device_id"], "playing": False}, token)
            assert player["device_id"] == pc["device_id"] and not player["state"]["playing"]
            def compete(_):
                return request("/v1/me/player/playing", "PUT", {"revision": 3, "device_id": pc["device_id"], "playing": True}, token)[0]
            with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
                assert sorted(pool.map(compete, range(2))) == [200, 409]
            player = ok("/v1/me/player/selection", "PUT", {"revision": 4, "device_id": pc["device_id"], "track": value, "queue": []}, token)
            assert player["state"]["selection"]
            player = ok("/v1/me/player/remote", "PUT", {"revision": 5, "device_id": pc["device_id"], "queue": [value]}, token)
            assert player["state"]["remote_queue"] and len(player["state"]["queue"]) == 1
            assert len(ok("/v1/me/devices", token=token)["items"]) == 2
            ok("/v1/me/devices/" + pc["device_id"], "PATCH", {"name": "Desktop"}, token)
            second = {**value, "id": "4uLU6hMCjMI75M1A2tKUQC", "name": "Second"}
            ok(path + "/tracks", "POST", {"track": second}, token)
            ok(path + "/tracks/reorder", "PUT", {"range_start": 0, "insert_before": 2}, token)
            assert ok(path, token=token)["items"][0]["track"]["name"] == "Second"
            for kind in ("album", "artist"):
                ok("/v1/me/" + kind + "s", "PUT", {kind: value}, token)
                assert len(ok("/v1/me/" + kind + "s", token=token)["items"]) == 1
                ok("/v1/me/" + kind + "s", "DELETE", {"id": value["id"]}, token)
            assert request("/v1/me/player/commands", token=token)[0] == 410
            assert b"event: sync" in ok("/v1/me/events", token=token)
            assert ok("/v1/me/export", token=token)["profile"]["name"] == "Alice Edited"
            assert playlist["id"] == ok(path, token=token)["id"]
            ok("/v1/me/password", "PATCH", {"current_password": credentials["password"], "new_password": "new-password-123456"}, token)
            assert request("/v1/me", token=pc["token"])[0] == 401
            ok("/v1/auth/logout", "POST", {}, token)
            assert request("/v1/me", token=token)[0] == 401
            ok("/v1/me", "DELETE", {"password": credentials["password"]}, bob["token"])
            assert request("/v1/me", token=bob["token"])[0] == 401
            for _ in range(10):
                assert request("/v1/auth/login", "POST", {**credentials, "username": "unknown", "password": "wrong-password"})[0] == 401
            assert request("/v1/auth/login", "POST", {**credentials, "username": "unknown", "password": "wrong-password"})[0] == 429
            print("Account gateway: auth, profile, avatar, library, playlist, history, isolation, atomic player, SSE snapshot, revocation and rate limits OK")
        except BaseException:
            log.seek(0)
            print(log.read().decode(errors="replace"))
            raise
        finally:
            process.terminate()
            process.wait(timeout=10)
