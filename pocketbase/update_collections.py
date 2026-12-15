"""Update lyrics schemas in running PocketBase without deleting collections or records."""
import argparse
import copy
import json
import os
from pathlib import Path
import sys
import urllib.error
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parent


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError("PocketBase redirected request; configure its direct URL instead.")


def settings(env_file):
    values = {}
    if env_file.exists():
        for line in env_file.read_text(encoding="utf-8-sig").splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            key, separator, value = line.removeprefix("export ").partition("=")
            if separator:
                value = value.strip()
                if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                    value = value[1:-1]
                values[key.strip()] = value
    values.update(os.environ)
    return values


def merge_schema(desired, existing):
    """Keep live field IDs and custom fields/indexes; reject incompatible types."""
    if existing.get("type") != desired["type"]:
        raise RuntimeError(f"{desired['name']}: collection type differs; no update applied.")
    fields = copy.deepcopy(existing["fields"])
    for field in desired["fields"]:
        current = next((item for item in fields if item["name"] == field["name"]), None)
        if current is None:
            fields.append({key: value for key, value in field.items() if key != "id"})
        else:
            if current["type"] != field["type"]:
                raise RuntimeError(f"{desired['name']}.{field['name']}: field type differs; no update applied.")
            current.update({key: value for key, value in field.items() if key not in ("id", "system")})
    return {
        "fields": fields,
        "indexes": list(dict.fromkeys(existing.get("indexes", []) + desired.get("indexes", []))),
        **{key: desired[key] for key in ("listRule", "viewRule", "createRule", "updateRule", "deleteRule")},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env-file", type=Path, default=ROOT.parent / ".env",
                        help="Backend .env (default: repository .env); environment variables take priority.")
    args = parser.parse_args()
    config = settings(args.env_file)
    keys = ("POCKETBASE_URL", "POCKETBASE_SUPERUSER_EMAIL", "POCKETBASE_SUPERUSER_PASSWORD")
    missing = [key for key in keys if not config.get(key)]
    if missing:
        raise RuntimeError("Missing configuration: " + ", ".join(missing))
    base = config[keys[0]].rstrip("/")
    url = urllib.parse.urlsplit(base)
    if url.username or url.password or url.query or url.fragment or not url.hostname:
        raise RuntimeError("POCKETBASE_URL must be server URL without credentials, query or fragment.")
    if url.scheme != "https" and not (url.scheme == "http" and url.hostname in ("localhost", "127.0.0.1", "::1")):
        raise RuntimeError("Use HTTPS for remote PocketBase; HTTP allowed only on loopback.")
    opener = urllib.request.build_opener(NoRedirect())

    def request(method, path, body=None, token=""):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = urllib.request.Request(base + path, method=method, headers=headers,
                                     data=json.dumps(body).encode() if body is not None else None)
        try:
            with opener.open(req, timeout=30) as response:
                data = response.read()
                return json.loads(data) if data else None
        except urllib.error.HTTPError as error:
            if error.code == 404 and method == "GET":
                return None
            raise RuntimeError(f"PocketBase {method} {path}: HTTP {error.code}. Check credentials, permissions and schema compatibility.") from None

    auth = request("POST", "/api/collections/_superusers/auth-with-password",
                   {"identity": config[keys[1]], "password": config[keys[2]]})
    token = auth["token"]
    plans = []
    collections = json.loads((ROOT / "collections.json").read_text(encoding="utf-8"))
    for name in ("lyrics", "lyrics_drafts"):
        desired = next((item for item in collections if item["name"] == name), None)
        if desired is None:
            raise RuntimeError(f"Missing {name} in pocketbase/collections.json")
        path = "/api/collections/" + desired["name"]
        existing = request("GET", path, token=token)
        if existing is None:
            body = {key: value for key, value in desired.items() if key != "id"}
            plans.append(("POST", "/api/collections", body, desired["name"]))
        else:
            plans.append(("PATCH", path, merge_schema(desired, existing), desired["name"]))
    # ponytail: schema requests are sequential; rerun safely if connection drops between collections.
    for method, path, body, name in plans:
        request(method, path, body, token)
        print(f"{name}: {'created' if method == 'POST' else 'updated'}")
    print("Done. Existing records/files and unrelated collections preserved.")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, ValueError, KeyError) as error:
        print(f"Update failed: {error}", file=sys.stderr)
        sys.exit(1)
