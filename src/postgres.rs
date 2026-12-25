//! Source connections never run edit-log setup or accept user SQL.
use super::*;
use crate::discover::Dataset;
use datafusion::arrow::compute::{CastOptions, cast_with_options};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::logical_expr::{Operator, TableProviderFilterPushDown};
use datafusion::execution::{TaskContext, memory_pool::MemoryConsumer};
use datafusion::physical_plan::{SendableRecordBatchStream, stream::RecordBatchReceiverStreamBuilder, streaming::{PartitionStream, StreamingTableExec}};
use sqlx::{AssertSqlSafe, Connection, PgConnection, Row};

pub fn source(path: &str) -> Result<(&str, &str, &str)> {
    let mut parts = path.strip_prefix("postgres://").ok_or("expected postgres://alias/schema/table")?.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(alias), Some(schema), Some(table), None) if valid_alias(alias) && plain(schema) && plain(table) => {
            Ok((alias, schema, table))
        }
        _ => Err("expected postgres://alias/schema/table without credentials".into()),
    }
}

pub fn valid_alias(alias: &str) -> bool {
    !alias.is_empty() && alias.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn secure_options(url: &str) -> Result<sqlx::postgres::PgConnectOptions> {
    use sqlx::postgres::{PgConnectOptions, PgSslMode};
    let opts = url.parse::<PgConnectOptions>().map_err(|_| "invalid PostgreSQL connection configuration")?;
    if opts.get_socket().is_some() {
        return Ok(opts.ssl_mode(PgSslMode::Disable));
    }
    if !matches!(opts.get_ssl_mode(), PgSslMode::VerifyFull) {
        return Err("shared PostgreSQL TCP requires sslmode=verify-full".into());
    }
    Ok(opts)
}

pub fn source_options(alias: &str, shared: bool) -> Result<sqlx::postgres::PgConnectOptions> {
    let var = format!("{}_DATABASE_URL", alias.to_ascii_uppercase());
    let url = std::env::var(&var).map_err(|_| format!("set {var} for the PostgreSQL source"))?;
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(format!("invalid PostgreSQL URL in {var}").into());
    }
    if shared {
        let source = secure_options(&url)?;
        let edits = security::edit_options()?;
        // Require distinct database names even through host aliases or a local socket.
        if source.get_database().unwrap_or(source.get_username()) == edits.get_database().unwrap_or(edits.get_username()) {
            return Err("use a separate database name for shared edits".into());
        }
        Ok(source)
    } else {
        url.parse().map_err(|_| format!("invalid PostgreSQL URL in {var}").into())
    }
}

async fn connection(alias: &str, shared: bool) -> Result<PgConnection> {
    PgConnection::connect_with(&source_options(alias, shared)?).await
        .map_err(|_| format!("cannot connect using {}_DATABASE_URL", alias.to_ascii_uppercase()).into())
}

pub(crate) async fn read_only(conn: &mut PgConnection) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    let mut tx = conn.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").await?;
    serve::limits::statement_timeout(&mut tx).await?;
    sqlx::query("SET LOCAL search_path = pg_catalog").execute(&mut *tx).await?;
    Ok(tx)
}

// Trusted operator scan. The identifiers have passed source and private-column validation.
pub async fn invalid_acls(path: &str, key: &str) -> Result<usize> {
    let (alias, schema, table) = source(path)?;
    let mut conn = connection(alias, true).await?;
    let mut tx = read_only(&mut conn).await?;
    let sql = format!(r#"SELECT "{key}" FROM "{schema}"."{table}" WHERE "{key}" IS NOT NULL"#);
    let mut rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(sql)).fetch(&mut *tx);
    let mut invalid = 0;
    while let Some(text) = rows.try_next().await? {
        // PostgreSQL jsonb rejects escaped NUL even inside a JSON string.
        if security::readers(&text).is_none_or(|ids| ids.iter().any(|id| id.contains('\0'))) {
            invalid += 1;
        }
    }
    Ok(invalid)
}

fn column_type(ty: &str) -> DataType {
    match ty {
        "smallint" => DataType::Int16,
        "integer" => DataType::Int32,
        "bigint" => DataType::Int64,
        "boolean" => DataType::Boolean,
        "real" => DataType::Float32,
        "double precision" => DataType::Float64,
        "date" => DataType::Date32,
        _ => {
            if let Some((p, s)) = ty.strip_prefix("numeric(").and_then(|s| s.strip_suffix(')')).and_then(|s| s.split_once(','))
                && let (Ok(p), Ok(s)) = (p.parse::<u8>(), s.parse::<i8>())
                && p <= 38
                && s >= 0
                && s <= p as i8
            {
                return DataType::Decimal128(p, s);
            }
            DataType::Utf8
        }
    }
}

async fn catalog(conn: &mut PgConnection, schema: &str, tables: &[String]) -> Result<BTreeMap<String, Dataset>> {
    let rows = sqlx::query(
        "SELECT c.relname::text, a.attname::text, format_type(a.atttypid,a.atttypmod),
                EXISTS (SELECT FROM pg_constraint p WHERE p.conrelid = c.oid AND p.contype = 'p' AND p.conkey = ARRAY[a.attnum]),
                has_table_privilege(c.oid,'DELETE,TRUNCATE') OR has_any_column_privilege(c.oid,'INSERT,UPDATE'), NOT a.attnotnull
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_attribute a ON a.attrelid = c.oid
         WHERE n.nspname = $1 AND c.relkind IN ('r','p') AND a.attnum > 0 AND NOT a.attisdropped
           AND (cardinality($2::text[]) = 0 OR c.relname = ANY($2))
           AND has_schema_privilege(n.oid,'USAGE') AND has_column_privilege(c.oid,a.attnum,'SELECT')
         ORDER BY c.relname,a.attnum",
    )
    .bind(schema)
    .bind(tables)
    .fetch_all(conn)
    .await?;
    let mut out = BTreeMap::new();
    for row in rows {
        let name: String = row.try_get(0)?;
        let field: String = row.try_get(1)?;
        if row.try_get::<bool, _>(4)? {
            return Err(format!("use a read-only source role without write privileges on {schema}.{name}").into());
        }
        let data = out.entry(name).or_insert_with(Dataset::default);
        if row.try_get::<bool, _>(3)? {
            data.key = field.clone();
        }
        data.nullable.insert(field.clone(), row.try_get(5)?);
        data.fields.insert(field, column_type(row.try_get(2)?));
    }
    for table in tables {
        if !out.contains_key(table) {
            return Err(format!("missing or unreadable table {schema}.{table}").into());
        }
    }
    Ok(out)
}

pub async fn metadata(path: &str) -> Result<Option<Dataset>> {
    let (alias, schema, table) = source(path)?;
    let mut conn = connection(alias, false).await?;
    let mut tx = read_only(&mut conn).await?;
    let identity: Option<(String, bool)> = sqlx::query_as(
        "SELECT c.oid::text, bool_and(has_column_privilege(c.oid,a.attnum,'SELECT'))
         FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
         WHERE n.nspname=$1 AND c.relname=$2 GROUP BY c.oid"
    ).bind(schema).bind(table).fetch_optional(&mut *tx).await?;
    let Some((oid, readable)) = identity else { return Ok(None) };
    if !readable { return Err("incomplete column visibility".into()); }
    let mut data = catalog(&mut tx, schema, &[table.into()]).await?.remove(table).ok_or("missing table")?;
    data.source = format!("{path}#{oid}");
    Ok(Some(data))
}

pub async fn discover(alias: &str, args: &[&str]) -> Result<BTreeMap<String, Dataset>> {
    let ["--schema", schema, rest @ ..] = args else {
        return Err("expected --schema NAME [--table NAME ...]".into());
    };
    if !valid_alias(alias) || !plain(schema) {
        return Err("expected postgres://alias --schema NAME without credentials".into());
    }
    let tables = discover::tables(rest)?;
    let mut conn = connection(alias, false).await?;
    let mut tx = read_only(&mut conn).await?;
    let mut datasets = catalog(&mut tx, schema, &tables).await?;
    datasets.retain(|name, data| {
        if data.key.is_empty() || !plain(name) || !data.fields.keys().all(|f| plain(f)) {
            eprintln!("Skipped {name:?}: requires a readable single-column primary key and plain identifiers");
            return false;
        }
        data.source = format!("postgres://{alias}/{schema}/{name}");
        println!("{name}: primary key {}", data.key);
        true
    });
    let links: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text,a.attname::text,t.relname::text,b.attname::text
         FROM pg_constraint f JOIN pg_class c ON c.oid=f.conrelid
         JOIN pg_namespace n ON n.oid=c.relnamespace
         JOIN pg_class t ON t.oid=f.confrelid AND t.relnamespace=c.relnamespace
         JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum=f.conkey[1]
         JOIN pg_attribute b ON b.attrelid=t.oid AND b.attnum=f.confkey[1]
         WHERE n.nspname=$1 AND f.contype='f' AND cardinality(f.conkey)=1 ORDER BY 1,2,3",
    )
    .bind(schema)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    discover::link(&mut datasets, links);
    Ok(datasets)
}

/// A source table as DataFusion sees it. Registration checks the catalog, columns and scope; rows
/// are read only when a query scans the table, and only the columns that query uses.
#[derive(Clone)]
pub struct Table {
    alias: String,
    shared: bool,
    /// `FROM ... WHERE ...` with `$n` placeholders for `binds`.
    from: String,
    binds: Vec<String>,
    /// The tenant's coverage is checked in the same transaction as the read.
    coverage: Coverage,
    schema: SchemaRef,
    /// The connection registration used, kept for the first scan.
    conn: Arc<std::sync::Mutex<Option<PgConnection>>>,
    deadline: Option<tokio::time::Instant>,
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("postgres::Table").field("from", &self.from).finish()
    }
}

pub async fn table(path: &str, ob: &Object, schema_only: bool, predicates: &[(&str, &str)], private: &[String], fresh: Option<&materialize::Range>) -> Result<Table> {
    let (alias, schema, table) = source(path)?;
    let shared = !predicates.is_empty();
    let mut conn = connection(alias, shared).await?;
    let mut tx = read_only(&mut conn).await?;
    let mut tables = catalog(&mut tx, schema, &[table.to_owned()]).await?;
    let data = tables.remove(table).ok_or("missing table")?;
    let mut fields = vec![];
    for name in ob.properties.keys().chain(private) {
        let ty = data.fields.get(name).ok_or(format!("missing or unreadable column {table}.{name}"))?;
        fields.push(Field::new(name, ty.clone(), true));
    }
    let mut conditions = vec![];
    let mut binds = vec![];
    for (i, (key, value)) in predicates.iter().enumerate() {
        let text: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM pg_attribute a JOIN pg_class c ON a.attrelid=c.oid
            JOIN pg_namespace n ON c.relnamespace=n.oid WHERE n.nspname=$1 AND c.relname=$2 AND a.attname=$3
            AND a.atttypid IN ('text'::regtype,'varchar'::regtype) AND NOT a.attisdropped)",
        )
        .bind(schema)
        .bind(table)
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        if !text || !data.fields.contains_key(*key) {
            return Err("scope requires readable text columns".into());
        }
        if ob.source_acl.as_deref() == Some(*key) {
            conditions.push(format!(r#"(SELECT bool_and(jsonb_typeof(member) = 'string')
                AND bool_or((member #>> '{{}}') COLLATE "C" = ${}::text)
                FROM jsonb_array_elements("{key}"::jsonb) AS acl(member))"#, i + 1));
        } else {
            conditions.push(format!(r#""{key}"::text COLLATE "C" = ${}"#, i + 1));
        }
        binds.push(value.to_string());
    }
    let coverage = match (&ob.materialize, fresh) {
        (Some(rule), _) => {
            let tenant = predicates.first().ok_or("aggregate requires tenant")?.1;
            if let Some(range) = fresh {
                let n = binds.len();
                conditions.push(format!(r#""{0}" >= ${1}::text::date AND "{0}" < ${2}::text::date + interval '1 month'"#, rule.date, n + 1, n + 2));
                binds.extend([range.start.clone(), range.end.clone()]);
            }
            Some((rule.clone(), tenant.to_string(), fresh.cloned()))
        }
        (None, Some(_)) => return Err("summary required".into()),
        (None, None) => None,
    };
    // Checked here too, so a stale summary fails every read, even one that never scans it (LIMIT 0).
    if !schema_only {
        check_coverage(&coverage, &mut tx).await?;
    }
    tx.commit().await?;
    // All identifiers pass plain() before interpolation. No caller SQL reaches PostgreSQL.
    let mut from = format!(r#" FROM "{schema}"."{table}""#);
    if !conditions.is_empty() {
        from.push_str(" WHERE ");
        from.push_str(&conditions.join(" AND "));
    }
    Ok(Table { alias: alias.to_string(), shared, from, binds, coverage, schema: Arc::new(Schema::new(fields)), conn: Arc::new(std::sync::Mutex::new(Some(conn))), deadline: serve::limits::deadline() })
}

type Coverage = Option<(materialize::Rule, String, Option<materialize::Range>)>;

async fn check_coverage(coverage: &Coverage, tx: &mut PgConnection) -> Result<()> {
    if let Some((rule, tenant, fresh)) = coverage {
        match fresh {
            Some(range) => rule.check_range(tx, tenant, range).await?,
            None => rule.verify(tx, tenant).await.map_err(|_| "aggregate coverage unavailable, check status")?,
        }
    }
    Ok(())
}

pub(crate) fn comparison(filter: &Expr) -> Option<(&Expr, &'static str, &ScalarValue)> {
    let Expr::BinaryExpr(binary) = filter else { return None };
    let (expr, op, value) = match (binary.left.as_ref(), binary.right.as_ref()) {
        (expr, Expr::Literal(v, _)) => (expr, binary.op, v),
        (Expr::Literal(v, _), expr) => (expr, binary.op.swap()?, v),
        _ => return None,
    };
    let op = match op {
        Operator::Eq => "=",
        Operator::NotEq => "<>",
        Operator::Lt => "<",
        Operator::LtEq => "<=",
        Operator::Gt => ">",
        Operator::GtEq => ">=",
        _ => return None,
    };
    Some((expr, op, value))
}

impl Table {
    // Use the same translation for planning and execution. Only schema names and fixed operators enter SQL.
    fn predicate(&self, filter: &Expr, param: usize) -> Option<(String, Option<String>)> {
        let column = |expr: &Expr| {
            let Expr::Column(c) = expr else { return None };
            self.schema.field_with_name(&c.name).ok()
        };
        // DataFusion simplifies flag = true/false to flag or NOT flag.
        if matches!(filter, Expr::Column(_) | Expr::Not(_)) {
            let (expr, op) = match filter {
                Expr::Not(expr) => (expr.as_ref(), "NOT "),
                _ => (filter, ""),
            };
            let field = column(expr)?;
            return (field.data_type() == &DataType::Boolean).then(|| (format!(r#"{op}"{}""#, field.name()), None));
        }
        if let Expr::IsNull(expr) | Expr::IsNotNull(expr) = filter {
            let field = column(expr)?;
            let test = if matches!(filter, Expr::IsNull(_)) { "IS NULL" } else { "IS NOT NULL" };
            // Composite PostgreSQL values have different NULL tests before conversion to text.
            let cast = if field.data_type() == &DataType::Utf8 { "::text" } else { "" };
            return Some((format!(r#""{}"{cast} {test}"#, field.name()), None));
        }
        let (expr, op, value) = comparison(filter)?;
        let (field, ty) = match expr {
            Expr::Cast(c) if c.field.data_type() == &DataType::Utf8 => {
                let field = column(&c.expr)?;
                if !matches!(field.data_type(), DataType::Int16 | DataType::Int32 | DataType::Int64 | DataType::Utf8) {
                    return None;
                }
                (field, &DataType::Utf8)
            }
            _ => {
                let field = column(expr)?;
                (field, field.data_type())
            }
        };
        let name = field.name();
        let (cast, bind) = match (ty, value) {
            (DataType::Int16 | DataType::Int32 | DataType::Int64,
                ScalarValue::Int16(Some(_)) | ScalarValue::Int32(Some(_)) | ScalarValue::Int64(Some(_))) =>
                ("::bigint", value.to_string()),
            (DataType::Boolean, ScalarValue::Boolean(Some(v))) => ("::boolean", v.to_string()),
            (DataType::Date32, ScalarValue::Date32(Some(days))) => {
                let date = chrono::NaiveDate::from_epoch_days(*days)?;
                if !(1..=9999).contains(&chrono::Datelike::year(&date)) { return None; }
                ("::date", date.to_string())
            }
            (DataType::Utf8, ScalarValue::Utf8(Some(v)) | ScalarValue::Utf8View(Some(v)) | ScalarValue::LargeUtf8(Some(v)))
                if !v.contains('\0') => {
                // Keep integer indexes usable for get() without treating "01" as "1".
                if op == "=" && field.data_type().is_signed_integer()
                    && let Ok(id) = v.parse::<i64>() && id.to_string() == *v
                {
                    return Some((format!(r#""{name}" = ${param}::text::bigint"#), Some(v.clone())));
                }
                // Match Arrow's byte ordering, including for UUIDs and other sources exposed as strings.
                return Some((format!(r#""{name}"::text COLLATE "C" {op} ${param}"#), Some(v.clone())));
            }
            _ => return None,
        };
        Some((format!(r#""{name}" {op} ${param}::text{cast}"#), Some(bind)))
    }

    async fn read(self, ctx: Arc<TaskContext>, out: tokio::sync::mpsc::Sender<datafusion::error::Result<RecordBatch>>) -> Result<()> {
        let kept = self.conn.lock().expect("connection lock").take();
        let mut conn = match kept {
            Some(c) => c,
            None => connection(&self.alias, self.shared).await?,
        };
        let mut tx = read_only(&mut conn).await?;
        serve::limits::statement_timeout_at(&mut tx, self.deadline).await?;
        check_coverage(&self.coverage, &mut tx).await?;
        let schema = self.schema;
        let select: Vec<_> = schema.fields().iter().map(|f| format!(r#""{}"::text"#, f.name())).collect();
        let sql = format!("SELECT {}{}", select.join(", "), self.from);
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for value in self.binds {
            query = query.bind(value);
        }
        let mut rows = query.fetch(&mut *tx);
        let memory = MemoryConsumer::new("PostgreSQL scan").register(ctx.memory_pool());
        let size = ctx.session_config().batch_size();
        // Wait for the previous batch to leave the queue before allocating another.
        while let Ok(slot) = out.reserve().await {
            memory.free();
            let mut cols = vec![Vec::<Option<String>>::new(); schema.fields().len()];
            let mut count = 0;
            while count < size {
                let Some(row) = rows.try_next().await? else { break };
                count += 1;
                memory.try_grow(64)?;
                for (i, col) in cols.iter_mut().enumerate() {
                    let value: Option<&str> = row.try_get(i)?;
                    memory.try_grow(64 + 2 * value.map_or(0, str::len))?;
                    col.push(value.map(str::to_owned));
                }
            }
            if count == 0 { break; }
            let batch = if cols.is_empty() {
                let options = datafusion::arrow::array::RecordBatchOptions::new().with_row_count(Some(count));
                RecordBatch::try_new_with_options(schema.clone(), vec![], &options)?
            } else {
                cast(cols, schema.clone())?
            };
            slot.send(Ok(batch));
            if count < size { break; }
        }
        drop(rows);
        tx.commit().await?;
        Ok(())
    }
}

impl PartitionStream for Table {
    fn schema(&self) -> &SchemaRef { &self.schema }

    fn execute(&self, ctx: Arc<TaskContext>) -> SendableRecordBatchStream {
        let mut stream = RecordBatchReceiverStreamBuilder::new(self.schema.clone(), 1);
        let out = stream.tx();
        let scan = self.clone();
        stream.spawn(async move { scan.read(ctx, out).await.map_err(datafusion::error::DataFusionError::External) });
        stream.build()
    }
}

#[async_trait::async_trait]
impl datafusion::catalog::TableProvider for Table {
    fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }

    fn table_type(&self) -> datafusion::datasource::TableType {
        datafusion::datasource::TableType::Base
    }

    fn supports_filters_pushdown(&self, filters: &[&Expr]) -> datafusion::error::Result<Vec<TableProviderFilterPushDown>> {
        Ok(filters.iter().map(|filter| {
            if self.predicate(filter, 1).is_some() {
                TableProviderFilterPushDown::Exact
            } else {
                TableProviderFilterPushDown::Unsupported
            }
        }).collect())
    }

    async fn scan(
        &self, _: &dyn datafusion::catalog::Session, projection: Option<&[usize]>, filters: &[Expr], limit: Option<usize>,
    ) -> datafusion::error::Result<Arc<dyn datafusion::physical_plan::ExecutionPlan>> {
        let schema = Arc::new(match projection {
            Some(p) => self.schema.project(p)?,
            None => self.schema.as_ref().clone(),
        });
        let mut scan = self.clone();
        scan.schema = schema.clone();
        for (i, filter) in filters.iter().enumerate() {
            let (condition, value) = self.predicate(filter, scan.binds.len() + 1).ok_or_else(|| datafusion::error::DataFusionError::Internal("unsupported PostgreSQL scan filter".into()))?;
            scan.from.push_str(if i == 0 && self.binds.is_empty() { " WHERE " } else { " AND " });
            scan.from.push_str(&condition);
            scan.binds.extend(value);
        }
        if let Some(n) = limit {
            scan.from.push_str(&format!(" LIMIT {n}"));
        }
        Ok(Arc::new(StreamingTableExec::try_new(schema, vec![Arc::new(scan)], None, [], false, limit)?))
    }
}

pub fn cast(cols: Vec<Vec<Option<String>>>, schema_ref: Arc<Schema>) -> Result<RecordBatch> {
    let options = CastOptions { safe: false, ..Default::default() };
    let mut arrays = vec![];
    for (col, field) in cols.into_iter().zip(schema_ref.fields()) {
        arrays.push(cast_with_options(&StringArray::from(col), field.data_type(), &options)?);
    }
    Ok(RecordBatch::try_new(schema_ref, arrays)?)
}
