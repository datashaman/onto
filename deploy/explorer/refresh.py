"""Refresh due projects for enabled owners, using the same checks as manual refresh."""
from contextlib import closing
from graphlib import TopologicalSorter
import sqlite3
import sys

import yaml

import operations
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
        operations.monitors(db)
        due = {row[0] for row in db.execute("""select project from schedules left join monitors using(project)
                    where due<=current_timestamp or retry_at<=current_timestamp""")}
        if not due:
            return
        graph = TopologicalSorter()
        for project, source in db.execute("select project,input from transforms"):
            graph.add(project,source)
        for key in due:
            graph.add(key)
        for key in graph.static_order():
            if key not in due:
                continue
            with db:
                db.execute("begin immediate")
                trigger = "Scheduled"
                if not db.execute("""update schedules set due=datetime('now','+'||hours||' hours'),
                                  status='Failed' where project=? and due<=current_timestamp""", (key,)).rowcount:
                    if not db.execute("""update monitors set retry_at=null where project=?
                            and retry_at<=current_timestamp and project in (select project from schedules)""",(key,)).rowcount:
                        continue
                    trigger = "Retry"
                else:
                    db.execute("update monitors set retry_at=null where project=?", (key,))
            try:
                projects.projects(issuer, subject, dict(operation="refresh", id=key), scheduled=trigger)
            except Exception as error:
                print("Refresh failed", key, type(error).__name__, file=sys.stderr)


if __name__ == "__main__":
    run(yaml.safe_load(projects.POLICY.read_text())["security"]["issuer"])
