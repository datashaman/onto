use super::*;
use sqlx::{Connection, PgPool, SqlitePool, sqlite::SqliteConnectOptions};
use std::path::Path;

#[derive(Clone)]
pub enum Store {
    Replay(Box<Store>, i64),
    Shared(Arc<security::Scope>),
    Postgres(PgPool),
    Local(SqlitePool),
}

// The advisory lock serialises concurrent first-time setup (parallel tests, parallel CLIs).
const SCHEMA: &str = r#"
SELECT pg_advisory_xact_lock(7262);
-- Take temporal::locked!'s publication lock before trigger DDL can block an in-flight edit.
SELECT pg_advisory_xact_lock(7263);
CREATE TABLE IF NOT EXISTS edits (
    id      bigserial PRIMARY KEY,
    ts      timestamptz NOT NULL DEFAULT now(),
    actor   text NOT NULL,
    purpose text NOT NULL,
    reason  text NOT NULL CHECK (reason <> ''),
    action  text NOT NULL,
    object  text NOT NULL,
    key     text NOT NULL,
    before  jsonb NOT NULL,
    after   jsonb NOT NULL
);
CREATE INDEX IF NOT EXISTS edits_object_key ON edits (object, key, id);
CREATE OR REPLACE FUNCTION edits_append_only() RETURNS trigger LANGUAGE plpgsql AS
    $$ BEGIN RAISE EXCEPTION 'edits is append-only'; END $$;
CREATE OR REPLACE TRIGGER edits_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON edits
    FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only();
-- One row per identifier field a successful local read evaluated.
CREATE TABLE IF NOT EXISTS audit (
    id            bigserial PRIMARY KEY,
    ts            timestamptz NOT NULL DEFAULT now(),
    actor         text NOT NULL,
    purpose       text NOT NULL,
    justification text NOT NULL,
    field         text NOT NULL
);
CREATE OR REPLACE TRIGGER audit_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON audit
    FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only();
"#;

// Called under the edit table's schema lock. Backfill and trigger installation commit together.
pub async fn project_edits(conn: &mut sqlx::PgConnection, shared: bool) -> Result<()> {
    let (log, table, scope, new_scope) = if shared {
        ("onto_edits", "onto_current_edits", "dataset,tenant,", "NEW.dataset,NEW.tenant,")
    } else {
        ("edits", "current_edits", "", "")
    };
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        DO $$ BEGIN
            IF to_regclass('{table}') IS NULL THEN
                CREATE TABLE {table} AS
                    SELECT DISTINCT ON ({scope}e.object,e.key,f.key)
                        {scope}e.object,e.key,f.key AS field,f.value,e.id AS edit_id
                    FROM {log} e CROSS JOIN LATERAL jsonb_each(e.after) f
                    ORDER BY {scope}e.object,e.key,f.key,e.id DESC;
                ALTER TABLE {table} ADD PRIMARY KEY ({scope}object,key,field);
            END IF;
        END $$;
        CREATE OR REPLACE FUNCTION update_{table}() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            INSERT INTO {table} ({scope}object,key,field,value,edit_id)
            SELECT {new_scope}NEW.object,NEW.key,f.key,f.value,NEW.id FROM jsonb_each(NEW.after) f
            ON CONFLICT ({scope}object,key,field) DO UPDATE
                SET value=excluded.value, edit_id=excluded.edit_id
                WHERE excluded.edit_id > {table}.edit_id;
            RETURN NEW;
        END $$;
        CREATE OR REPLACE TRIGGER update_{table} AFTER INSERT ON {log}
            FOR EACH ROW EXECUTE FUNCTION update_{table}();
    "#))).execute(conn).await?;
    Ok(())
}

pub async fn connect(url: &str) -> Result<Store> {
    let pool = PgPool::connect(url).await?;
    #[cfg(test)]
    {
        let db: String = sqlx::query_scalar("SELECT current_database()").fetch_one(&pool).await?;
        check_test_database(&db, std::env::var("DATABASE_URL").ok().as_deref())?;
    }
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
    project_edits(&mut tx, false).await?;
    sqlx::raw_sql(activity::SCHEMA).execute(&mut *tx).await?;
    sqlx::raw_sql(temporal::SCHEMA).execute(&mut *tx).await?;
    sqlx::raw_sql(
        "CREATE OR REPLACE TRIGGER batch_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_batch_edits
        FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only();
        CREATE OR REPLACE TRIGGER identities_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_identity_log
        FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only();
        CREATE OR REPLACE TRIGGER versions_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_versions
        FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only();
        CREATE OR REPLACE TRIGGER decisions_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_decisions
        FOR EACH STATEMENT EXECUTE FUNCTION edits_append_only()",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Store::Postgres(pool))
}

pub async fn open() -> Result<Store> {
    open_with_location(true).await
}

pub async fn open_with_location(show: bool) -> Result<Store> {
    let store = match std::env::var(if cfg!(test) { "TEST_DATABASE_URL" } else { "DATABASE_URL" }) {
        Ok(url) => {
            if show {
                let opts = url.parse::<sqlx::postgres::PgConnectOptions>()?;
                eprintln!(
                    "PostgreSQL at {}:{}/{}",
                    opts.get_socket().and_then(|s| s.to_str()).unwrap_or(opts.get_host()),
                    opts.get_port(),
                    opts.get_database().unwrap_or(opts.get_username())
                );
            }
            connect(&url).await
        }
        Err(std::env::VarError::NotPresent) => {
            let dir = std::env::current_dir()?.join(".onto");
            std::fs::create_dir_all(&dir)?;
            let path = sqlite_path(&dir)?;
            if show { eprintln!("SQLite at {}", path.display()); }
            local(&path).await
        }
        Err(e) => Err(e.into()),
    }?;
    store.import_audit_log(Path::new("audit.log")).await?;
    Ok(store)
}

fn sqlite_path(dir: &Path) -> Result<std::path::PathBuf> {
    let path = dir.join("edits.sqlite");
    if dir.is_symlink() || path.is_symlink() || path.metadata().is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) != 1) {
        return Err("refusing a linked SQLite edit store".into());
    }
    Ok(path)
}

const SQLITE_TABLE: &str = "
    CREATE TABLE IF NOT EXISTS current_edits(
        object TEXT NOT NULL, key TEXT NOT NULL, field TEXT NOT NULL, edit_id INTEGER NOT NULL,
        PRIMARY KEY(object,key,field)
    ) WITHOUT ROWID;";

const SQLITE_PROJECT: &str = "
    INSERT OR IGNORE INTO current_edits
        SELECT e.object,e.key,f.key,max(e.id) FROM edits e, json_each(e.after) f GROUP BY e.object,e.key,f.key;
    CREATE TRIGGER IF NOT EXISTS project_edit AFTER INSERT ON edits BEGIN
        INSERT INTO current_edits SELECT NEW.object,NEW.key,f.key,NEW.id FROM json_each(NEW.after) f WHERE true
        ON CONFLICT(object,key,field) DO UPDATE SET edit_id=max(edit_id,excluded.edit_id);
    END;";

pub async fn local(path: &Path) -> Result<Store> {
    let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(path).create_if_missing(true)).await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS edits (
        id INTEGER PRIMARY KEY, ts TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        actor TEXT NOT NULL, purpose TEXT NOT NULL, reason TEXT NOT NULL CHECK(reason <> ''),
        action TEXT NOT NULL, object TEXT NOT NULL, key TEXT NOT NULL,
        before TEXT NOT NULL, after TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS edits_object_key ON edits(object, key, id);
    CREATE TRIGGER IF NOT EXISTS no_update BEFORE UPDATE ON edits BEGIN SELECT RAISE(ABORT, 'edits is append-only'); END;
    CREATE TRIGGER IF NOT EXISTS no_delete BEFORE DELETE ON edits BEGIN SELECT RAISE(ABORT, 'edits is append-only'); END;
    CREATE TABLE IF NOT EXISTS audit (
        id INTEGER PRIMARY KEY, ts TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        actor TEXT NOT NULL, purpose TEXT NOT NULL, justification TEXT NOT NULL, field TEXT NOT NULL
    );
    CREATE TRIGGER IF NOT EXISTS audit_no_update BEFORE UPDATE ON audit BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
    CREATE TRIGGER IF NOT EXISTS audit_no_delete BEFORE DELETE ON audit BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;",
    )
    .execute(&pool)
    .await?;
    sqlx::raw_sql(activity::SCHEMA).execute(&pool).await?;
    sqlx::raw_sql(temporal::SCHEMA).execute(&pool).await?;
    sqlx::raw_sql("CREATE TRIGGER IF NOT EXISTS batch_no_update BEFORE UPDATE ON onto_batch_edits BEGIN SELECT RAISE(ABORT, 'batch members are append-only'); END;
        CREATE TRIGGER IF NOT EXISTS batch_no_delete BEFORE DELETE ON onto_batch_edits BEGIN SELECT RAISE(ABORT, 'batch members are append-only'); END;
        CREATE TRIGGER IF NOT EXISTS decisions_no_update BEFORE UPDATE ON onto_decisions BEGIN SELECT RAISE(ABORT, 'decisions are append-only'); END;
        CREATE TRIGGER IF NOT EXISTS decisions_no_delete BEFORE DELETE ON onto_decisions BEGIN SELECT RAISE(ABORT, 'decisions are append-only'); END;
        CREATE TRIGGER IF NOT EXISTS identity_no_update BEFORE UPDATE ON onto_identity_log BEGIN SELECT RAISE(ABORT, 'append only'); END;
        CREATE TRIGGER IF NOT EXISTS identity_no_delete BEFORE DELETE ON onto_identity_log BEGIN SELECT RAISE(ABORT, 'append only'); END;
        CREATE TRIGGER IF NOT EXISTS versions_no_update BEFORE UPDATE ON onto_versions BEGIN SELECT RAISE(ABORT, 'versions are append-only'); END;
        CREATE TRIGGER IF NOT EXISTS versions_no_delete BEFORE DELETE ON onto_versions BEGIN SELECT RAISE(ABORT, 'versions are append-only'); END;")
        .execute(&pool).await?;
    // Keep pointers to whole edits so SQLite never converts large JSON integers to floats.
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='current_edits')")
        .fetch_one(&pool).await? {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::raw_sql(SQLITE_TABLE).execute(&mut *tx).await?;
        sqlx::raw_sql(SQLITE_PROJECT).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(Store::Local(pool))
}

pub async fn projection(o: &Ontology, args: &[&str]) -> Result<()> {
    let [op @ ("check" | "rebuild"), scope @ ..] = args else {
        return Err("usage: onto projection <check|rebuild> [dataset tenant] or onto projection check --all-tenants".into());
    };
    let rebuild = *op == "rebuild";
    let valid = match (&o.security, scope) {
        (Some(sec), ["--all-tenants"]) if !rebuild => {
            let pool = PgPool::connect_with(security::edit_options()?).await?;
            pg_projection(&pool, Some((&sec.dataset, None, &o.revision)), false).await?
        }
        (Some(sec), [dataset, tenant]) => {
            let pool = security::operator_db(sec, dataset, tenant).await?;
            pg_projection(&pool, Some((dataset, Some(tenant), &o.revision)), rebuild).await?
        }
        (None, []) => match std::env::var("DATABASE_URL") {
            Ok(url) => pg_projection(&PgPool::connect(&url).await?, None, rebuild).await?,
            Err(std::env::VarError::NotPresent) => sqlite_projection(rebuild).await?,
            Err(e) => return Err(e.into()),
        },
        _ => return Err("use dataset and tenant only for shared projects, where both are required".into()),
    };
    if !valid { return Err("current edits disagree with history or the projection trigger is inactive".into()); }
    println!("Current edits verified");
    Ok(())
}

async fn sqlite_projection(rebuild: bool) -> Result<bool> {
    let path = sqlite_path(Path::new(".onto"))?;
    let options = SqliteConnectOptions::new().filename(path).read_only(!rebuild);
    let mut db = sqlx::SqliteConnection::connect_with(&options).await?;
    let mut tx = db.begin_with(if rebuild { "BEGIN IMMEDIATE" } else { "BEGIN" }).await?;
    if rebuild {
        sqlx::raw_sql(SQLITE_TABLE).execute(&mut *tx).await?;
        sqlx::raw_sql("DROP TRIGGER IF EXISTS project_edit; DELETE FROM current_edits;").execute(&mut *tx).await?;
        sqlx::raw_sql(SQLITE_PROJECT).execute(&mut *tx).await?;
    }
    let valid: bool = sqlx::query_scalar("
        WITH expected AS (SELECT e.object,e.key,f.key AS field,max(e.id) AS edit_id
            FROM edits e, json_each(e.after) f GROUP BY e.object,e.key,f.key)
        SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='project_edit' AND tbl_name='edits')
            AND NOT EXISTS(SELECT * FROM expected EXCEPT SELECT * FROM current_edits)
            AND NOT EXISTS(SELECT * FROM current_edits EXCEPT SELECT * FROM expected)")
        .fetch_one(&mut *tx).await?;
    if valid { tx.commit().await?; }
    Ok(valid)
}

async fn pg_projection(pool: &PgPool, scope: Option<(&str, Option<&str>, &str)>, rebuild: bool) -> Result<bool> {
    if rebuild && matches!(scope, Some((_, None, _))) {
        return Err("shared rebuild requires a tenant".into());
    }
    let mut tx = pool.begin().await?;
    if !rebuild && let Some((_, _, revision)) = scope {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
        if !security::active_policy(&mut tx, revision).await? {
            return Err("configured ontology.yaml differs from the active policy".into());
        }
    }
    let scope = scope.map(|(dataset, tenant, _)| (dataset, tenant));
    let (log, table, columns, filter) = if scope.is_some() {
        ("onto_edits", "onto_current_edits", "dataset,tenant,", "WHERE dataset=$1 AND ($2::text IS NULL OR tenant=$2)")
    } else {
        ("edits", "current_edits", "", "")
    };
    let expected = format!("SELECT DISTINCT ON ({columns}e.object,e.key,f.key)
        {columns}e.object,e.key,f.key AS field,f.value,e.id AS edit_id
        FROM {log} e CROSS JOIN LATERAL jsonb_each(e.after) f {filter}
        ORDER BY {columns}e.object,e.key,f.key,e.id DESC");
    if rebuild {
        // Prevent new log entries between reconstruction and verification.
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("LOCK TABLE {log} IN SHARE ROW EXCLUSIVE MODE")))
            .execute(&mut *tx).await?;
        if scope.is_some() {
            // Shared schema creation belongs to service startup, outside tenant-scoped repair.
            sqlx::raw_sql("LOCK TABLE onto_current_edits IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await?;
        }
        project_edits(&mut tx, scope.is_some()).await?;
        for statement in [format!("DELETE FROM {table} {filter}"), format!("INSERT INTO {table} {expected}")] {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(statement));
            if let Some((dataset, tenant)) = scope { query = query.bind(dataset).bind(tenant); }
            query.execute(&mut *tx).await?;
        }
    }
    let mut query = sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!("
        WITH expected AS ({expected}), actual AS (SELECT * FROM {table} {filter})
        SELECT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='{log}'::regclass
            AND tgname='update_{table}' AND tgenabled IN ('O','A'))
            AND NOT EXISTS(SELECT * FROM expected EXCEPT ALL SELECT * FROM actual)
            AND NOT EXISTS(SELECT * FROM actual EXCEPT ALL SELECT * FROM expected)")));
    if let Some((dataset, tenant)) = scope { query = query.bind(dataset).bind(tenant); }
    let valid = query.fetch_one(&mut *tx).await?;
    if valid { tx.commit().await?; }
    Ok(valid)
}

impl Store {
    /// Record that a successful local read evaluated an identifier field.
    pub async fn audit(&self, actor: &str, purpose: &str, justification: &str, field: &str) -> Result<()> {
        const SQL: &str = "INSERT INTO audit(actor, purpose, justification, field) VALUES ($1, $2, $3, $4)";
        match self {
            Self::Replay(store, _) => return Box::pin(store.audit(actor, purpose, justification, field)).await,
            Self::Shared(_) => return Err("shared reads are audited per request".into()),
            Self::Postgres(p) => sqlx::query(SQL).bind(actor).bind(purpose).bind(justification).bind(field).execute(p).await.map(drop)?,
            Self::Local(p) => sqlx::query(SQL).bind(actor).bind(purpose).bind(justification).bind(field).execute(p).await.map(drop)?,
        };
        Ok(())
    }

    /// Carry an audit.log written before audits moved into the edit store into the audit table, once.
    /// The file is kept, renamed, so nothing is deleted; a malformed line stops every command until fixed.
    pub async fn import_audit_log(&self, file: &Path) -> Result<()> {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", file.display()).into()),
        };
        let mut rows = Vec::new();
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            let bad = || format!("{} line {}: not an audit entry; fix or move the file", file.display(), n + 1);
            let v: Value = serde_json::from_str(line).map_err(|_| bad())?;
            let text = |k: &str| v[k].as_str().map(str::to_owned).ok_or_else(bad);
            rows.push((v["ts"].as_i64().ok_or_else(bad)?, text("user")?, text("purpose")?, text("justification")?, text("field")?));
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
        let kept = file.with_file_name(format!("{}.imported-{stamp}", file.file_name().unwrap_or_default().to_string_lossy()));
        // Rename inside the transaction: if it fails nothing is inserted, so a retry cannot duplicate rows.
        macro_rules! import {
            ($pool:expr, $sql:expr) => {{
                let mut tx = $pool.begin().await?;
                for (ts, actor, purpose, justification, field) in &rows {
                    sqlx::query($sql).bind(ts).bind(actor).bind(purpose).bind(justification).bind(field).execute(&mut *tx).await?;
                }
                std::fs::rename(file, &kept)?;
                tx.commit().await?;
            }};
        }
        match self {
            Self::Postgres(p) => import!(p, "INSERT INTO audit(ts, actor, purpose, justification, field) VALUES (to_timestamp($1), $2, $3, $4, $5)"),
            Self::Local(p) => import!(p, "INSERT INTO audit(ts, actor, purpose, justification, field) VALUES (datetime($1, 'unixepoch'), $2, $3, $4, $5)"),
            Self::Replay(..) | Self::Shared(_) => return Err("expected local edit store".into()),
        }
        eprintln!("Imported {} audit entries from {} (kept as {})", rows.len(), file.display(), kept.display());
        Ok(())
    }

    /// Every local audit entry, oldest first.
    pub async fn audit_log(&self) -> Result<Vec<Value>> {
        const SQL: &str = "SELECT id, CAST(ts AS TEXT), actor, purpose, justification, field FROM audit ORDER BY id";
        let rows: Vec<(i64, String, String, String, String, String)> = match self {
            Self::Replay(..) | Self::Shared(_) => return Err("expected local edit store".into()),
            Self::Postgres(p) => sqlx::query_as(SQL).fetch_all(p).await?,
            Self::Local(p) => sqlx::query_as(SQL).fetch_all(p).await?,
        };
        Ok(rows.into_iter().map(|(id, ts, actor, purpose, justification, field)| {
            json!({ "id": id, "timestamp": ts, "actor": actor, "purpose": purpose, "justification": justification, "field": field })
        }).collect())
    }

    pub async fn revision(&self, object: &str, key: &str) -> Result<i64> {
        const SQL: &str = "SELECT COALESCE(MAX(id),0) FROM edits WHERE object=$1 AND key=$2";
        Ok(match self {
            Self::Replay(..) | Self::Shared(_) => return Err("expected local edit store".into()),
            Self::Postgres(p) => sqlx::query_scalar(SQL).bind(object).bind(key).fetch_one(p).await?,
            Self::Local(p) => sqlx::query_scalar(SQL).bind(object).bind(key).fetch_one(p).await?,
        })
    }

    pub async fn latest(&self, name: &str) -> Result<Vec<(String, String, String)>> {
        let (store, cut) = match self {
            Self::Replay(_, 0) => return Ok(Vec::new()),
            Self::Replay(store, cut) => (store.as_ref(), *cut),
            _ => (self, i64::MAX),
        };
        let mut rows = match store {
            Self::Replay(..) => unreachable!(),
            Self::Shared(scope) => scope.latest(name).await?,
            Self::Postgres(pool) if !matches!(self, Self::Replay(..)) => {
                sqlx::query_as(r#"SELECT key, field, value #>> '{}' FROM current_edits
                    WHERE object=$1 AND value <> '{"release":true}'::jsonb ORDER BY key,field"#)
                    .bind(name).fetch_all(pool).await?
            }
            Self::Postgres(pool) => {
                sqlx::query_as(
                    "SELECT key, field, value #>> '{}' FROM (
                 SELECT DISTINCT ON (e.key, f.key) e.key, f.key AS field, f.value
                 FROM edits e CROSS JOIN LATERAL jsonb_each(e.after) f
                 WHERE e.object = $1 AND e.id <= $2 ORDER BY e.key, f.key, e.id DESC
                 ) latest WHERE value <> '{\"release\":true}'::jsonb",
                )
                .bind(name)
                .bind(cut)
                .fetch_all(pool)
                .await?
            }
            Self::Local(pool) => {
                // SQLite JSON extraction coerces large integers to floating point.
                let rows: Vec<(String, Json<Map<String, Value>>)> = if matches!(self, Self::Replay(..)) {
                    sqlx::query_as("SELECT key, after FROM edits WHERE object = $1 AND id <= $2 ORDER BY id")
                        .bind(name).bind(cut).fetch_all(pool).await?
                } else {
                    sqlx::query_as("SELECT key, after FROM edits WHERE id IN
                        (SELECT edit_id FROM current_edits WHERE object=$1) ORDER BY id")
                        .bind(name).fetch_all(pool).await?
                };
                let mut latest = BTreeMap::new();
                for (key, Json(fields)) in rows {
                    for (field, value) in fields {
                        if value == json!({"release":true}) {
                            latest.remove(&(key.clone(), field));
                            continue;
                        }
                        let text = match value {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        latest.insert((key.clone(), field), text);
                    }
                }
                latest
                    .into_iter()
                    .map(|((key, field), value)| (key, field, value))
                    .collect()
            }
        };
        temporal::filter_retired(self, name, &mut rows).await?;
        Ok(rows)
    }

    pub async fn history(&self, object: &str, key: &str) -> Result<Vec<Value>> {
        const SQL: &str = "SELECT e.id, CAST(e.ts AS TEXT), e.actor, e.purpose, e.action, e.reason, e.before, e.after,
                           b.batch_id, v.undo, v.cursor, (SELECT cursor FROM onto_versions WHERE kind='snapshot' AND seq<=v.seq ORDER BY seq DESC LIMIT 1)
                           FROM edits e LEFT JOIN onto_batch_edits b ON b.edit=e.id LEFT JOIN onto_versions v ON (v.edit=e.id OR b.batch_id=v.cursor) AND v.covered
                           WHERE e.object = $1 AND e.key = $2 ORDER BY e.id";
        type Edit = (
            i64,
            String,
            String,
            String,
            String,
            String,
            Json<Value>,
            Json<Value>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<Edit> = match self {
            Self::Replay(..) | Self::Shared(_) => return Err("explicit history scope required".into()),
            Self::Postgres(p) => sqlx::query_as(SQL).bind(object).bind(key).fetch_all(p).await?,
            Self::Local(p) => sqlx::query_as(SQL).bind(object).bind(key).fetch_all(p).await?,
        };
        let mut active = BTreeMap::new();
        let mut history: Vec<_> = rows
            .into_iter()
            .map(|(id, ts, actor, purpose, action, reason, before, after, batch, undo, version, snapshot)| {
                let mut row = json!({ "id":id, "timestamp":ts, "actor":actor, "purpose":purpose, "action":action,
                    "reason":reason, "before":before, "after":after });
                if let Some(b) = batch {row["batch_id"]=json!(b);}
                if let Some(v) = version {
                    row["version"] = json!(v);
                    row["snapshot"] = json!(snapshot);
                }
                if let Some(fields) = after.as_object() {
                    for (field, value) in fields {
                        if let Some(previous) = active.remove(field) && snapshot.is_some() {
                            row["supersedes"][field] = json!(previous);
                        }
                        if value != &json!({"release":true}) {
                            active.insert(field.clone(),id);
                        }
                    }
                }
                if let Some(v) = undo {
                    row["compensates"] = json!(v)
                }
                row
            })
            .collect();
        temporal::merge_history(self, object, key, &mut history).await?;
        Ok(history)
    }
}

#[tokio::test]
async fn projection_backfills_and_replays_partial_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("edits.sqlite");
    let Store::Local(pool) = local(&path).await? else { unreachable!() };
    sqlx::raw_sql(r#"
        DROP TRIGGER project_edit;
        DROP TABLE current_edits;
        INSERT INTO edits(actor,purpose,reason,action,object,key,before,after) VALUES
            ('a','p','r','set','item','1','{}','{"a":1,"b":18446744073709551615}'),
            ('a','p','r','set','item','1','{}','{"a":2}');
    "#).execute(&pool).await?;
    pool.close().await;
    let store = local(&path).await?;
    let Store::Local(pool) = &store else { unreachable!() };
    let row = |field: &str, value: &str| ("1".to_owned(), field.to_owned(), value.to_owned());
    let b = row("b", "18446744073709551615");
    assert_eq!(store.latest("item").await?, [row("a", "2"), b.clone()]);
    sqlx::query(r#"INSERT INTO edits(actor,purpose,reason,action,object,key,before,after)
        VALUES ('a','p','r','set','item','1','{}','{"a":{"release":true}}')"#).execute(pool).await?;
    assert_eq!(store.latest("item").await?, std::slice::from_ref(&b));
    assert_eq!(Store::Replay(Box::new(store), 1).latest("item").await?, [row("a", "1"), b]);
    Ok(())
}
