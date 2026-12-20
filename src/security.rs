use super::*;
use serde::Serialize;
use sqlx::PgPool;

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
}

pub fn required_if_present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Security>, D::Error> {
    Security::deserialize(d).map(Some)
}

pub fn validate(o: &Ontology) -> Result<()> {
    let Some(s) = &o.security else {
        if o.objects.values().any(|ob| ob.tenant_key.is_some()) || o.purposes.values().any(|p| !p.filters.is_empty()) {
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
    let mut seen = std::collections::HashSet::new();
    for a in &s.assignments {
        if [&a.subject, &a.client_id, &a.tenant].iter().any(|v| v.trim().is_empty())
            || !o.purposes.contains_key(&a.purpose)
            || !seen.insert((&a.subject, &a.client_id))
        {
            return Err("empty, ambiguous or unknown assignment".into());
        }
    }
    for (name, ob) in &o.objects {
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
                    !plain(k) || v != "subject" || ob.properties.contains_key(k) || Some(k) == ob.tenant_key.as_ref()
                })
            {
                return Err("filters require private source columns bound to subject".into());
            }
        }
    }
    Ok(())
}

pub struct Scope {
    pub db: PgPool,
    pub context: Value,
    pub identity: Assignment,
    pub dataset: String,
    pub filters: BTreeMap<String, BTreeMap<String, String>>,
}

impl Scope {
    pub fn predicates<'a>(&'a self, name: &str, ob: &'a Object) -> Result<Vec<(&'a str, &'a str)>> {
        let mut pairs = vec![(ob.tenant_key.as_deref().ok_or("unscoped source")?, self.identity.tenant.as_str())];
        if let Some(extra) = self.filters.get(name) {
            pairs.extend(extra.keys().map(|k| (k.as_str(), self.identity.subject.as_str())));
        }
        Ok(pairs)
    }

    pub async fn latest(&self, name: &str) -> Result<Vec<(String, String, String)>> {
        Ok(sqlx::query_as(
            "SELECT DISTINCT ON (e.key,f.key) e.key,f.key,f.value #>> '{}'
            FROM onto_edits e CROSS JOIN LATERAL jsonb_each(e.after) f
            WHERE dataset=$1 AND tenant=$2 AND object=$3 ORDER BY e.key,f.key,e.id DESC",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(name)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn append(
        &self,
        object: &str,
        key: &str,
        action: &str,
        reason: &str,
        before: Map<String, Value>,
        after: Map<String, Value>,
    ) -> Result<i64> {
        let mut tx = self.db.begin().await?;
        let id = sqlx::query_scalar(
            "INSERT INTO onto_edits(dataset,tenant,object,key,context,action,reason,before,after)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
        )
        .bind(&self.dataset)
        .bind(&self.identity.tenant)
        .bind(object)
        .bind(key)
        .bind(Json(&self.context))
        .bind(action)
        .bind(reason)
        .bind(Json(before))
        .bind(Json(after))
        .fetch_one(&mut *tx)
        .await?;
        audit(&mut tx, &self.context, action, "allowed", &[]).await?;
        tx.commit().await?;
        Ok(id)
    }
}

pub async fn audit(
    conn: &mut sqlx::PgConnection,
    context: &Value,
    operation: &str,
    outcome: &str,
    fields: &[String],
) -> Result<()> {
    sqlx::query("INSERT INTO onto_audit(context,operation,outcome,identifiers) VALUES ($1,$2,$3,$4)")
        .bind(Json(context))
        .bind(operation)
        .bind(outcome)
        .bind(fields)
        .execute(conn)
        .await?;
    Ok(())
}

pub fn edit_options() -> Result<sqlx::postgres::PgConnectOptions> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "shared mode requires a PostgreSQL edit store")?;
    postgres::secure_options(&url)
}

pub async fn database() -> Result<PgPool> {
    let db = PgPool::connect_with(edit_options()?).await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS onto_edits(
        id bigserial PRIMARY KEY, ts timestamptz NOT NULL DEFAULT now(),
        dataset text NOT NULL, tenant text NOT NULL, object text NOT NULL, key text NOT NULL,
        context jsonb NOT NULL, action text NOT NULL, reason text NOT NULL,
        before jsonb NOT NULL, after jsonb NOT NULL);
        CREATE INDEX IF NOT EXISTS onto_edits_scope ON onto_edits(dataset,tenant,object,key,id);
        CREATE TABLE IF NOT EXISTS onto_audit(
        ts timestamptz NOT NULL DEFAULT now(), context jsonb NOT NULL, operation text NOT NULL,
        outcome text NOT NULL, identifiers text[] NOT NULL);
        CREATE OR REPLACE FUNCTION onto_append_only() RETURNS trigger LANGUAGE plpgsql AS
            $$ BEGIN RAISE EXCEPTION 'append-only'; END $$;
        CREATE OR REPLACE TRIGGER onto_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_edits
            FOR EACH STATEMENT EXECUTE FUNCTION onto_append_only();
        CREATE OR REPLACE TRIGGER onto_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON onto_audit
            FOR EACH STATEMENT EXECUTE FUNCTION onto_append_only();",
    )
    .execute(&db)
    .await?;
    Ok(db)
}

pub async fn history(s: &Security, dataset: &str, tenant: &str, object: &str, key: &str) -> Result<()> {
    if dataset != s.dataset || tenant.trim().is_empty() {
        return Err("invalid history scope".into());
    }
    let db = PgPool::connect_with(edit_options()?).await?;
    let rows: Vec<Json<Value>> = sqlx::query_scalar(
        "SELECT to_jsonb(e) - 'id' FROM onto_edits e
        WHERE dataset=$1 AND tenant=$2 AND object=$3 AND key=$4 ORDER BY id",
    )
    .bind(dataset)
    .bind(tenant)
    .bind(object)
    .bind(key)
    .fetch_all(&db)
    .await?;
    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}
