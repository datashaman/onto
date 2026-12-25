//! Optional activity journals. The caller's authenticated scope, never a run id,
//! determines visibility. Keep caller statements separate from observed events.
use super::*;
use chrono::Utc;
use uuid::Uuid;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS onto_runs (
 id TEXT PRIMARY KEY, workspace TEXT NOT NULL, owner TEXT NOT NULL,
 started TEXT NOT NULL, objective TEXT NOT NULL, status TEXT NOT NULL,
 ended TEXT, conclusion TEXT, seq BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS onto_runs_owner ON onto_runs(workspace,owner,started);
CREATE TABLE IF NOT EXISTS onto_run_events (
 run_id TEXT NOT NULL REFERENCES onto_runs(id), seq BIGINT NOT NULL,
 event TEXT NOT NULL, PRIMARY KEY(run_id,seq)
);";

pub struct Runs<'a> {
    db: &'a Store,
    workspace: String,
    owner: String,
}

// Both stores use the same SQL, including numbered bind parameters.
macro_rules! database {
    ($self:expr, $db:ident, $body:block) => {
        match $self.db {
            Store::Local($db) => $body,
            Store::Postgres($db) => $body,
            Store::Shared(scope) => {
                let $db = &scope.db;
                $body
            }
            Store::Replay(..) => return Err("runs unavailable in replay".into()),
        }
    };
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

type Row = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
);
fn summary(
    (id, owner, started, objective, status, ended, conclusion, count): Row,
) -> Result<Value> {
    let owner: Value = serde_json::from_str(&owner)?;
    Ok(
        json!({"run_id":id,"owner":owner,"started":started,"objective":objective,
        "status":status,"ended":ended,"reported_conclusion":conclusion,"event_count":count}),
    )
}

impl<'a> Runs<'a> {
    pub fn new(db: &'a Store, actor: &str, purpose: &str) -> Self {
        let (workspace, client) = match db {
            Store::Shared(s) => (
                json!([s.dataset, s.identity.tenant]).to_string(),
                Some(&s.identity.client_id),
            ),
            _ => ("local".to_owned(), None),
        };
        Self {
            db,
            workspace,
            owner: json!({"actor":actor,"purpose":purpose,"client":client}).to_string(),
        }
    }

    pub async fn start(&self, objective: &str) -> Result<Value> {
        if objective.trim().is_empty() || objective.len() > 512 {
            return Err("expected an objective of 1 to 512 bytes".into());
        }
        let id = Uuid::new_v4().to_string();
        database!(self, db, {
            sqlx::query("INSERT INTO onto_runs(id,workspace,owner,started,objective,status) VALUES($1,$2,$3,$4,$5,'active')")
                .bind(&id).bind(&self.workspace).bind(&self.owner).bind(now()).bind(objective).execute(db).await?;
        });
        Ok(json!({"run_id":id,"status":"active"}))
    }

    pub async fn close(&self, id: &str, status: &str, conclusion: Option<&str>) -> Result<Value> {
        if !matches!(status, "completed" | "failed" | "abandoned" | "interrupted")
            || conclusion.is_some_and(|s| s.len() > 2048)
        {
            return Err("invalid run status or conclusion over 2048 bytes".into());
        }
        let changed = database!(self, db, {
            sqlx::query("UPDATE onto_runs SET status=$4,ended=$5,conclusion=$6 WHERE id=$1 AND workspace=$2 AND owner=$3 AND status='active'")
                .bind(id).bind(&self.workspace).bind(&self.owner).bind(status).bind(now()).bind(conclusion).execute(db).await?.rows_affected()
        });
        if changed == 0 {
            return Err("active run unavailable".into());
        }
        Ok(json!({"run_id":id,"status":status}))
    }

    pub async fn list(&self) -> Result<Value> {
        let rows = database!(self, db, {
            sqlx::query_as::<_,Row>("SELECT id,owner,started,objective,status,ended,conclusion,seq FROM onto_runs WHERE workspace=$1 AND owner=$2 ORDER BY started DESC,id DESC LIMIT 100")
                .bind(&self.workspace).bind(&self.owner).fetch_all(db).await?
        });
        Ok(Value::Array(
            rows.into_iter().map(summary).collect::<Result<_>>()?,
        ))
    }

    pub async fn get(&self, id: &str) -> Result<Value> {
        database!(self, db, {
            let row=sqlx::query_as::<_,Row>("SELECT id,owner,started,objective,status,ended,conclusion,seq FROM onto_runs WHERE id=$1 AND workspace=$2 AND owner=$3")
                .bind(id).bind(&self.workspace).bind(&self.owner).fetch_optional(db).await?.ok_or("run unavailable")?;
            let events = sqlx::query_scalar::<_, String>(
                "SELECT event FROM onto_run_events WHERE run_id=$1 AND seq<=$2 ORDER BY seq",
            )
            .bind(id)
            .bind(row.7)
            .fetch_all(db)
            .await?;
            let mut value = summary(row)?;
            value["events"] = Value::Array(
                events
                    .iter()
                    .map(|s| serde_json::from_str(s))
                    .collect::<serde_json::Result<_>>()?,
            );
            Ok(value)
        })
    }
}

pub async fn cli(db: &Store, user: &str, args: &[&str]) -> Result<()> {
    let ["--purpose", purpose, args @ ..] = args else {
        return Err("use runs --purpose PURPOSE list|show|events|export".into());
    };
    Runs::new(db, &format!("{user} via mcp"), purpose)
        .print(args)
        .await
}

impl Runs<'_> {
    pub async fn print(&self, args: &[&str]) -> Result<()> {
        let data = match args {
            ["list"] => self.list().await?,
            ["show", id] | ["export", id, "--format", "json"] => self.get(id).await?,
            ["events", id] => self.get(id).await?["events"].take(),
            _ => return Err("invalid run command".into()),
        };
        println!("{}", serde_json::to_string_pretty(&data)?);
        Ok(())
    }
}

pub async fn operator(sec: &security::Security, args: &[&str]) -> Result<()> {
    let [dataset, tenant, actor, client, purpose, rest @ ..] = args else {
        return Err("expected dataset tenant actor client purpose and command".into());
    };
    let db = Store::Postgres(security::operator_db(sec, dataset, tenant).await?);
    Runs {
        db: &db,
        workspace: json!([dataset, tenant]).to_string(),
        owner: json!({"actor":actor,"client":client,"purpose":purpose}).to_string(),
    }
    .print(rest)
    .await
}

/// Only server-generated metadata is included. Never serialize arguments, rows,
/// previews, SQL, justifications or errors into an event.
pub struct Attempt {
    id: String,
    operation: String,
    token: String,
}

impl Runs<'_> {
    async fn append(&self, id: &str, event: Value, starting: bool) -> Result<()> {
        database!(self, db, {
            let mut tx = db.begin().await?;
            // Serialize with close. Operations admitted before close can still
            // report their outcome; a new operation cannot start afterwards.
            let seq=sqlx::query_scalar::<_,i64>("UPDATE onto_runs SET seq=seq+1 WHERE id=$1 AND workspace=$2 AND owner=$3 AND (NOT $4 OR (status='active' AND seq<2000)) RETURNING seq")
                .bind(id).bind(&self.workspace).bind(&self.owner).bind(starting).fetch_optional(&mut *tx).await?.ok_or("active run unavailable or full")?;
            sqlx::query("INSERT INTO onto_run_events(run_id,seq,event) VALUES($1,$2,$3)")
                .bind(id)
                .bind(seq)
                .bind(event.to_string())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    pub async fn begin(&self, id: &str, operation: &str) -> Result<Attempt> {
        let token = Uuid::new_v4().to_string();
        self.append(
            id,
            json!({"time":now(),"operation":operation,"attempt":token,"outcome":"started"}),
            true,
        )
        .await?;
        Ok(Attempt {
            id: id.into(),
            operation: operation.into(),
            token,
        })
    }

    pub async fn finish(&self, attempt: Attempt, ok: bool, details: Value) -> Result<()> {
        self.append(
            &attempt.id,
            json!({"time":now(),"operation":attempt.operation,"attempt":attempt.token,
            "outcome":if ok {"returned"} else {"error"},"details":details}),
            false,
        )
        .await
    }
}

pub fn evidence(data: &Value) -> Value {
    let mut safe = json!({});
    for key in ["status", "approval_id", "receipt", "edit_id"] {
        if let Some(v) = data[key].as_str() {
            safe[key] = json!(v);
        }
    }
    if data["receipts"].is_array(){safe["receipts"]=data["receipts"].clone();}
    safe
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn owner_and_purpose_are_required() {
        let dir = tempfile::tempdir().unwrap();
        let db = storage::local(&dir.path().join("runs.db")).await.unwrap();
        let runs = Runs::new(&db, "alice", "sales");
        let start = runs.start("review").await.unwrap();
        let id = start["run_id"].as_str().unwrap();
        for other in [
            Runs::new(&db, "bob", "sales"),
            Runs::new(&db, "alice", "finance"),
        ] {
            assert!(other.get(id).await.is_err());
            assert!(other.close(id, "completed", None).await.is_err());
            assert_eq!(other.list().await.unwrap(), json!([]));
        }
        let call = runs.begin(id, "query").await.unwrap();
        runs.close(id, "interrupted", None).await.unwrap();
        assert!(runs.begin(id, "get").await.is_err());
        runs.finish(call, false, json!({})).await.unwrap();
        let events = &runs.get(id).await.unwrap()["events"];
        assert_eq!(events[0]["attempt"], events[1]["attempt"]);
        assert_eq!(events[1]["outcome"], "error");
        assert!(runs.close(id, "completed", None).await.is_err());
        assert_eq!(runs.get(id).await.unwrap()["status"], "interrupted");
    }
}
