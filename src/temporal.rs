//! Local versions are commit positions. Only the operator feed exposes all positions.
use super::*;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use capture::{capture, manifest, project};
pub const SCHEMA: &str =
    "CREATE TABLE IF NOT EXISTS onto_store(singleton INTEGER PRIMARY KEY CHECK(singleton=1),identity_id TEXT NOT NULL, retired TEXT NOT NULL DEFAULT '[]');
 CREATE TABLE IF NOT EXISTS onto_identity_log(
 project TEXT NOT NULL, seq BIGINT NOT NULL, event TEXT NOT NULL, PRIMARY KEY(project,seq));
 CREATE TABLE IF NOT EXISTS onto_versions(
 seq BIGINT PRIMARY KEY, cursor TEXT UNIQUE NOT NULL, ts TEXT NOT NULL,
 project TEXT NOT NULL, kind TEXT NOT NULL, manifest TEXT NOT NULL,
 cut BIGINT NOT NULL, covered BOOLEAN NOT NULL, edit BIGINT UNIQUE REFERENCES edits(id),
 undo TEXT REFERENCES onto_versions(cursor));
 CREATE TABLE IF NOT EXISTS onto_batch_edits(batch_id TEXT NOT NULL,edit BIGINT PRIMARY KEY REFERENCES edits(id));
 CREATE INDEX IF NOT EXISTS onto_batch_members ON onto_batch_edits(batch_id);
 CREATE TABLE IF NOT EXISTS onto_decisions(
 version TEXT PRIMARY KEY REFERENCES onto_versions(cursor), original BIGINT NOT NULL REFERENCES edits(id),
 field TEXT NOT NULL, action TEXT NOT NULL, evidence TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS decisions_original ON onto_decisions(original,field)";
pub fn hash(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
macro_rules! rows {
    ($db:expr,$sql:expr $(,$arg:expr)*) => {{
        match $db {
            Store::Local(p)=>sqlx::query_as($sql)$(.bind($arg))*.fetch_all(p).await?,
            Store::Postgres(p)=>sqlx::query_as($sql)$(.bind($arg))*.fetch_all(p).await?,
            _=>return Err("local store required".into())
        }
    }}
}

// Both databases hold a single publication lock through COMMIT, including first capture.
macro_rules! locked {
    ($db:expr,$tx:ident,$body:block) => {{
        match $db {
            Store::Postgres(p) => {
                let mut $tx = p.begin_with("BEGIN ISOLATION LEVEL READ COMMITTED").await?;
                sqlx::query("SELECT pg_advisory_xact_lock(7263)")
                    .execute(&mut *$tx)
                    .await?;
                let result = $body;
                $tx.commit().await?;
                result
            }
            Store::Local(p) => {
                let mut $tx = p.begin_with("BEGIN IMMEDIATE").await?;
                let result = $body;
                $tx.commit().await?;
                result
            }
            _ => return Err("local store required".into()),
        }
    }};
}

pub mod cross;
mod batch;
pub(crate) use batch::{BatchEdit,commit_batch};

struct Edit<'a> {
    user: &'a str,
    purpose: &'a str,
    action: &'a str,
    object: &'a str,
    key: &'a str,
    reason: &'a str,
    revision: i64,
    before: Map<String, Value>,
    after: Map<String, Value>,
    undo: Option<&'a str>,
    decision: Option<reconcile::Decision>,
}
#[derive(Debug)]
pub struct Receipt {
    pub id: i64,
    pub version: Option<String>,
    pub uncovered: bool,
}

impl std::fmt::Display for Receipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "edit {} recorded", self.id)?;
        if let Some(version) = &self.version {
            write!(f, " at {version}")?;
        }
        if self.uncovered {
            write!(f, " (uncovered, run onto snapshot create)")?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn append_edit(
    o: &Ontology,
    undo: Option<&str>,
    db: &Store,
    user: &str,
    purpose: &str,
    action: &str,
    object: &str,
    key: &str,
    reason: &str,
    revision: i64,
    before: Map<String, Value>,
    after: Map<String, Value>,
) -> Result<Option<Receipt>> {
    let result = publish(
        o,
        db,
        Some(Edit {
            user,
            purpose,
            action,
            object,
            key,
            reason,
            revision,
            before,
            after,
            undo,
            decision: None,
        }),
    )
    .await?;
    if let Some(receipt) = &result {
        let objects = vec![object.to_lowercase()];
        lineage::emit(lineage::event(
            &format!("{purpose}.{action}"),
            user,
            purpose,
            &objects,
            &objects,
            json!({"editId":receipt.id}),
        ))
        .await;
    }
    Ok(result)
}

const INSERT_EDIT: &str = "INSERT INTO edits (actor,purpose,reason,action,object,key,before,after)
        SELECT $1,$2,$3,$4,$5,$6,$7,$8 WHERE
        (SELECT COALESCE(MAX(id),0) FROM edits WHERE object=$5 AND key=$6)=$9 RETURNING id";

async fn publish(o: &Ontology, db: &Store, edit: Option<Edit<'_>>) -> Result<Option<Receipt>> {
    const HEAD: &str = "SELECT seq,project,manifest,cut,covered FROM onto_versions ORDER BY seq DESC LIMIT 1";
    const EVENT: &str = "INSERT INTO onto_versions(seq,cursor,ts,project,kind,manifest,cut,covered,edit,undo)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)";
    let result = locked!(db, tx, {
        let head: Option<(i64, String, String, i64, bool)> = sqlx::query_as(HEAD).fetch_optional(&mut *tx).await?;
        let tracked = head.is_some();
        let (seq, mut identity, mut source, mut cut, mut covered) = head.unwrap_or_default();
        let mut kind = "snapshot";
        let mut id = None;
        let mut undo = None;
        let cursor = Uuid::new_v4().to_string();
        if let Some(e) = &edit {
            if tracked {
                let max: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id),0) FROM edits")
                    .fetch_one(&mut *tx)
                    .await?;
                let baseline = manifest(&source);
                let retired: String = sqlx::query_scalar("SELECT retired FROM onto_store WHERE identity_id=$1")
                    .bind(&identity)
                    .fetch_one(&mut *tx)
                    .await?;
                if retired_keys(&retired)?.contains(&hash(format!("{}:{}", e.object, e.key).as_bytes())) {
                    return Err("retired key reused".into());
                }
                let valid = covered
                    && max == cut
                    && project().is_ok_and(|p| p == identity)
                    && baseline.and_then(|m| m.matches(o)).unwrap_or(false);
                if !valid && (e.undo.is_some() || e.decision.is_some()) {
                    return Ok(None);
                }
                if e.undo.is_some() {
                    const TARGET: &str = "SELECT cursor FROM onto_versions WHERE edit=$1 AND kind='edit'
                        AND seq>(SELECT MAX(seq) FROM onto_versions WHERE kind='snapshot')";
                    let target: Option<String> = sqlx::query_scalar(TARGET)
                        .bind(e.revision)
                        .fetch_optional(&mut *tx)
                        .await?;
                    if target.as_deref() != e.undo {
                        return Ok(None);
                    }
                }
                kind = if covered && !valid { "gap" } else { "edit" };
                covered = valid;
                if let Some(d) = &e.decision {
                    // Keep has no edit ID. Serialize it with other reviews and snapshots too.
                    let stale: bool = sqlx::query_scalar(
                        "SELECT EXISTS(
                      SELECT 1 FROM onto_versions v LEFT JOIN onto_decisions d ON d.version=v.cursor
                      LEFT JOIN onto_batch_edits b ON b.batch_id=v.cursor LEFT JOIN edits e ON e.id=COALESCE(v.edit,d.original,b.edit) WHERE v.seq>$1
                      AND (v.kind='snapshot' OR (e.object=$2 AND e.key=$3)))",
                    )
                    .bind(d.seq)
                    .bind(e.object)
                    .bind(e.key)
                    .fetch_one(&mut *tx)
                    .await?;
                    if stale {
                        return Ok(None);
                    }
                    kind = d.kind;
                }
            } else if e.undo.is_some() || e.decision.is_some() {
                return Ok(None);
            }
            if kind != "keep" {
                id = sqlx::query_scalar(INSERT_EDIT)
                    .bind(e.user)
                    .bind(e.purpose)
                    .bind(e.reason)
                    .bind(e.action)
                    .bind(e.object)
                    .bind(e.key)
                    .bind(Json(&e.before))
                    .bind(Json(&e.after))
                    .bind(e.revision)
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some(n) = id else { return Ok(None) };
                cut = n;
                undo = e.undo;
            }
        } else {
            if tracked && project()? != identity {
                return Err("project or edit store mismatch".into());
            }
            let store: String = sqlx::query_scalar("SELECT identity_id FROM onto_store")
                .fetch_one(&mut *tx)
                .await?;
            let edited = sqlx::query_as("SELECT DISTINCT object,key FROM edits")
                .fetch_all(&mut *tx)
                .await?;
            let (digest, retired) = capture(o, db, tracked.then_some(source.as_str()), &store, edited).await?;
            sqlx::query("UPDATE onto_store SET retired=$1 WHERE singleton=1")
                .bind(retired)
                .execute(&mut *tx)
                .await?;
            source = digest;
            identity = project()?;
            cut = sqlx::query_scalar("SELECT COALESCE(MAX(id),0) FROM edits")
                .fetch_one(&mut *tx)
                .await?;
            covered = true;
        }
        if tracked || edit.is_none() {
            sqlx::query(EVENT)
                .bind(seq + 1)
                .bind(&cursor)
                .bind(chrono::Utc::now().to_rfc3339())
                .bind(identity)
                .bind(kind)
                .bind(source)
                .bind(cut)
                .bind(covered)
                .bind(id)
                .bind(undo)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(e) = &edit
            && let Some(d) = &e.decision
        {
            sqlx::query("INSERT INTO onto_decisions(version,original,field,action,evidence) VALUES ($1,$2,$3,$4,$5)")
                .bind(&cursor)
                .bind(d.original)
                .bind(&d.field)
                .bind(e.action)
                .bind(d.evidence.to_string())
                .execute(&mut *tx)
                .await?;
        }
        Some(Receipt {
            id: cut,
            version: covered.then_some(cursor),
            uncovered: tracked && !covered,
        })
    });
    Ok(result)
}

async fn position(db: &Store, cursor: &str) -> Result<(i64, i64, String, bool)> {
    let mut found: Vec<(i64, i64, String, bool)> = rows!(
        db,
        "SELECT seq,cut,manifest,covered FROM onto_versions WHERE cursor=$1 AND project=$2",
        cursor,
        project()?
    );
    found.pop().ok_or_else(|| "unknown or foreign version or cursor".into())
}
struct View {
    o: Ontology,
    store: Store,
    _dir: tempfile::TempDir,
    seq: i64,
}
async fn replay(o: &Ontology, db: &Store, cursor: &str) -> Result<View> {
    let (seq, cut, id, covered) = position(db, cursor).await?;
    if !covered {
        return Err("incomplete history, capture a new snapshot".into());
    }
    let (o, _dir) = manifest(&id)?.restore(o)?;
    Ok(View {
        o,
        _dir,
        seq,
        store: Store::Replay(Box::new(db.clone()), cut),
    })
}
async fn events(db: &Store, after: Option<&str>, follow: bool, list: bool) -> Result<()> {
    let mut last = if let Some(cursor) = after {
        position(db, cursor).await?.0
    } else {
        0
    };
    let head: Vec<(i64,)> = rows!(db, "SELECT COALESCE(MAX(seq),0) FROM onto_versions");
    if head[0].0 == 0 {
        return Err("run onto snapshot create first".into());
    }
    let end = if follow { i64::MAX } else { head[0].0 };
    let identity = project()?;
    loop {
        type Entry = (i64, String, String, String, bool, Option<String>, Option<String>);
        let page: Vec<Entry> = rows!(
            db,
            "SELECT v.seq,v.cursor,v.ts,v.kind,v.covered,e.object,COALESCE(d.action,e.action)
            FROM onto_versions v LEFT JOIN onto_decisions d ON d.version=v.cursor
            LEFT JOIN edits e ON e.id=COALESCE(v.edit,d.original) WHERE v.seq>$1 AND v.seq<=$2 AND v.project=$3 ORDER BY v.seq LIMIT 64",
            last,
            end,
            &identity
        );
        if page.is_empty() {
            if last < head[0].0 {
                return Err("missing events or project mismatch".into());
            }
            if !follow {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        for (seq, cursor, ts, kind, covered, object, action) in page {
            if seq != last + 1 {
                return Err("incomplete event store".into());
            }
            last = seq;
            if list && kind != "snapshot" {
                continue;
            }
            let mut event = json!({"event_id":cursor,"cursor":cursor,"kind":kind,"time":ts,"covered":covered});
            if covered {
                event["version"] = json!(cursor)
            }
            if object.is_some() {
                event["object"] = json!(object);
                event["action"] = json!(action)
            }
            writeln!(std::io::stdout(), "{event}")?;
        }
    }
}

pub async fn cli(o: &Ontology, user: &str, args: &[&str]) -> Result<bool> {
    match args {
        ["conflicts", purpose] | ["conflicts", purpose, _, _] => {
            let db = storage::open().await?;
            let reader = Reader {
                o,
                db: &db,
                user,
                purpose,
                obj: args.get(2).copied().unwrap_or(""),
                key: args.get(3).copied().unwrap_or(""),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&reader.conflicts(0, usize::MAX).await?)?
            );
        }
        ["changes", purpose, obj, key, "--from", from, "--to", to]
        | ["changes", purpose, obj, key, "--from", from, "--to", to, "--impact"] => {
            let db = storage::open().await?;
            let reader = Reader {
                o,
                db: &db,
                user,
                purpose,
                obj,
                key,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&reader.compare(from, to, args.len() == 9).await?)?
            );
        }
        ["snapshot", "create"] => {
            capture::inputs(o)?;
            if std::fs::symlink_metadata(".onto").is_ok_and(|m| !m.is_dir()) {
                return Err("unsafe project state".into());
            }
            let db = storage::open().await?;
            const ID: &str =
                "INSERT INTO onto_store(singleton,identity_id) VALUES (1,$1) ON CONFLICT(singleton) DO NOTHING";
            let id = Uuid::new_v4().to_string();
            match &db {
                Store::Local(p) => {
                    sqlx::query(ID).bind(&id).execute(p).await?;
                }
                Store::Postgres(p) => {
                    sqlx::query(ID).bind(&id).execute(p).await?;
                }
                _ => unreachable!(),
            }
            let cursor = publish(o, &db, None)
                .await?
                .and_then(|r| r.version)
                .ok_or("snapshot unavailable")?;

            println!("{cursor}");
        }
        ["snapshot", "list"] => events(&storage::open().await?, None, false, true).await?,
        ["events"] | ["events", "--follow"] => events(&storage::open().await?, None, args.len() == 2, false).await?,
        ["events", "--after", c] | ["events", "--after", c, "--follow"] => {
            events(&storage::open().await?, Some(c), args.len() == 4, false).await?
        }
        ["get", purpose, obj, key, rest @ .., "--at", cursor] if rest.len() <= 1 => {
            let v = replay(o, &storage::open().await?, cursor).await?;
            let out = get(&v.o, &v.store, user, purpose, rest.first().unwrap_or(&""), obj, key).await?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        ["query", purpose, sql, rest @ .., "--at", cursor] => {
            let v = replay(o, &storage::open().await?, cursor).await?;
            output::query(&v.o, &v.store, user, purpose, sql, rest).await?;
        }
        ["get", _, _, _, "--at"] | ["query", _, _, "--at"] => return Err("missing version after --at".into()),
        _ => return Ok(false),
    }
    Ok(true)
}

mod capture;
mod read;
mod reconcile;
pub use read::Reader;
pub use reconcile::{Guard, merge_history};

pub async fn tracked(db: &Store) -> Result<bool> {
    let r: Vec<(String,)> = rows!(db, "SELECT project FROM onto_versions LIMIT 1");
    Ok(r.first().is_some_and(|(p,)| project().is_ok_and(|id| id == *p)))
}

pub async fn undo_target(
    o: &Ontology,
    db: &Store,
    obj: &str,
    key: &str,
    cursor: &str,
) -> Result<(String, Map<String, Value>, i64)> {
    let rev = db.revision(obj, key).await?;
    type Target = (String, Json<Map<String, Value>>, String);
    let mut row: Vec<Target> = rows!(
        db,
        "SELECT e.action,e.before,v.manifest FROM edits e JOIN onto_versions v ON e.id=v.edit
         WHERE e.id=$1 AND v.cursor=$2 AND v.kind='edit' AND v.covered AND v.project=$3
         AND v.seq>(SELECT MAX(seq) FROM onto_versions WHERE kind='snapshot')
         AND (SELECT covered FROM onto_versions ORDER BY seq DESC LIMIT 1)",
        rev,
        cursor,
        project()?
    );
    let (name, Json(before), source) = row.pop().ok_or("undo unavailable")?;
    if !manifest(&source)?.matches(o)? {
        return Err("source changed".into());
    }
    Ok((name, before, rev))
}

// Inspect derived plans before optimization can fold stable functions such as now().
pub fn deterministic(plan: &LogicalPlan) -> Result<()> {
    use datafusion::common::tree_node::{TreeNode, TreeNodeRecursion};
    plan.apply_with_subqueries(|node| {
        node.apply_expressions(|expr| {
            if expr.exists(|e| {
                Ok(match e {
                    Expr::ScalarFunction(f) => f.func.signature().volatility != Volatility::Immutable,
                    Expr::HigherOrderFunction(f) => f.func.signature().volatility != Volatility::Immutable,
                    Expr::ScalarVariable(..) => true,
                    _ => false,
                })
            })? {
                return Err(datafusion::error::DataFusionError::Plan(
                    "nondeterministic derived definition".into(),
                ));
            }
            Ok(TreeNodeRecursion::Continue)
        })
    })?;
    Ok(())
}

// Live reads must still work when the snapshot files are offline.
fn retired_keys(data: &str) -> Result<std::collections::BTreeSet<String>> {
    Ok(serde_json::from_str(data)?)
}

// A reappearing source key must never inherit an earlier occupant's corrections.
pub async fn filter_retired(db: &Store, name: &str, rows: &mut Vec<(String, String, String)>) -> Result<()> {
    if rows.is_empty() || !matches!(db, Store::Local(_) | Store::Postgres(_)) {
        return Ok(());
    }
    let head: Vec<(String,)> = rows!(db, "SELECT retired FROM onto_store");
    if let Some((data,)) = head.first() {
        let retired = retired_keys(data)?;
        if !retired.is_empty() {
            rows.retain(|(key, _, _)| !retired.contains(&hash(format!("{name}:{key}").as_bytes())));
        }
    }
    Ok(())
}
