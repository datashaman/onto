"""Refresh due projects for enabled owners, using the same checks as manual refresh."""
from contextlib import closing
import sqlite3
import sys

import yaml

import projects
import users
import workspaces


def run(issuer):
    for user in users.accounts(users.directory()):
        if not user["enabled"] or user.get("serviceAccountClientId"):
            continue
        owner = workspaces.identity(issuer, user["id"])
        path = projects.ROOT / (owner + ".sqlite")
        if not path.is_file():
            continue
        try:
            refresh_owner(issuer, user["id"], path)
        except sqlite3.Error as error:
            print("Owner database unavailable", owner, type(error).__name__, file=sys.stderr)


def refresh_owner(issuer, subject, path):
    with closing(sqlite3.connect(path, timeout=10)) as db:
        if not db.execute("select 1 from sqlite_master where name='schedules'").fetchone():
            return
        for key, in db.execute("""select project from schedules left join projects on id=project
                                  where due<=current_timestamp and (id is not null or project like 'engine-%')
                                  order by projects.rowid""").fetchall():
            with db:
                if not db.execute("""update schedules set due=datetime('now','+'||hours||' hours'),
                                  status='Failed' where project=? and due<=current_timestamp""", (key,)).rowcount:
                    continue
            try:
                projects.projects(issuer, subject, dict(operation="refresh", id=key), scheduled=True)
            except Exception:
                # Keep the last snapshot and retry next interval without logging source details.
                continue


if __name__ == "__main__":
    run(yaml.safe_load(projects.POLICY.read_text())["security"]["issuer"])
