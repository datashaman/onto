"""Per-owner run history, freshness limits and scheduled retry state."""
import time


def monitors(db):
    db.execute("""create table if not exists monitors(
        project text primary key, max_hours integer, retry_at text)""")


def setup(db):
    monitors(db)
    if not any(row[1] == "elapsed_ms" for row in db.execute("pragma table_info(refresh_history)")):
        with db:
            db.execute("begin immediate")
            if not any(row[1] == "elapsed_ms" for row in db.execute("pragma table_info(refresh_history)")):
                db.execute("alter table refresh_history add column elapsed_ms integer")


def record(db, key, trigger, outcome, started):
    elapsed = int((time.monotonic()-started)*1000)
    failed = outcome not in ("Succeeded","Stale input")
    db.execute("update schedules set status=? where project=?", ("Failed" if failed else outcome,key))
    db.execute("""insert into refresh_history(project,trigger_kind,outcome,elapsed_ms)
                  values(?,?,?,?)""", (key,trigger,outcome,elapsed))
    db.execute("""delete from refresh_history where rowid in
                (select rowid from refresh_history where project=? order by rowid desc limit -1 offset 20)""", (key,))
    # External engine targets can be partially published. Never replay those builds automatically.
    if failed and trigger == "Scheduled" and not key.startswith("engine-"):
        db.execute("""insert into monitors(project,retry_at) values(?,datetime('now','+5 minutes'))
                      on conflict(project) do update set retry_at=excluded.retry_at""",(key,))
    else:
        db.execute("update monitors set retry_at=null where project=?",(key,))


def expired(db, key):
    return db.execute("""select 1 from snapshots join monitors using(project)
        where project=? and origin <= datetime('now','-'||max_hours||' hours')""",(key,)).fetchone() is not None


def annotate(db, items):
    for item in items:
        if item.get("engine") and not item.get("operate"):
            continue
        key = item["id"]
        views = [name for name, in db.execute("select name from spaces where project=? order by name",(key,))]
        if views:
            item["published"] = views
        if not (item.get("operate") or item.get("connection") or item.get("transform")):
            continue
        item["history"] = [dict(time=t, trigger=trigger, outcome=result, elapsedMs=ms)
            for t,trigger,result,ms in db.execute("""select time,trigger_kind,outcome,elapsed_ms
            from refresh_history where project=? order by rowid desc""",(key,))]
        monitor = db.execute("select max_hours,retry_at from monitors where project=?",(key,)).fetchone()
        if monitor:
            item.update(maxHours=monitor[0], retryAt=monitor[1], expired=expired(db,key))
        if item.get("due"):
            item["overdue"] = bool(db.execute("select ? < datetime('now','-10 minutes')",(item["due"],)).fetchone()[0])
