//! Reviewed shared edits. Submission locks retry then record. Decisions lock proposal
//! then record. No decision needs the retry lock because the proposal owns its key forever.
use super::*;
use security::{Assignment, Scope, audit};
use sqlx::PgConnection;
use uuid::Uuid;

pub fn typed(v: &ScalarValue) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::Null);
    }
    let text = v.to_string();
    let ty = v.data_type();
    if ty.is_integer() || ty.is_floating() || ty == DataType::Boolean {
        Ok(serde_json::from_str(&text)?)
    } else {
        Ok(json!(text))
    }
}

pub async fn plan_condition(ctx: &SessionContext, rule: &str) -> Result<DataFrame> {
    use datafusion::common::tree_node::TreeNode;
    let df = ctx.table("proposed").await?;
    let expr = df.parse_sql_expr(rule)?;
    if expr.exists(|expr| {
        Ok(match expr {
            Expr::ScalarFunction(f) => f.func.signature().volatility != Volatility::Immutable,
            Expr::HigherOrderFunction(f) => f.func.signature().volatility != Volatility::Immutable,
            Expr::AggregateFunction(_)
            | Expr::WindowFunction(_)
            | Expr::ScalarSubquery(_)
            | Expr::InSubquery(_)
            | Expr::Exists(_)
            | Expr::ScalarVariable(..) => true,
            _ => false,
        })
    })? {
        return Err("approval requires a deterministic row expression".into());
    }
    let plan = df.select(vec![expr])?;
    if plan.schema().fields().len() != 1 || plan.schema().field(0).data_type() != &DataType::Boolean {
        return Err("approval requires a boolean expression".into());
    }
    Ok(plan)
}

pub async fn activate(conn: &mut PgConnection, config: &str, revision: &str) -> Result<String> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS onto_policy(
        singleton boolean PRIMARY KEY CHECK(singleton), digest bytea NOT NULL, generation text NOT NULL);
        CREATE TABLE IF NOT EXISTS onto_approvals(
        id text PRIMARY KEY, dataset text NOT NULL, tenant text NOT NULL, generation text NOT NULL,
        retry text COLLATE \"C\" UNIQUE NOT NULL, proposal jsonb NOT NULL,
        created_at timestamptz NOT NULL DEFAULT clock_timestamp(), expires_at timestamptz NOT NULL,
        status text NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','recorded','rejected','expired','stale')),
        reviewer jsonb, receipt text, cause text, decided_at timestamptz);
        CREATE INDEX IF NOT EXISTS onto_pending ON onto_approvals(dataset,tenant) WHERE status='pending';",
    )
    .execute(&mut *conn)
    .await?;
    let generation: String = sqlx::query_scalar(
        "INSERT INTO onto_policy VALUES(true,sha256($1),$2)
        ON CONFLICT(singleton) DO UPDATE SET digest=excluded.digest,
        generation=CASE WHEN onto_policy.digest=excluded.digest THEN onto_policy.generation ELSE excluded.generation END
        RETURNING generation",
    )
    .bind(config.as_bytes())
    .bind(Uuid::new_v4().to_string())
    .fetch_one(&mut *conn)
    .await?;
    let changed: Vec<(String, String, String, String)> = sqlx::query_as(
        "UPDATE onto_approvals SET
        status=CASE WHEN expires_at<=clock_timestamp() THEN 'expired' ELSE 'stale' END,
        decided_at=clock_timestamp(), cause=CASE WHEN expires_at<=clock_timestamp() THEN 'deadline' ELSE 'policy' END
        WHERE status='pending' AND generation<>$1 RETURNING id,dataset,tenant,status",
    )
    .bind(&generation)
    .fetch_all(&mut *conn)
    .await?;
    for (id, dataset, tenant, status) in changed {
        let context = json!({"dataset":dataset,"tenant":tenant,"approval_id":id,"revision":revision,"request_id":Uuid::new_v4().to_string()});
        audit(conn, &context, "policy activation", &status, &[]).await?;
    }
    Ok(generation)
}

#[derive(serde::Serialize, Deserialize)]
struct Proposal {
    context: Value,
    action: String,
    object: String,
    key: String,
    key_field: String,
    payload: String,
    source: String,
    before: Map<String, Value>,
    after: Map<String, Value>,
}

impl Proposal {
    fn args(&self) -> Result<Map<String, Value>> {
        let (_, _, args): (String, String, Map<String, Value>) = serde_json::from_str(&self.payload)?;
        Ok(args)
    }

    async fn record(&mut self, conn: &mut PgConnection, retry: &str) -> Result<()> {
        let receipt = Uuid::new_v4().to_string();
        self.context["receipt"] = json!(receipt);
        let dataset = self.context["dataset"].as_str().ok_or("missing dataset")?;
        let tenant = self.context["tenant"].as_str().ok_or("missing tenant")?;
        sqlx::query_scalar::<_, i32>(
            "INSERT INTO onto_edits(dataset,tenant,object,key,context,action,reason,before,after,retry,payload,writer_version)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,5) RETURNING 1",
        )
        .bind(dataset)
        .bind(tenant)
        .bind(&self.object)
        .bind(&self.key)
        .bind(Json(&self.context))
        .bind(&self.action)
        .bind(self.args()?["reason"].as_str().ok_or("missing reason")?)
        .bind(Json(&self.before))
        .bind(Json(&self.after))
        .bind(retry)
        .bind(&self.payload)
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query_scalar::<_, i32>(
            "UPDATE onto_versions SET version=$5 WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4 RETURNING 1",
        )
        .bind(dataset)
        .bind(tenant)
        .bind(&self.object)
        .bind(&self.key)
        .bind(Uuid::new_v4().to_string())
        .fetch_one(conn)
        .await?;
        Ok(())
    }
}

struct Target {
    ctx: SessionContext,
    row: RecordBatch,
}

impl Target {
    async fn fingerprint(&self, conn: &mut PgConnection) -> Result<String> {
        // Hash the scoped base row, including private filter columns, before overlaying edits.
        let mut bytes = Vec::new();
        let mut writer = datafusion::arrow::ipc::writer::StreamWriter::try_new(&mut bytes, &self.row.schema())?;
        writer.write(&self.row)?;
        writer.finish()?;
        drop(writer);
        Ok(sqlx::query_scalar("SELECT encode(sha256($1),'hex')").bind(bytes).fetch_one(conn).await?)
    }
}

impl Scope {
    async fn target(&self, o: &Ontology, name: &str, key: &str, bind: bool) -> Result<Option<Target>> {
        let ob = &o.objects[name];
        let mut private = vec![];
        if bind {
            private.push(ob.tenant_key.clone().ok_or("missing scope")?);
            for p in o.purposes.values() {
                if let Some(filters) = p.filters.get(name) {
                    private.extend(filters.keys().cloned());
                }
            }
            private.sort();
            private.dedup();
        }
        let ctx = new_ctx();
        ob.register_columns(&ctx, false, &self.predicates(name, ob)?, &private).await?;
        Ok(unique_row(ctx.table("src").await?, ob, key).await?.map(|row| Target { ctx, row }))
    }

    async fn lock_version(&self, conn: &mut PgConnection, name: &str, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT version FROM onto_versions
            WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4 FOR UPDATE",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(name)
        .bind(key)
        .fetch_optional(conn)
        .await?)
    }

    async fn effect(
        &self,
        conn: &mut PgConnection,
        o: &Ontology,
        a: &Action,
        args: &Map<String, Value>,
        target: Target,
    ) -> Result<Option<Validation>> {
        let ob = &o.objects[&a.on];
        let key = args["key"].as_str().ok_or("invalid key")?;
        let rows = self.edits(conn, &a.on, Some(key)).await?;
        let source = overlay(&a.on, ob, target.ctx, rows).await?;
        let batch = unique_row(source, ob, key).await?.ok_or("missing scoped row")?;
        let params = a.set.iter().map(|k| (k.clone(), args[k].clone())).collect();
        Ok(validate_row(a, batch, &params).await.ok())
    }

    pub async fn change(&self, o: &Ontology, action: &str, args: &Map<String, Value>, preview: bool) -> Result<Value> {
        let mut context = self.context.clone();
        let operation = if preview { format!("preview_{action}") } else { action.to_owned() };
        let mut tx = self.db.begin().await?;
        let mut replay = false;
        let result = self.submit(&mut tx, o, action, args, preview, &mut replay).await?;
        for k in ["receipt", "approval_id"] {
            if let Some(v) = result.get(k) {
                context[k] = v.clone();
            }
        }
        audit(&mut tx, &context, &operation, if replay { "replayed" } else { result["status"].as_str().unwrap() }, &[]).await?;
        tx.commit().await?;
        Ok(result)
    }

    async fn submit(
        &self,
        tx: &mut PgConnection,
        o: &Ontology,
        action: &str,
        args: &Map<String, Value>,
        preview: bool,
        replay: &mut bool,
    ) -> Result<Value> {
        let a = &o.actions[action];
        let key = args["key"].as_str().unwrap();
        let who = &self.identity;
        let Some(target) = self.target(o, &a.on, key, a.approval.is_some()).await? else {
            return Ok(json!({"status":"unavailable"}));
        };
        let retry = json!([
            self.dataset,
            who.tenant,
            self.context["issuer"],
            who.subject,
            who.client_id,
            who.purpose,
            args.get("idempotency_key")
        ])
        .to_string();
        let mut request = json!([action, a.on, args]);
        request.sort_all_objects();
        let payload = request.to_string();
        if !preview {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))").bind(&retry).execute(&mut *tx).await?;
            let previous: Option<(String, Json<Value>)> = sqlx::query_as(
                "SELECT proposal->>'payload',jsonb_build_object('status','pending','approval_id',id,
                        'expires_at',to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'))
                    FROM onto_approvals WHERE retry=$1
                    UNION ALL SELECT payload,jsonb_build_object('status','recorded','receipt',context->>'receipt')
                    FROM onto_edits WHERE retry=$1 AND NOT (context ? 'approval_id')",
            )
            .bind(&retry)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((original, Json(saved))) = previous {
                if original != payload {
                    return Ok(json!({"status":"idempotency_mismatch"}));
                }
                *replay = true;
                return Ok(saved);
            }
        }
        if self.lock_version(tx, &a.on, key).await?.as_deref() != args["expected_version"].as_str() {
            return Ok(json!({"status":"conflict"}));
        }
        let source = if a.approval.is_some() && !preview { target.fingerprint(tx).await? } else { String::new() };
        let Some(Validation::Accepted(before, after, review)) = self.effect(tx, o, a, args, target).await? else {
            return Ok(json!({"status":"unavailable"}));
        };
        if preview {
            let mut result = json!({"status":"preview","before":before,"after":after,"requires_approval":review});
            if review {
                result["expires_in_seconds"] = json!(a.approval.as_ref().unwrap().expires_in_seconds);
            }
            return Ok(result);
        }
        let mut proposal = Proposal {
            context: self.context.clone(),
            action: action.into(),
            object: a.on.clone(),
            key: key.into(),
            key_field: o.objects[&a.on].key.clone(),
            payload,
            source,
            before,
            after,
        };
        if review {
            let id = Uuid::new_v4().to_string();
            let lifetime = a.approval.as_ref().unwrap().expires_in_seconds.get();
            let deadline: String = sqlx::query_scalar(
                "INSERT INTO onto_approvals(id,dataset,tenant,generation,retry,proposal,expires_at)
                    VALUES($1,$2,$3,$4,$5,$6,clock_timestamp()+make_interval(secs=>$7))
                    RETURNING to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
            )
            .bind(&id)
            .bind(&self.dataset)
            .bind(&who.tenant)
            .bind(&self.generation)
            .bind(&retry)
            .bind(Json(proposal))
            .bind(f64::from(lifetime))
            .fetch_one(&mut *tx)
            .await?;
            return Ok(json!({"status":"pending","approval_id":id,"expires_at":deadline}));
        }
        proposal.record(tx, &retry).await?;
        Ok(json!({"status":"recorded","receipt":proposal.context["receipt"]}))
    }

    pub async fn review(&self, o: &Ontology, op: &str, id: &str) -> Result<Option<Value>> {
        if op == "list" {
            let ids: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM onto_approvals WHERE dataset=$1 AND tenant=$2 AND status='pending' ORDER BY expires_at,id",
            )
            .bind(&self.dataset)
            .bind(&self.identity.tenant)
            .fetch_all(&self.db)
            .await?;
            let mut items = vec![];
            for id in ids {
                if let Some(item) = self.inspect(o, op, &id).await? {
                    items.push(item);
                }
            }
            audit(&mut *self.db.acquire().await?, &self.context, op, "allowed", &[]).await?;
            return Ok(Some(Value::Array(items)));
        }
        let result = self.inspect(o, op, id).await?;
        if result.is_none() {
            audit(&mut *self.db.acquire().await?, &self.context, op, "denied", &[]).await?;
        }
        Ok(result)
    }

    async fn inspect(&self, o: &Ontology, op: &str, id: &str) -> Result<Option<Value>> {
        use sqlx::Row;
        let mut tx = self.db.begin().await?;
        let Some(row) = sqlx::query(
            "SELECT proposal,retry,status,reviewer,receipt,generation,
            to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS deadline
            FROM onto_approvals WHERE dataset=$1 AND tenant=$2 AND id=$3 FOR UPDATE",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        let Json(mut p): Json<Proposal> = row.try_get("proposal")?;
        let mut status: String = row.try_get("status")?;
        let mut receipt: Option<String> = row.try_get("receipt")?;
        let deadline: String = row.try_get("deadline")?;
        let agent = op == "approval_status";
        let sec = o.security.as_ref().unwrap();
        let Some(requester) = sec.assignments.iter().find(|a| {
            p.context["subject"] == a.subject
                && p.context["client_id"] == a.client_id
                && p.context["tenant"] == a.tenant
                && p.context["purpose"] == a.purpose
        }) else {
            return Ok(None);
        };
        let Some(a) = o.actions.get(&p.action) else { return Ok(None) };
        if a.on != p.object
            || o.objects[&a.on].key != p.key_field
            || p.context["issuer"] != sec.issuer
            || !a.purposes.contains(&requester.purpose)
        {
            return Ok(None);
        }
        if agent {
            if &self.identity != requester {
                return Ok(None);
            }
        } else if self.identity.subject == requester.subject
            || a.approval.as_ref().is_none_or(|r| r.purpose != self.identity.purpose)
            || p.after.keys().any(|k| !a.set.contains(k))
        {
            return Ok(None);
        }
        let mut owner = self.clone();
        owner.filters = o.purposes[&requester.purpose].filters.clone();
        owner.identity = requester.clone();
        owner.context = p.context.clone();
        let args = p.args()?;
        if !allowed(
            o,
            Some(&Store::Shared(Arc::new(owner.clone()))),
            &owner.identity.subject,
            &format!("act:{}", p.action),
            uid("Object", &p.object)?,
            &owner.identity.purpose,
            args["reason"].as_str().ok_or("missing reason")?,
        )? {
            return Ok(None);
        }
        let pending = status == "pending";
        let version = if pending { self.lock_version(&mut tx, &p.object, &p.key).await? } else { None };
        let target = owner.target(o, &p.object, &p.key, true).await?;
        if !agent && let Some(owner_row) = &target {
            // A duplicated source key could resolve to different rows under the two filters.
            let reviewer_row = self.target(o, &p.object, &p.key, true).await?;
            if reviewer_row.is_none_or(|r| r.row != owner_row.row) {
                return Ok(None);
            }
        }
        let visible = target.is_some();
        let mut context = self.context.clone();
        context["approval_id"] = json!(id);
        let deciding = matches!(op, "approve" | "reject");
        let mut outcome = "allowed";
        if pending {
            let cause = if row.try_get::<String, _>("generation")? != self.generation {
                Some("policy")
            } else if version.as_deref() != args["expected_version"].as_str() {
                Some("version")
            } else if let Some(target) = target {
                if target.fingerprint(&mut tx).await? != p.source {
                    Some("source")
                } else {
                    match owner.effect(&mut tx, o, a, &args, target).await? {
                        Some(Validation::Accepted(before, after, true)) if before == p.before && after == p.after => None,
                        _ => Some("effect"),
                    }
                }
            } else {
                Some("source")
            };
            let expired: bool = sqlx::query_scalar("SELECT expires_at<=clock_timestamp() FROM onto_approvals WHERE id=$1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
            status = match (expired, cause, op) {
                (true, ..) => "expired",
                (_, Some(_), _) => "stale",
                (_, _, "approve") => "recorded",
                (_, _, "reject") => "rejected",
                _ => "pending",
            }
            .into();
            if status != "pending" {
                if status == "recorded" {
                    p.context["approval_id"] = json!(id);
                    p.record(&mut tx, row.try_get("retry")?).await?;
                    receipt = Some(p.context["receipt"].as_str().unwrap().to_owned());
                    audit(&mut tx, &p.context, &p.action, "recorded", &[]).await?;
                }
                let reviewer = matches!(status.as_str(), "recorded" | "rejected").then_some(Json(&self.identity));
                sqlx::query_scalar::<_, i32>(
                    "UPDATE onto_approvals SET status=$2,reviewer=$3,receipt=$4,cause=$5,decided_at=clock_timestamp()
                    WHERE id=$1 AND status='pending' RETURNING 1",
                )
                .bind(id)
                .bind(&status)
                .bind(reviewer)
                .bind(&receipt)
                .bind(if expired { Some("deadline") } else { cause })
                .fetch_one(&mut *tx)
                .await?;
                if matches!(status.as_str(), "expired" | "stale") {
                    audit(&mut tx, &context, "invalidate", &status, &[]).await?;
                } else {
                    outcome = &status;
                }
            }
        } else if deciding && matches!(status.as_str(), "recorded" | "rejected") {
            let Json(winner): Json<Assignment> = row.try_get("reviewer")?;
            if winner != self.identity || (op == "approve") != (status == "recorded") {
                status = "already_decided".into();
                receipt = None;
                outcome = "already_decided";
            } else {
                outcome = "replayed";
            }
        }
        if !visible {
            tx.commit().await?;
            return Ok(None);
        }
        let mut data = json!({"approval_id":id});
        if op == "list" || op == "show" {
            data["action"] = json!(p.action);
            data["object"] = json!(p.object);
            data["key"] = json!(p.key);
        }
        if !deciding {
            data["expires_at"] = json!(deadline);
        }
        if op == "show" {
            data["requester"] = json!(owner.identity);
            data["before"] = json!(p.before);
            data["after"] = json!(p.after);
            data["reason"] = args["reason"].clone();
        }
        if op != "list" {
            data["status"] = json!(status);
            if let Some(value) = receipt {
                data["receipt"] = json!(value);
                context["receipt"] = json!(value);
            }
            audit(&mut tx, &context, op, outcome, &[]).await?;
        }
        tx.commit().await?;
        Ok((op != "list" || status == "pending").then_some(data))
    }
}

pub async fn cli(args: &[&str]) -> Result<()> {
    use std::io::{BufRead, BufReader};
    let (op, id) = match args {
        ["list"] => ("list", ""),
        [op @ ("show" | "approve" | "reject"), id] if Uuid::parse_str(id)?.to_string() == *id => (*op, *id),
        _ => return Err(USAGE.into()),
    };
    let mut url = reqwest::Url::parse(&std::env::var("ONTO_SERVER")?)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err("ONTO_SERVER must be an HTTPS origin".into());
    }
    url.set_path("/approvals");
    let mut client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30));
    if let Some(file) = std::env::var_os("ONTO_SERVER_CA") {
        client = client.tls_certs_only(reqwest::Certificate::from_pem_bundle(&std::fs::read(file)?)?);
    }
    let client = client.build()?;
    let mut token = String::new();
    std::io::stdin().read_line(&mut token)?;
    if token.trim().is_empty() {
        return Err("missing reviewer token".into());
    }
    let send = async |operation: &str| -> Result<()> {
        let mut body = json!({"operation":operation});
        if !id.is_empty() {
            body["approval_id"] = json!(id);
        }
        let res = client.post(url.clone()).bearer_auth(token.trim()).json(&body).send().await?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(format!("review request failed ({})", res.status()).into());
        }
        let data: Value = res.json().await?;
        if !id.is_empty() && data["approval_id"] != id {
            return Err("unexpected approval ID".into());
        }
        let text = serde_json::to_string_pretty(&data)?;
        // JSON escapes C0. Also neutralize C1 and directional controls in untrusted reasons.
        let safe = text
            .replace(|c: char| (c.is_control() && c != '\n') || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'), "�");
        println!("{safe}");
        Ok(())
    };
    if matches!(op, "approve" | "reject") {
        send("show").await?;
        let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let expected = format!("{op} {id}");
        write!(tty, "Type {expected} to confirm: ")?;
        let mut line = String::new();
        BufReader::new(tty).read_line(&mut line)?;
        if line.trim() != expected {
            return Err("decision cancelled".into());
        }
    }
    send(op).await
}
