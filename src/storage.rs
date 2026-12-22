use super::*;
use sqlx::{PgPool, SqlitePool, sqlite::SqliteConnectOptions};
use std::path::Path;

pub enum Store {
    Shared(Arc<security::Scope>),
    Postgres(PgPool),
    Local(SqlitePool),
}

// The advisory lock serialises concurrent first-time setup (parallel tests, parallel CLIs).
const SCHEMA: &str = r#"
SELECT pg_advisory_xact_lock(7262);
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
"#;

pub async fn connect(url: &str) -> Result<Store> {
    let pool = PgPool::connect(url).await?;
    #[cfg(test)]
    {
        let db: String = sqlx::query_scalar("SELECT current_database()").fetch_one(&pool).await?;
        check_test_database(&db, std::env::var("DATABASE_URL").ok().as_deref())?;
    }
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    Ok(Store::Postgres(pool))
}

pub async fn open() -> Result<Store> {
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let opts = url.parse::<sqlx::postgres::PgConnectOptions>()?;
            eprintln!(
                "PostgreSQL at {}:{}/{}",
                opts.get_socket().and_then(|s| s.to_str()).unwrap_or(opts.get_host()),
                opts.get_port(),
                opts.get_database().unwrap_or(opts.get_username())
            );
            connect(&url).await
        }
        Err(std::env::VarError::NotPresent) => {
            let dir = std::env::current_dir()?.join(".onto");
            std::fs::create_dir_all(&dir)?;
            local(&dir.join("edits.sqlite")).await
        }
        Err(e) => Err(e.into()),
    }
}

pub async fn local(path: &Path) -> Result<Store> {
    eprintln!("SQLite at {}", path.display());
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
    CREATE TRIGGER IF NOT EXISTS no_delete BEFORE DELETE ON edits BEGIN SELECT RAISE(ABORT, 'edits is append-only'); END;",
    )
    .execute(&pool)
    .await?;
    Ok(Store::Local(pool))
}

impl Store {
    pub async fn revision(&self, object: &str, key: &str) -> Result<i64> {
        const SQL: &str = "SELECT COALESCE(MAX(id),0) FROM edits WHERE object=$1 AND key=$2";
        Ok(match self {
            Self::Shared(_) => return Err("expected local edit store".into()),
            Self::Postgres(p) => sqlx::query_scalar(SQL).bind(object).bind(key).fetch_one(p).await?,
            Self::Local(p) => sqlx::query_scalar(SQL).bind(object).bind(key).fetch_one(p).await?,
        })
    }

    pub async fn latest(&self, name: &str) -> Result<Vec<(String, String, String)>> {
        Ok(match self {
            Self::Shared(scope) => scope.latest(name).await?,
            Self::Postgres(pool) => {
                sqlx::query_as(
                    "SELECT DISTINCT ON (e.key, f.key) e.key, f.key, f.value #>> '{}'
                 FROM edits e CROSS JOIN LATERAL jsonb_each(e.after) f
                 WHERE e.object = $1 ORDER BY e.key, f.key, e.id DESC",
                )
                .bind(name)
                .fetch_all(pool)
                .await?
            }
            Self::Local(pool) => {
                // SQLite JSON extraction coerces large integers to floating point.
                let rows: Vec<(String, Json<Map<String, Value>>)> =
                    sqlx::query_as("SELECT key, after FROM edits WHERE object = $1 ORDER BY id")
                        .bind(name)
                        .fetch_all(pool)
                        .await?;
                let mut latest = BTreeMap::new();
                for (key, Json(fields)) in rows {
                    for (field, value) in fields {
                        let text = match value {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        latest.insert((key.clone(), field), text);
                    }
                }
                latest.into_iter().map(|((key, field), value)| (key, field, value)).collect()
            }
        })
    }

    pub async fn history(&self, object: &str, key: &str) -> Result<Vec<Value>> {
        const SQL: &str = "SELECT id, CAST(ts AS TEXT), actor, purpose, action, reason, before, after
                           FROM edits WHERE object = $1 AND key = $2 ORDER BY id";
        type Edit = (i64, String, String, String, String, String, Json<Value>, Json<Value>);
        let rows: Vec<Edit> = match self {
            Self::Shared(_) => return Err("explicit history scope required".into()),
            Self::Postgres(p) => sqlx::query_as(SQL).bind(object).bind(key).fetch_all(p).await?,
            Self::Local(p) => sqlx::query_as(SQL).bind(object).bind(key).fetch_all(p).await?,
        };
        Ok(rows
            .into_iter()
            .map(|(id, ts, actor, purpose, action, reason, before, after)| {
                json!({ "id":id, "timestamp":ts, "actor":actor, "purpose":purpose, "action":action,
                    "reason":reason, "before":before, "after":after })
            })
            .collect())
    }
}
