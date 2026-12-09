#!/usr/bin/env python3
"""Hand the newest TestFlight build to every external beta group (the public link's too) and submit it to Beta App
Review. Waits for App Store Connect to finish processing it first.

    testflight-distribute.py --key AuthKey.p8 --key-id ID --issuer ISSUER --notes "What to test" [--since ISO8601]

--since skips builds uploaded before it, so a run right after an upload waits for that upload instead of taking the
previous build. Stdlib only: the JWT is signed with the openssl CLI.
"""
import argparse, base64, json, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
from datetime import datetime

BUNDLE_ID = "dev.freethinkel.commutator"
API = "https://api.appstoreconnect.apple.com/v1"


def b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def der_to_raw(der: bytes) -> bytes:
    """ECDSA DER signature (SEQUENCE { INTEGER r, INTEGER s }) to JWS's raw r||s, 32 bytes each."""
    assert der[0] == 0x30
    i = 2 if der[1] < 0x80 else 2 + (der[1] & 0x7F)
    out = b""
    for _ in range(2):
        assert der[i] == 0x02
        n = der[i + 1]
        out += der[i + 2 : i + 2 + n].lstrip(b"\0").rjust(32, b"\0")
        i += 2 + n
    return out


def token(key: str, key_id: str, issuer: str) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "ES256", "kid": key_id, "typ": "JWT"}).encode())
    body = b64(json.dumps({"iss": issuer, "iat": now, "exp": now + 1200, "aud": "appstoreconnect-v1"}).encode())
    signing = f"{head}.{body}".encode()
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", key], input=signing, capture_output=True, check=True).stdout
    return f"{head}.{body}.{b64(der_to_raw(der))}"


class Api:
    def __init__(self, args):
        self.args = args

    def call(self, method, path, body=None, ok=(), retry_404=0):
        # ponytail: a fresh token per call; 20-minute tokens would need refreshing during the processing wait anyway
        url = path if path.startswith("http") else API + path
        req = urllib.request.Request(url, method=method, data=json.dumps(body).encode() if body else None)
        req.add_header("Authorization", "Bearer " + token(self.args.key, self.args.key_id, self.args.issuer))
        req.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req) as r:
                raw = r.read()
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as e:
            # A build App Store Connect just processed may 404 for a while
            # after it reads VALID.
            if e.code == 404 and retry_404 > 0:
                print(f"{method} {path}: 404, retrying in 30s")
                time.sleep(30)
                return self.call(method, path, body, ok, retry_404 - 1)
            if e.code in ok:
                print(f"{method} {path}: {e.code}, fine: {e.read().decode()[:300]}")
                return None
            sys.exit(f"{method} {path}: {e.code} {e.read().decode()}")

    def get(self, path, **query):
        return self.call("GET", path + "?" + urllib.parse.urlencode(query))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key", required=True)
    p.add_argument("--key-id", required=True)
    p.add_argument("--issuer", required=True)
    p.add_argument("--notes", required=True)
    p.add_argument("--since")
    p.add_argument("--wait-minutes", type=int, default=60)
    args = p.parse_args()
    api = Api(args)
    since = datetime.fromisoformat(args.since.replace("Z", "+00:00")) if args.since else None

    app = api.get("/apps", **{"filter[bundleId]": BUNDLE_ID})["data"][0]["id"]

    deadline = time.time() + args.wait_minutes * 60
    while True:
        builds = api.get("/builds", **{"filter[app]": app, "sort": "-uploadedDate", "limit": 1})["data"]
        build = builds[0] if builds else None
        fresh = build and (not since or datetime.fromisoformat(build["attributes"]["uploadedDate"]) >= since)
        state = build["attributes"]["processingState"] if fresh else "NOT YET LISTED"
        print(f"build {build['attributes']['version'] if fresh else '-'}: {state}", flush=True)
        if state == "VALID":
            break
        if state in ("FAILED", "INVALID"):
            sys.exit(f"build {build['id']} is {state}")
        if time.time() > deadline:
            sys.exit("timed out waiting for App Store Connect to process the build")
        time.sleep(30)
    build_id, number = build["id"], build["attributes"]["version"]

    # "What to Test", which external testers see and Beta App Review requires
    locs = api.get(f"/builds/{build_id}/betaBuildLocalizations")["data"]
    if locs:
        for loc in locs:
            api.call("PATCH", f"/betaBuildLocalizations/{loc['id']}",
                     {"data": {"type": "betaBuildLocalizations", "id": loc["id"], "attributes": {"whatsNew": args.notes}}})
    else:
        api.call("POST", "/betaBuildLocalizations", {"data": {
            "type": "betaBuildLocalizations", "attributes": {"locale": "en-US", "whatsNew": args.notes},
            "relationships": {"build": {"data": {"type": "builds", "id": build_id}}}}})

    groups = api.get("/betaGroups", **{"filter[app]": app, "filter[isInternalGroup]": "false", "limit": 200})["data"]
    if not groups:
        sys.exit("the app has no external beta group")
    # 409/422: already submitted, or a later build of an approved version that needs no review
    api.call("POST", "/betaAppReviewSubmissions", {"data": {
        "type": "betaAppReviewSubmissions",
        "relationships": {"build": {"data": {"type": "builds", "id": build_id}}}}}, ok=(409, 422))
    # From each group's side: the build's own betaGroups relationship began
    # 404ing in December 2026 (build 26, v0.5.6) while the build itself served.
    for g in groups:
        api.call("POST", f"/betaGroups/{g['id']}/relationships/builds",
                 {"data": [{"type": "builds", "id": build_id}]}, retry_404=4)
    names = ", ".join(g["attributes"]["name"] for g in groups)
    print(f"build {number} submitted to Beta App Review and added to: {names}")


if __name__ == "__main__":
    main()
