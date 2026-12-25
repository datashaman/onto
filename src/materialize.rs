//! The operator publishes a complete tenant-month. Readers only inspect committed coverage.
use super::*;
mod tracking;
use sqlx::{AssertSqlSafe, Connection, PgConnection, Row};
use std::collections::BTreeSet;

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub(super) input: String,
    pub metric_reference: Option<String>,
    pub date: String,
    pub(super) incremental: Option<Tracking>,
    pub dimensions: Vec<String>,
    #[serde(deserialize_with = "status::duration")]
    pub(super) max_age: chrono::TimeDelta,
    #[serde(skip)]
    alias: String,
    #[serde(skip)]
    target: String,
    #[serde(skip)]
    ledger: String,
    #[serde(skip)]
    binding: String,
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Tracking {
    dimension: String,
    outbox: String,
}

#[derive(Debug)]
pub struct CoverageError(&'static str);
impl std::fmt::Display for CoverageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl Error for CoverageError {}

#[derive(Clone)]
pub struct Range {
    pub object: String,
    pub start: String,
    pub end: String,
}

fn month_start(period: &str) -> Result<String> {
    let date = format!("{period}-01");
    if period.len() != 7
        || !period.bytes().enumerate().all(|(i, b)| {
            if i == 4 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        || period.starts_with("0000")
        || chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err()
    {
        return Err("invalid month".into());
    }
    Ok(date)
}

impl Range {
    pub fn new(name: &str, from: &str, through: &str) -> Result<Self> {
        if from > through {
            return Err("reversed range".into());
        }
        Ok(Self {
            object: name.to_owned(),
            start: month_start(from)?,
            end: month_start(through)?,
        })
    }
}

fn quote(s: &str) -> String {
    format!("\"{s}\"")
}

pub fn validate(o: &mut Ontology) -> Result<()> {
    let mut outboxes = BTreeSet::new();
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
            || ob.source_acl.is_some()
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
        if let Some(reference) = &mut r.metric_reference {
            let (ns, view) = reference.split_once('.').ok_or("expected schema.view")?;
            if ob.metrics.is_empty()
                || ob.metrics.contains_key(&ob.key)
                || [ns, view].iter().any(|s| !plain(s) || s.len() > 63)
            {
                return Err("metric_reference needs a view and declared measures".into());
            }
            *reference = format!("{}.{}", quote(ns), quote(view));
            if [r.input.as_str(), &r.target, &r.ledger].contains(&reference.as_str()) {
                return Err("use an independent metric reference".into());
            }
            r.binding
                .push_str(&serde_json::to_string(&(reference, &ob.metrics))?);
        }
        if let Some(t) = &mut r.incremental {
            let (ns, table) = t.outbox.split_once('.').ok_or("expected schema.outbox")?;
            if !r.dimensions.contains(&t.dimension)
                || matches!(
                    t.dimension.as_str(),
                    "tenant" | "month" | "created_at" | "id"
                )
                || [ns, table].iter().any(|x| !plain(x) || x.len() > 63)
            {
                return Err("invalid change tracking".into());
            }
            t.outbox = format!("{}.{}", quote(ns), quote(table));
            if [r.input.as_str(), &r.ledger, &r.target].contains(&t.outbox.as_str())
                || !outboxes.insert((r.alias.clone(), t.outbox.clone()))
            {
                return Err("dedicated outbox required".into());
            }
            r.binding
                .push_str(&serde_json::to_string(&(&t.dimension, &t.outbox))?);
        }
    }
    Ok(())
}

impl Rule {
    async fn revision(&self, c: &mut PgConnection) -> Result<String> {
        let mut revision = self.binding.clone();
        for view in std::iter::once(&self.input).chain(&self.metric_reference) {
            let definition: String = sqlx::query_scalar(
                "SELECT pg_get_viewdef(oid) FROM pg_class WHERE oid=$1::text::regclass AND relkind='v'",
            )
            .bind(view)
            .fetch_one(&mut *c)
            .await?;
            revision.push(':');
            revision.push_str(&definition);
        }
        Ok(temporal::hash(revision.as_bytes()))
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

    pub async fn check_range(
        &self,
        c: &mut PgConnection,
        tenant: &str,
        range: &Range,
    ) -> Result<()> {
        let revision = self.revision(c).await?;
        // BEGIN can precede a publication visible to the first snapshot.
        let sql = format!(
            r#"
        WITH ledger AS (SELECT * FROM {} WHERE tenant COLLATE "C"=$1),
        required AS (SELECT m::date AS day FROM generate_series($2::text::timestamp,$3::text::timestamp,interval '1 month') m)
        SELECT NOT EXISTS(SELECT FROM ledger WHERE revision<>$4)
            AND count(*)=count(DISTINCT day)
            AND bool_and(revision IS NOT NULL AND published_at IS NOT NULL AND covered_at IS NOT NULL AND failed IS NOT NULL),
            bool_or(failed), bool_and(covered_at BETWEEN statement_timestamp()-$5*interval '1 second' AND statement_timestamp()
                AND published_at<=statement_timestamp())
        FROM required LEFT JOIN ledger ON month=day"#,
            self.ledger
        );
        let row = sqlx::query(AssertSqlSafe(sql))
            .bind(tenant)
            .bind(&range.start)
            .bind(&range.end)
            .bind(revision)
            .bind(self.max_age.num_seconds() as f64)
            .fetch_one(c)
            .await?;
        if !row.try_get::<bool, _>(0)? {
            return Err(CoverageError("incomplete coverage").into());
        }
        if row.try_get::<bool, _>(1)? {
            return Err(CoverageError("failed publication").into());
        }
        if !row.try_get::<bool, _>(2)? {
            return Err(CoverageError("stale coverage").into());
        }
        Ok(())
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

    async fn writer(&self) -> Result<PgConnection> {
        let source = postgres::source_options(&self.alias, true)?;
        let var = format!("{}_REFRESH_DATABASE_URL", self.alias.to_ascii_uppercase());
        let writer =
            postgres::secure_options(&std::env::var(&var).map_err(|_| format!("set {var}"))?)?;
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
            "SET search_path=pg_catalog; SET row_security=off;
             SET lock_timeout='5s'; SET statement_timeout='120s'",
        )
        .execute(&mut db)
        .await
        .map_err(|_| "cannot configure publisher")?;
        Ok(db)
    }

    async fn publish(
        &self,
        c: &mut PgConnection,
        ob: &Object,
        tenant: &str,
        month: &str,
        full: bool,
    ) -> Result<(u64, u64, u64, u64, String)> {
        let mut tx = c
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ")
            .await?;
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
        let work = if let Some(t) = &self.incremental {
            Some(t.capture(db, self, tenant, month, &filter, full).await?)
        } else {
            None
        };
        let mut restrict = String::new();
        let mut details = String::new();
        let mut checked = false;
        if let (Some(t), Some(w)) = (&self.incremental, &work) {
            details = format!(
                " mode={} reason={} events={} keys={}",
                w.mode, w.reason, w.events, w.keys
            );
            checked = w.mode == "checked";
            if w.mode == "incremental" {
                restrict = format!(
                    " AND {} = ANY(ARRAY(SELECT DISTINCT k FROM pg_temp.captured))",
                    quote(&t.dimension)
                );
            }
        }
        let (inserted, updated, removed) = if checked {
            sqlx::query(AssertSqlSafe(format!(
                "SELECT {columns} FROM {} LIMIT 0",
                self.input
            )))
            .execute(&mut *db)
            .await?;
            (0, 0, 0)
        } else {
            sqlx::query(AssertSqlSafe(format!(
                "CREATE TEMP TABLE staged ON COMMIT DROP AS
                 SELECT {columns} FROM {} WHERE {filter}{restrict}",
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
                "DELETE FROM {target} d WHERE {filter}{restrict}
             AND NOT EXISTS(SELECT FROM pg_temp.staged s WHERE {join})"
            )))
            .bind(tenant)
            .bind(month)
            .execute(&mut *db)
            .await?
            .rows_affected();
            (inserted, updated, removed)
        };
        // Compare the whole proposed month, even on idle and partial refreshes.
        if let Some(reference) = &self.metric_reference {
            let metrics = ob.metrics.keys().cloned().collect::<Vec<_>>();
            let compatible: bool = sqlx::query_scalar(
                "SELECT count(*)=cardinality($3::text[])+cardinality($4::text[]) FROM pg_attribute a
                 JOIN pg_attribute b USING(attname,atttypid,atttypmod,attcollation)
                 WHERE a.attrelid=$1::text::regclass AND b.attrelid=$2::text::regclass
                 AND (a.attcollation=0 OR EXISTS(SELECT FROM pg_collation WHERE oid=a.attcollation AND collisdeterministic))
                 AND (a.attname::text=ANY($3::text[]) OR (a.attname::text=ANY($4::text[])
                   AND a.atttypid IN ('int2'::regtype,'int4'::regtype,'int8'::regtype,'numeric'::regtype)))")
                .bind(target).bind(reference).bind(&grain).bind(&metrics).fetch_one(&mut *db).await?;
            if !compatible {
                return Err(CoverageError("incompatible metric reference").into());
            }
            let values = metrics
                .iter()
                .map(|m| quote(m))
                .collect::<Vec<_>>()
                .join(",");
            let invalid = metrics
                .iter()
                .map(|m| {
                    format!(
                        "{0} IS NULL OR {0}::text IN ('NaN','Infinity','-Infinity')",
                        quote(m)
                    )
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            // Target grain is unique and non-null. Multiset equality rejects duplicate
            // reference keys and missing groups on either side, including an empty month.
            let matches: bool = sqlx::query_scalar(AssertSqlSafe(format!(
                "WITH actual AS (SELECT {keys},{values} FROM {target} WHERE {filter}),
                      expected AS (SELECT {keys},{values} FROM {reference} WHERE {filter})
                 SELECT NOT EXISTS(SELECT FROM actual WHERE {invalid})
                    AND NOT EXISTS(TABLE actual EXCEPT ALL TABLE expected)
                    AND NOT EXISTS(TABLE expected EXCEPT ALL TABLE actual)"
            )))
            .bind(tenant)
            .bind(month)
            .fetch_one(&mut *db)
            .await?;
            if !matches {
                return Err(CoverageError("metric reconciliation failed").into());
            }
            details.push_str(" metrics=pass");
        }
        if let (Some(t), Some(w)) = (&self.incremental, &work) {
            t.consume(db, w).await?;
        }
        let records: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT count(*) FROM {target} WHERE {filter}"
        )))
        .bind(tenant)
        .bind(month)
        .fetch_one(&mut *db)
        .await?;
        let publication = if checked {
            ""
        } else {
            "published_at=clock_timestamp(),"
        };
        let n = sqlx::query(AssertSqlSafe(format!(
            "UPDATE {ledger} SET revision=$3,records=$4,attempted_at=transaction_timestamp(),
             covered_at=transaction_timestamp(),{publication}failed=false,
             duration_ms=(extract(epoch FROM clock_timestamp()-transaction_timestamp())*1000)::bigint
             WHERE {slice}"
        )))
            .bind(tenant).bind(month).bind(revision).bind(records).execute(&mut *db).await?.rows_affected();
        if n != 1 {
            return Err("coverage changed".into());
        }
        tx.commit().await?;
        Ok((records as u64, inserted, updated, removed, details))
    }
}

pub async fn run(args: &[&str]) -> Result<()> {
    let full = args.last() == Some(&"--full");
    let [name, "--tenant", tenant, "--month", period] =
        args.strip_suffix(&["--full"]).unwrap_or(args)
    else {
        return Err("usage: onto refresh OBJECT --tenant TENANT --month YYYY-MM [--full]".into());
    };
    let month = month_start(period)?;
    if !plain(tenant) {
        return Err("invalid tenant".into());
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
    let mut db = r.writer().await?;
    let attempt: String = sqlx::query_scalar("SELECT clock_timestamp()::text")
        .fetch_one(&mut db)
        .await
        .map_err(|_| "cannot start refresh")?;
    let mut result = r.publish(&mut db, ob, tenant, &month, full).await;
    if let Err(e) = &result
        && let Some(sqlx::Error::Database(err)) = e.downcast_ref::<sqlx::Error>()
        && err.code().as_deref() == Some("40001")
    {
        result = r.publish(&mut db, ob, tenant, &month, full).await;
    }
    match result {
        Ok((rows, inserted, changed, removed, details)) => {
            println!(
                "{name} {tenant} {period} rows={rows} inserted={inserted} changed={changed} removed={removed}{details}"
            );
            Ok(())
        }
        Err(error) => {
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
            if error.is::<CoverageError>() {
                return Err(error);
            }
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
            if let Some(t) = &r.incremental {
                v["pending"] = t.pending(r, tenant).await.unwrap_or(Value::Null);
            }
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
