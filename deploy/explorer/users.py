"""Manage human Keycloak users from a trusted operator host. Never grant data access here."""
import argparse
import json
import os
import secrets
import urllib.parse
import urllib.request
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["list", "create", "disable", "reset"])
    parser.add_argument("username", nargs="?")
    args = parser.parse_args()
    if args.operation != "list" and not args.username:
        parser.error("username required")
    issuer = os.environ["ISSUER"].rstrip("/")
    base, realm = issuer.rsplit("/realms/", 1)
    if not base.startswith(("https://", "http://127.0.0.1:")) or not realm.isalnum():
        parser.error("expected HTTPS or local Keycloak issuer with a simple realm name")
    data = urllib.parse.urlencode(dict(grant_type="client_credentials",
        client_id=os.environ["MANAGER_ID"], client_secret=Path(os.environ["MANAGER_SECRET_FILE"]).read_text().strip()))
    with urllib.request.urlopen(issuer + "/protocol/openid-connect/token", data.encode(), timeout=10) as response:
        token = json.load(response)["access_token"]

    def users(path="", data=None, method=None):
        request = urllib.request.Request(base + "/admin/realms/" + realm + "/users" + path,
            None if data is None else json.dumps(data).encode(),
            {"Authorization": "Bearer " + token, "Content-Type": "application/json"}, method=method)
        with urllib.request.urlopen(request, timeout=10) as response:
            return json.load(response) if response.status == 200 else None

    if args.operation == "list":
        offset = 0
        while page := users(f"?first={offset}&max=100"):
            for user in page:
                print(user["id"], "enabled" if user["enabled"] else "disabled", user["username"])
            offset += len(page)
        return
    query = "?" + urllib.parse.urlencode(dict(username=args.username, exact="true"))
    password = secrets.token_urlsafe(24)
    credential = dict(type="password", value=password, temporary=True)
    if args.operation == "create":
        users(data=dict(username=args.username, enabled=True, credentials=[credential]))
    user, = users(query)
    path = "/" + user["id"]
    if args.operation == "disable":
        users(path, dict(enabled=False), "PUT")
        users(path + "/logout", method="POST")
        return
    if args.operation == "reset":
        users(path + "/reset-password", credential, "PUT")
        users(path + "/logout", method="POST")
    print(password)


if __name__ == "__main__":
    main()
