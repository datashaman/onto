use super::*;
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Security {
    pub dataset: String,
    pub resource: String,
    pub issuer: String,
    pub introspection_endpoint: String,
    pub assignments: Vec<Assignment>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub subject: String,
    pub client_id: String,
    pub purpose: String,
    pub tenant: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "required_if_present")]
    pub workspace: Option<String>,
}

pub fn required_if_present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub fn validate(o: &Ontology) -> Result<()> {
    for (name, a) in &o.actions {
        if a.execute.is_some()
            && (a.approval.as_ref().is_none_or(|p| p.purpose != "finance")
                || a.set != ["amount", "currency"]
                || !o.objects[&a.on].properties.contains_key("refunded")
                || o.actions.iter().any(|(other, b)| b.on == a.on && other != name))
        {
            return Err("sandbox refunds require finance approval, amount, currency, refunded and a dedicated object".into());
        }
        let Some(policy) = &a.approval else { continue };
        if o.security.is_none() || !o.purposes.contains_key(&policy.purpose) {
            return Err("approval requires shared mode and a known review purpose".into());
        }
        let ob = &o.objects[&a.on];
        let extra = a.execute.as_ref().map(|_| "refunded");
        for field in a.set.iter().map(String::as_str).chain([ob.key.as_str()]).chain(extra) {
            for purpose in a.purposes.iter().chain([&policy.purpose]) {
                if ob.properties[field].tags.iter().any(|t| t == "identifier")
                    || !allowed(o, None, "operator", "read", uid("Field", &format!("{}.{field}", a.on))?, purpose, "")?
                {
                    return Err("approval requires readable non-identifier keys and fields".into());
                }
            }
        }
        if o.actions.values().any(|b| a.on == b.on && a.approval != b.approval && b.set.iter().any(|f| a.set.contains(f))) {
            return Err("overlapping actions require identical approval rules".into());
        }
    }
    let Some(s) = &o.security else {
        if o.objects.values().any(|ob| ob.tenant_key.is_some() || ob.source_acl.is_some()) || o.purposes.values().any(|p| !p.filters.is_empty()) {
            return Err("row scope requires security".into());
        }
        return Ok(());
    };
    if !plain(&s.dataset) {
        return Err("invalid dataset".into());
    }
    for address in [&s.resource, &s.issuer, &s.introspection_endpoint] {
        let url = reqwest::Url::parse(address)?;
        if url.as_str().trim_end_matches('/') != address.trim_end_matches('/')
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("expected HTTPS URL without credentials, query or fragment".into());
        }
    }
    if !s.resource.ends_with("/mcp") || reqwest::Url::parse(&s.resource)?.path() != "/mcp" {
        return Err("resource must end in /mcp".into());
    }
    for a in o.actions.values() {
        if a.set.iter().any(|f| matches!(f.as_str(), "expected_version" | "idempotency_key")) {
            return Err("reserved shared action argument".into());
        }
        let key = format!("{}.{}", a.on, o.objects[&a.on].key);
        for p in &a.purposes {
            if !allowed(o, None, "operator", "read", uid("Field", &key)?, p, "justified")? {
                return Err("shared actions require read access to the object key".into());
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for a in &s.assignments {
        if [&a.subject, &a.client_id, &a.tenant].iter().any(|v| v.trim().is_empty())
            || !o.purposes.contains_key(&a.purpose)
            || a.workspace.as_ref().is_some_and(|w| !plain(w) || w.len() > 64)
            || !seen.insert((&a.subject, &a.client_id, &a.workspace))
        {
            return Err("empty, ambiguous or unknown assignment".into());
        }
    }
    for (name, ob) in &o.objects {
        if let Some(k) = &ob.source_acl
            && (ob.source.is_none() || !plain(k) || ob.properties.contains_key(k) || Some(k) == ob.tenant_key.as_ref())
        {
            return Err(format!("{name}: source_acl requires a distinct private source column").into());
        }
        match (&ob.source, &ob.tenant_key) {
            (Some(_), Some(k)) if plain(k) && !ob.properties.contains_key(k) => (),
            (None, None) => (),
            _ => return Err(format!("{name}: require a private tenant_key on each source only").into()),
        }
    }
    for p in o.purposes.values() {
        for (name, filters) in &p.filters {
            let ob = o.objects.get(name).ok_or("unknown filter object")?;
            if ob.source.is_none()
                || filters.is_empty()
                || filters.iter().any(|(k, v)| {
                    !plain(k) || Some(k) == ob.source_acl.as_ref() || v != "subject" || ob.properties.contains_key(k) || Some(k) == ob.tenant_key.as_ref()
                })
            {
                return Err("filters require private source columns bound to subject".into());
            }
        }
    }
    Ok(())
}

pub fn readers(text: &str) -> Option<Vec<String>> {
    serde_json::from_str(text).ok()
}

pub fn membership(field: Expr, subject: &str) -> Expr {
    use datafusion::{arrow::array::BooleanArray, logical_expr::ColumnarValue};
    let subject = subject.to_owned();
    let contains = move |text: Option<&str>| {
        text.and_then(readers)
            .is_some_and(|ids| ids.contains(&subject))
    };
    create_udf("source_acl_contains", vec![DataType::Utf8], DataType::Boolean, Volatility::Immutable, Arc::new(move |args| {
        let column = args[0].to_array(1)?;
        let values = column.as_string::<i32>();
        if matches!(args[0], ColumnarValue::Scalar(_)) {
            return Ok(ColumnarValue::Scalar(ScalarValue::Boolean(Some(contains(values.iter().next().flatten())))));
        }
        let mask = BooleanArray::from_iter(values.iter().map(|v| Some(contains(v))));
        Ok(ColumnarValue::Array(Arc::new(mask)))
    })).call(vec![cast(field, DataType::Utf8)])
}

type Edits = Vec<(String, String, String)>;

#[derive(Clone)]
pub struct Scope {
    pub stripe: Option<Arc<refunds::Stripe>>,
    pub generation: String,
    pub snapshot: Option<BTreeMap<String, Edits>>,
    pub db: PgPool,
    pub context: Value,
    pub identity: Assignment,
    pub dataset: String,
    pub filters: BTreeMap<String, BTreeMap<String, String>>,
}

impl Assignment {
    pub fn predicates<'a>(&'a self, ob: &'a Object, filters: Option<&'a BTreeMap<String, String>>) -> Result<Vec<(&'a str, &'a str)>> {
        let mut pairs = vec![(ob.tenant_key.as_deref().ok_or("unscoped source")?, self.tenant.as_str())];
        if let Some(key) = &ob.source_acl {
            pairs.push((key, &self.subject));
        }
        if let Some(extra) = filters {
            pairs.extend(extra.keys().map(|k| (k.as_str(), self.subject.as_str())));
        }
        Ok(pairs)
    }
}

impl Scope {
    pub fn predicates<'a>(&'a self, name: &str, ob: &'a Object) -> Result<Vec<(&'a str, &'a str)>> {
        self.identity.predicates(ob, self.filters.get(name))
    }

    pub async fn latest(&self, name: &str) -> Result<Edits> {
        if let Some(snapshot) = &self.snapshot {
            return Ok(snapshot.get(name).cloned().unwrap_or_default());
        }
        self.edits(&mut *self.db.acquire().await?, name, None).await
    }

    pub(crate) async fn edits(&self, conn: &mut PgConnection, name: &str, key: Option<&str>) -> Result<Edits> {
        let mut rows = sqlx::query_as::<_, (String, String, String)>(
            "SELECT key,field,value #>> '{}' FROM onto_current_edits
            WHERE dataset=$1 AND tenant=$2 AND object=$3 AND ($4::text IS NULL OR key=$4)
            ORDER BY key,field",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(name)
        .bind(key)
        .fetch(conn);
        let mut edits = Vec::new();
        while let Some(row) = rows.try_next().await? {
            serve::limits::reserve(256 + 2 * (row.0.len() + row.1.len() + row.2.len()))?;
            edits.push(row);
        }
        Ok(edits)
    }

    pub async fn snapshot(&mut self, o: &Ontology, name: &str, key: &str) -> Result<Option<String>> {
        let mut tx = self.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
        serve::limits::statement_timeout(&mut tx).await?;
        let version =
            sqlx::query_scalar("SELECT version FROM onto_versions WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4")
                .bind(&self.dataset)
                .bind(&self.identity.tenant)
                .bind(name)
                .bind(key)
                .fetch_optional(&mut *tx)
                .await?;
        let mut snapshot = BTreeMap::new();
        for (obj, ob) in &o.objects {
            if ob.source.is_some() {
                snapshot.insert(obj.clone(), self.edits(&mut tx, obj, None).await?);
            }
        }
        tx.commit().await?;
        self.snapshot = Some(snapshot);
        Ok(version)
    }

    // A concurrent first reader may already have edited the record. Return the immutable
    // initial version corresponding to our pre-edit snapshot, never the newer version.
    pub async fn initial(&self, name: &str, key: &str) -> Result<String> {
        let mut tx = self.db.begin().await?;
        serve::limits::statement_timeout(&mut tx).await?;
        sqlx::query(
            "INSERT INTO onto_versions(dataset,tenant,object,key,initial,version)
            VALUES ($1,$2,$3,$4,$5,$5) ON CONFLICT DO NOTHING",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(name)
        .bind(key)
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *tx)
        .await?;
        let version =
            sqlx::query_scalar("SELECT initial FROM onto_versions WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4")
                .bind(&self.dataset)
                .bind(&self.identity.tenant)
                .bind(name)
                .bind(key)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(version)
    }
}

pub async fn audit(
    conn: &mut sqlx::PgConnection,
    context: &Value,
    operation: &str,
    outcome: &str,
    fields: &[String],
) -> Result<()> {
    let mut context = context.clone();
    context["decision"] = json!(if matches!(
        outcome,
        "authorized"
            | "refunded"
            | "pending_reconciliation"
            | "requires_action"
            | "canceled"
            | "allowed"
            | "recorded"
            | "replayed"
            | "pending"
            | "preview"
            | "rejected"
            | "expired"
            | "stale"
    ) {
        "allowed"
    } else {
        "denied"
    });
    // Transaction start time can precede the edit a waiting retry finally observes.
    sqlx::query_scalar::<_, i32>(
        "INSERT INTO onto_audit(ts,context,operation,outcome,identifiers)
        VALUES (clock_timestamp(),$1,$2,$3,$4) RETURNING 1",
    )
    .bind(Json(context))
    .bind(operation)
    .bind(outcome)
    .bind(fields)
    .fetch_one(conn)
    .await?;
    Ok(())
}

pub fn edit_options() -> Result<sqlx::postgres::PgConnectOptions> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "shared mode requires a PostgreSQL edit store")?;
    postgres::secure_options(&url)
}

pub async fn database(config: &str, revision: &str) -> Result<(PgPool, String)> {
    let db = PgPool::connect_with(edit_options()?).await?;
    let mut tx = db.begin().await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS onto_edits(
        id bigserial PRIMARY KEY, ts timestamptz NOT NULL DEFAULT now(),
        dataset text NOT NULL, tenant text NOT NULL, object text NOT NULL, key text NOT NULL,
        context jsonb NOT NULL, action text NOT NULL, reason text NOT NULL,
        before jsonb NOT NULL, after jsonb NOT NULL);
        CREATE INDEX IF NOT EXISTS onto_edits_scope ON onto_edits(dataset,tenant,object,key,id);
        ALTER TABLE onto_edits ADD COLUMN IF NOT EXISTS retry text COLLATE \"C\",
            ADD COLUMN IF NOT EXISTS payload text, ADD COLUMN IF NOT EXISTS writer_version integer;
        DO $$ BEGIN
            IF NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid='onto_edits'::regclass AND conname='onto_review_writer') THEN
                ALTER TABLE onto_edits ADD CONSTRAINT onto_review_writer CHECK (writer_version IS NOT DISTINCT FROM 5) NOT VALID;
            END IF;
            IF NOT EXISTS (SELECT FROM pg_constraint WHERE conrelid='onto_edits'::regclass AND conname='onto_versioned_write') THEN
                ALTER TABLE onto_edits ADD CONSTRAINT onto_versioned_write CHECK
                    (retry IS NOT NULL AND payload IS NOT NULL AND context->>'receipt' IS NOT NULL) NOT VALID;
            END IF;
        END $$;
        CREATE UNIQUE INDEX IF NOT EXISTS onto_retry ON onto_edits(retry) WHERE retry IS NOT NULL;
        CREATE TABLE IF NOT EXISTS onto_versions(
            dataset text NOT NULL, tenant text NOT NULL, object text NOT NULL, key text NOT NULL,
            initial text NOT NULL, version text NOT NULL, PRIMARY KEY(dataset,tenant,object,key));
        SELECT dataset,tenant,object,key,initial,version FROM onto_versions LIMIT 0;
        CREATE TABLE IF NOT EXISTS onto_audit(
        ts timestamptz NOT NULL DEFAULT now(), context jsonb NOT NULL, operation text NOT NULL,
        outcome text NOT NULL, identifiers text[] NOT NULL);
        SELECT ts,context,operation,outcome,identifiers FROM onto_audit LIMIT 0;
        CREATE OR REPLACE FUNCTION onto_append_only() RETURNS trigger LANGUAGE plpgsql AS
            $$ BEGIN RAISE EXCEPTION 'append-only'; END $$;
        CREATE OR REPLACE TRIGGER onto_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_edits
            FOR EACH STATEMENT EXECUTE FUNCTION onto_append_only();
        CREATE OR REPLACE TRIGGER onto_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_audit
            FOR EACH STATEMENT EXECUTE FUNCTION onto_append_only();",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::raw_sql(activity::SCHEMA).execute(&mut *tx).await?;
    storage::project_edits(&mut tx, true).await?;
    let generation = approvals::activate(&mut tx, config, revision).await?;
    tx.commit().await?;
    Ok((db, generation))
}

pub async fn active_policy(db: &mut sqlx::PgConnection, revision: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT FROM onto_policy WHERE singleton AND pg_catalog.encode(digest,'hex')=$1)")
        .bind(revision).fetch_one(db).await?)
}

pub async fn operator_db(s: &Security, dataset: &str, tenant: &str) -> Result<PgPool> {
    if dataset != s.dataset || tenant.trim().is_empty() {
        return Err("invalid history scope".into());
    }
    Ok(PgPool::connect_with(edit_options()?).await?)
}

fn public_context(context: &mut Value) {
    if let Some(fields) = context.as_object_mut() {
        fields.retain(|k, _| {
            matches!(
                k.as_str(),
                "request_id"
                    | "revision"
                    | "issuer"
                    | "dataset"
                    | "subject"
                    | "client_id"
                    | "tenant"
                    | "purpose"
                    | "decision"
                    | "approval_id"
                    | "provider_ref"
                    | "receipt"
            )
        });
    }
}

pub async fn decisions(s: &Security, dataset: &str, tenant: &str, id: &str) -> Result<()> {
    let db = operator_db(s, dataset, tenant).await?;
    let mut rows: Vec<Json<Value>> = sqlx::query_scalar(
        "SELECT jsonb_build_object('ts',ts,'context',context,'operation',operation,'outcome',outcome,'identifiers',identifiers)
        FROM onto_audit WHERE context->>'dataset'=$1 AND context->>'tenant'=$2
        AND (context->>'request_id'=$3 OR context->>'receipt'=$3 OR context->>'approval_id'=$3) ORDER BY ts",
    )
    .bind(dataset)
    .bind(tenant)
    .bind(id)
    .fetch_all(&db)
    .await?;
    for row in &mut rows {
        public_context(&mut row["context"]);
    }
    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}

pub async fn history(o: &Ontology, dataset: &str, tenant: &str, object: &str, key: &str) -> Result<()> {
    let db = operator_db(o.security.as_ref().unwrap(), dataset, tenant).await?;
    let ob = o.objects.get(object).ok_or("unknown object")?;
    let visible = |name: &str| ob.properties.get(name).is_some_and(|p| !p.tags.iter().any(|t| t == "identifier"));
    let mut rows: Vec<Json<Value>> = sqlx::query_scalar(
        "SELECT jsonb_build_object('ts',ts,'context',context,'action',action,'dataset',dataset,'tenant',tenant,
            'object',object,'key',key,'before',before,'after',after)
        FROM onto_edits WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4 ORDER BY id",
    )
    .bind(dataset)
    .bind(tenant)
    .bind(object)
    .bind(key)
    .fetch_all(&db)
    .await?;
    for row in &mut rows {
        public_context(&mut row["context"]);
        if !visible(&ob.key) {
            row.as_object_mut().unwrap().remove("key");
        }
        for field in ["before", "after"] {
            row[field].as_object_mut().ok_or("invalid edit")?.retain(|k, _| visible(k));
        }
    }
    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}
