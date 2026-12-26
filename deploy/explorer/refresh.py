"""Refresh due projects for enabled owners, using the same checks as manual refresh."""
from contextlib import closing
import sqlite3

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
        with closing(sqlite3.connect(path, timeout=10)) as db:
            if not db.execute("select 1 from sqlite_master where name='schedules'").fetchone():
                continue
            for key, in db.execute("""select project from schedules join projects on id=project
                                      where due<=current_timestamp order by projects.rowid""").fetchall():
                with db:
                    if not db.execute("""update schedules set due=datetime('now','+'||hours||' hours'),
                                      status='Failed' where project=? and due<=current_timestamp""", (key,)).rowcount:
                        continue
                try:
                    projects.projects(issuer, user["id"], dict(operation="refresh", id=key))
                except Exception:
                    # Keep the last snapshot and retry next interval without logging source details.
                    continue


if __name__ == "__main__":
    run(yaml.safe_load(projects.POLICY.read_text())["security"]["issuer"])
