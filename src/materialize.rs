//! The operator publishes a complete tenant-month. Readers only inspect committed coverage.
use super::*;
use sqlx::{AssertSqlSafe, Connection, PgConnection, Row};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    input: String,
    date: String,
    dimensions: Vec<String>,
    #[serde(deserialize_with = "status::duration")]
    max_age: chrono::TimeDelta,
    #[serde(skip)]
    alias: String,
    #[serde(skip)]
    target: String,
    #[serde(skip)]
    ledger: String,
    #[serde(skip)]
    binding: String,
}

fn quote(s: &str) -> String {
    format!("\"{s}\"")
}

pub fn validate(o: &mut Ontology) -> Result<()> {
    for (name, ob) in &mut o.objects {
        let Some(r) = &mut ob.materialize else {
            continue;
        };
        let security = o
            .security
            .as_ref()
            .ok_or("materialization requires shared security")?;
        let scope = ob.tenant_key.as_deref().ok_or("missing tenant key")?;
        let (alias, schema, table) = postgres::source(ob.source.as_deref().unwrap_or_default())?;
        let (ns, view) = r.input.split_once('.').ok_or("expected schema.view")?;
        let mut grain = BTreeSet::new();
        if table.len() > 50
            || [schema, ns, view, scope]
                .iter()
                .any(|x| !plain(x) || x.len() > 63)
            || ob.properties.keys().any(|x| !plain(x) || x.len() > 63)
            || r.dimensions.is_empty()
            || std::iter::once(&r.date)
                .chain(&r.dimensions)
                .any(|f| !ob.properties.contains_key(f) || f == &ob.key || !grain.insert(f))
            || ob.properties.len() <= grain.len() + 1
            || o.actions.values().any(|a| &a.on == name)
            || o.purposes.values().any(|p| p.filters.contains_key(name))
        {
            return Err("invalid materialized object, grain, action or subject filter".into());
        }
        r.alias = alias.to_owned();
        r.target = format!("{}.{}", quote(schema), quote(table));
        r.ledger = format!(
            "{}.{}",
            quote(schema),
            quote(&format!("{table}_publications"))
        );
        r.binding = serde_json::to_string(&(
            &security.dataset,
            name,
            &ob.source,
            &ob.key,
            scope,
            &r.input,
            &r.date,
            &r.dimensions,
            ob.properties.keys().collect::<Vec<_>>(),
        ))?;
        r.input = format!("{}.{}", quote(ns), quote(view));
    }
    Ok(())
}

impl Rule {
    async fn revision(&self, c: &mut PgConnection) -> Result<String> {
        let definition: String = sqlx::query_scalar(
            "SELECT pg_get_viewdef(oid) FROM pg_class WHERE oid=$1::text::regclass AND relkind='v'",
        )
        .bind(&self.input)
        .fetch_one(c)
        .await?;
        Ok(temporal::hash(
            format!("{}:{definition}", self.binding).as_bytes(),
        ))
    }

    async fn report(&self, c: &mut PgConnection, tenant: &str) -> Result<Value> {
        let revision = self.revision(c).await?;
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT to_char(month,'YYYY-MM'),revision,
            extract(epoch from covered_at)::bigint,extract(epoch from published_at)::bigint,
            failed,records,duration_ms,extract(epoch from attempted_at)::bigint
            FROM {} WHERE tenant COLLATE \"C\"=$1 ORDER BY month",
            self.ledger
        )))
        .bind(tenant)
        .fetch_all(c)
        .await?;
        let mut missing = vec![];
        let mut oldest = None::<i64>;
        let mut oldest_publication = None::<i64>;
        let mut incompatible = false;
        let mut failed = false;
        let mut months = vec![];
        for row in rows {
            let month: String = row.try_get(0)?;
            let stored: Option<String> = row.try_get(1)?;
            let covered: Option<i64> = row.try_get(2)?;
            let published: Option<i64> = row.try_get(3)?;
            if let Some(t) = published {
                oldest_publication = Some(oldest_publication.map_or(t, |v| v.min(t)));
            }
            let failure: bool = row.try_get(4)?;
            failed |= failure;
            incompatible |= stored.as_ref().is_some_and(|s| s != &revision);
            if let Some(t) = covered.filter(|_| published.is_some() && stored.is_some()) {
                oldest = Some(oldest.map_or(t, |v| v.min(t)));
            } else {
                missing.push(month.clone());
            }
            months.push(json!({"month":month,"covered_at":covered,"published_at":published,
                "failed":failure,"records":row.try_get::<Option<i64>,_>(5)?,
                "duration_ms":row.try_get::<Option<i64>,_>(6)?,"attempted_at":row.try_get::<Option<i64>,_>(7)?}));
        }
        let state = if incompatible {
            "incompatible"
        } else if failed {
            "failed"
        } else if oldest.is_none() || !missing.is_empty() {
            "unpublished"
        } else if chrono::Utc::now().timestamp() - oldest.unwrap_or_default()
            > self.max_age.num_seconds()
        {
            "stale"
        } else {
            "fresh"
        };
        Ok(
            json!({"state":state,"oldest_publication":oldest_publication,"oldest_coverage":oldest,"missing":missing,"months":months,"readable":!incompatible && oldest.is_some() && missing.is_empty()}),
        )
    }

    pub async fn verify(&self, c: &mut PgConnection, tenant: &str) -> Result<()> {
        if self.report(c, tenant).await?["readable"] != true {
            return Err("incomplete coverage".into());
        }
        Ok(())
    }

    async fn read(&self, tenant: &str) -> Result<Value> {
        let mut c =
            PgConnection::connect_with(&postgres::source_options(&self.alias, true)?).await?;
        let mut tx = postgres::read_only(&mut c).await?;
        self.report(&mut tx, tenant).await
    }

    pub async fn summary(&self, tenant: &str) -> Value {
        match self.read(tenant).await {
            Ok(v) => {
                let registered: Vec<_> = v["months"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| &m["month"])
                    .collect();
                json!({
                    "state": v["state"],
                    "oldest_publication": v["oldest_publication"],
                    "oldest_coverage": v["oldest_coverage"],
                    "missing": v["missing"],
                    "registered": registered,
                })
            }
            Err(_) => json!({"state":"unavailable"}),
        }
    }

    async fn publish(
        &self,
        c: &mut PgConnection,
        ob: &Object,
        tenant: &str,
        month: &str,
    ) -> Result<(u64, u64, u64, u64)> {
        let mut tx = c.begin().await?;
        let db = &mut *tx;
        let target = &self.target;
        let ledger = &self.ledger;
        sqlx::query(AssertSqlSafe(format!(
            "LOCK TABLE {target} IN SHARE ROW EXCLUSIVE MODE"
        )))
        .execute(&mut *db)
        .await?;
        let revision = self.revision(db).await?;
        let slice = "tenant COLLATE \"C\"=$1 AND month=$2::text::date";
        let valid: bool = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT EXISTS(SELECT FROM {ledger} WHERE {slice})
            AND NOT EXISTS(SELECT FROM {ledger} WHERE revision<>$3)"
        )))
        .bind(tenant)
        .bind(month)
        .bind(&revision)
        .fetch_one(&mut *db)
        .await?;
        if !valid {
            return Err("unregistered month or changed definition".into());
        }
        let scope = ob.tenant_key.as_ref().unwrap();
        let grain: Vec<_> = [scope, &self.date]
            .into_iter()
            .chain(&self.dimensions)
            .cloned()
            .collect();
        let measures: Vec<_> = ob
            .properties
            .keys()
            .filter(|f| *f != &ob.key && !grain.contains(f))
            .collect();
        let fields: Vec<_> = grain
            .iter()
            .chain(measures.iter().copied())
            .cloned()
            .collect();
        let valid: bool = sqlx::query_scalar(
          "SELECT
          EXISTS(SELECT FROM pg_constraint p WHERE p.conrelid=$1::text::regclass AND p.contype='u' AND
            ARRAY(SELECT a.attname::text FROM unnest(p.conkey) WITH ORDINALITY k(n,i) JOIN pg_attribute a ON a.attrelid=p.conrelid AND a.attnum=k.n ORDER BY k.i)=$3)
          AND EXISTS(SELECT FROM pg_attribute a JOIN pg_constraint p ON p.conrelid=a.attrelid AND p.contype='p' AND p.conkey=ARRAY[a.attnum]
            WHERE a.attrelid=$1::text::regclass AND a.attname=$4 AND a.attidentity='a')
          AND (SELECT count(*) FROM pg_attribute a JOIN pg_attribute b ON a.attname=b.attname AND a.atttypid=b.atttypid AND a.atttypmod=b.atttypmod AND a.attcollation=b.attcollation
            WHERE a.attrelid=$1::text::regclass AND b.attrelid=$2::text::regclass AND a.attname::text=ANY($5)
            AND (a.attnotnull OR a.attname::text<>ALL($3))
            AND (a.attname<>$6 OR a.atttypid='date'::regtype)
            AND (a.attname<>$7 OR (a.atttypid='text'::regtype AND EXISTS(
              SELECT FROM pg_collation WHERE oid=a.attcollation AND collisdeterministic))))=cardinality($5)")
            .bind(target).bind(&self.input).bind(&grain).bind(&ob.key).bind(&fields).bind(&self.date).bind(scope).fetch_one(&mut *db).await?;
        if !valid {
            return Err("incompatible aggregate schema".into());
        }
        let columns = fields
            .iter()
            .map(|f| quote(f))
            .collect::<Vec<_>>()
            .join(",");
        let keys = grain.iter().map(|f| quote(f)).collect::<Vec<_>>().join(",");
        let join = grain
            .iter()
            .map(|f| format!("d.{0}=s.{0}", quote(f)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let set = measures
            .iter()
            .map(|f| format!("{0}=s.{0}", quote(f)))
            .collect::<Vec<_>>()
            .join(",");
        let changed = measures
            .iter()
            .map(|f| format!("d.{0} IS DISTINCT FROM s.{0}", quote(f)))
            .collect::<Vec<_>>()
            .join(" OR ");
        // Views can narrow complete window partitions before ranking. Keep the outer bounds.
        sqlx::query("SELECT set_config('onto.refresh_month', $1, true)")
            .bind(month)
            .execute(&mut *db)
            .await?;
        let filter = format!(
            "{} COLLATE \"C\"=$1 AND {day_col}>=$2::text::date AND {day_col}<$2::text::date+interval '1 month'",
            quote(scope),
            day_col = quote(&self.date)
        );
        sqlx::query(AssertSqlSafe(format!(
            "CREATE TEMP TABLE staged ON COMMIT DROP AS SELECT {columns} FROM {} WHERE {filter}",
            self.input
        )))
        .bind(tenant)
        .bind(month)
        .execute(&mut *db)
        .await?;
        sqlx::query(AssertSqlSafe(format!(
            "ALTER TABLE pg_temp.staged ADD PRIMARY KEY ({keys})"
        )))
        .execute(&mut *db)
        .await?;
        let records: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_temp.staged")
            .fetch_one(&mut *db)
            .await?;
        let updated = sqlx::query(AssertSqlSafe(format!(
            "UPDATE {target} d SET {set} FROM pg_temp.staged s WHERE {join} AND ({changed})"
        )))
        .execute(&mut *db)
        .await?
        .rows_affected();
        let inserted = sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {target} ({columns}) SELECT {columns} FROM pg_temp.staged s
             WHERE NOT EXISTS(SELECT FROM {target} d WHERE {join})"
        )))
        .execute(&mut *db)
        .await?
        .rows_affected();
        let removed = sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM {target} d WHERE {filter}
             AND NOT EXISTS(SELECT FROM pg_temp.staged s WHERE {join})"
        )))
        .bind(tenant)
        .bind(month)
        .execute(&mut *db)
        .await?
        .rows_affected();
        let n = sqlx::query(AssertSqlSafe(format!(
            "UPDATE {ledger} SET revision=$3,records=$4,attempted_at=transaction_timestamp(),
             covered_at=transaction_timestamp(),published_at=clock_timestamp(),failed=false,
             duration_ms=(extract(epoch FROM clock_timestamp()-transaction_timestamp())*1000)::bigint
             WHERE {slice}"
        )))
            .bind(tenant).bind(month).bind(revision).bind(records).execute(&mut *db).await?.rows_affected();
        if n != 1 {
            return Err("coverage changed".into());
        }
        tx.commit().await?;
        Ok((records as u64, inserted, updated, removed))
    }
}

pub async fn run(args: &[&str]) -> Result<()> {
    let [name, "--tenant", tenant, "--month", period] = args else {
        return Err("usage: onto refresh OBJECT --tenant TENANT --month YYYY-MM".into());
    };
    let month = format!("{period}-01");
    if !plain(tenant)
        || period.len() != 7
        || !period.as_bytes().iter().enumerate().all(|(i, b)| {
            if i == 4 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        || period.starts_with("0000")
        || chrono::NaiveDate::parse_from_str(&month, "%Y-%m-%d").is_err()
    {
        return Err("invalid tenant or month".into());
    }
    if let Some(dir) = std::env::var_os("ONTO_DIR") {
        std::env::set_current_dir(dir)?
    }
    let o = load(&std::fs::read_to_string("ontology.yaml")?)?;
    let ob = o.objects.get(*name).ok_or("unknown object")?;
    let r = ob
        .materialize
        .as_ref()
        .ok_or("object is not materialized")?;
    if !o
        .security
        .as_ref()
        .unwrap()
        .assignments
        .iter()
        .any(|a| a.tenant == *tenant)
    {
        return Err("unknown tenant".into());
    }
    let source = postgres::source_options(&r.alias, true)?;
    let var = format!("{}_REFRESH_DATABASE_URL", r.alias.to_ascii_uppercase());
    let writer = postgres::secure_options(&std::env::var(&var).map_err(|_| format!("set {var}"))?)?;
    if writer.get_username() == source.get_username()
        || writer.get_host() != source.get_host()
        || writer.get_port() != source.get_port()
        || writer.get_socket() != source.get_socket()
        || writer.get_database().is_none()
        || writer.get_database() != source.get_database()
    {
        return Err("require separate publisher on the same database".into());
    }
    let mut db = PgConnection::connect_with(&writer)
        .await
        .map_err(|_| "cannot connect publisher")?;
    sqlx::raw_sql(
        "SET search_path=pg_catalog; SET row_security=off; SET lock_timeout='5s'; SET statement_timeout='120s'",
    )
    .execute(&mut db)
    .await
    .map_err(|_| "cannot configure publisher")?;
    let attempt: String = sqlx::query_scalar("SELECT clock_timestamp()::text")
        .fetch_one(&mut db)
        .await
        .map_err(|_| "cannot start refresh")?;
    match r.publish(&mut db, ob, tenant, &month).await {
        Ok((rows, inserted, changed, removed)) => {
            println!(
                "{name} {tenant} {period} rows={rows} inserted={inserted} changed={changed} removed={removed}"
            );
            Ok(())
        }
        Err(_) => {
            // Never overwrite a later successful publication with an older failure.
            let _ = sqlx::query(AssertSqlSafe(format!(
                "UPDATE {} SET attempted_at=$3::text::timestamptz,failed=true
                 WHERE tenant COLLATE \"C\"=$1 AND month=$2::text::date
                 AND (attempted_at IS NULL OR attempted_at<$3::text::timestamptz)",
                r.ledger
            )))
            .bind(*tenant)
            .bind(month)
            .bind(attempt)
            .execute(&mut db)
            .await;
            Err("refresh failed, check coverage, definition, privileges, constraints and lock availability".into())
        }
    }
}

pub async fn status(o: &Ontology, json_out: bool, check: bool) -> Result<bool> {
    let tenants: BTreeSet<_> = o
        .security
        .as_ref()
        .unwrap()
        .assignments
        .iter()
        .map(|a| &a.tenant)
        .collect();
    let mut rows = vec![];
    let mut bad = false;
    for (name, ob) in &o.objects {
        let Some(r) = &ob.materialize else { continue };
        for tenant in &tenants {
            let mut v = r
                .read(tenant)
                .await
                .unwrap_or_else(|_| json!({"state":"unavailable"}));
            bad |= v["state"] != "fresh";
            v["object"] = json!(name);
            v["tenant"] = json!(tenant);
            rows.push(v);
        }
    }
    if json_out {
        println!("{}", json!({"objects":rows}))
    } else {
        for v in rows {
            println!("{v}")
        }
    }
    Ok(check && bad)
}
