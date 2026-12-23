//! Source connections never run edit-log setup or accept user SQL.
use super::*;
use crate::discover::Dataset;
use datafusion::arrow::compute::{CastOptions, cast_with_options};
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

pub async fn batch(path: &str, ob: &Object, schema_only: bool, predicates: &[(&str, &str)], private: &[String], fresh: Option<&materialize::Range>) -> Result<RecordBatch> {
    let (alias, schema, table) = source(path)?;
    let mut conn = connection(alias, !predicates.is_empty()).await?;
    let mut tx = read_only(&mut conn).await?;
    let mut tables = catalog(&mut tx, schema, &[table.to_owned()]).await?;
    let data = tables.remove(table).ok_or("missing table")?;
    let mut fields = vec![];
    let mut select = vec![];
    for name in ob.properties.keys().chain(private) {
        let ty = data.fields.get(name).ok_or(format!("missing or unreadable column {table}.{name}"))?;
        fields.push(Field::new(name, ty.clone(), true));
        select.push(format!(r#""{name}"::text"#));
    }
    let mut conditions = vec![];
    for (i, (key, _)) in predicates.iter().enumerate() {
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
        conditions.push(format!(r#""{key}"::text COLLATE "C" = ${}"#, i + 1));
    }
    let schema_ref = Arc::new(Schema::new(fields));
    if schema_only {
        tx.commit().await?;
        return Ok(RecordBatch::new_empty(schema_ref));
    }
    if let Some(rule) = &ob.materialize {
        let tenant = predicates.first().ok_or("aggregate requires tenant")?.1;
        if let Some(range) = fresh {
            rule.check_range(&mut tx, tenant, range).await?;
            let n = predicates.len();
            conditions.push(format!(r#""{0}" >= ${1}::text::date AND "{0}" < ${2}::text::date + interval '1 month'"#, rule.date, n+1, n+2));
        } else {
            rule.verify(&mut tx, tenant).await.map_err(|_| "aggregate coverage unavailable, check status")?;
        }
    } else if fresh.is_some() {
        return Err("summary required".into());
    }
    // All identifiers pass plain() before interpolation. No caller SQL reaches PostgreSQL.
    let mut sql = format!(r#"SELECT {} FROM "{schema}"."{table}""#, select.join(", "));
    if !conditions.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));
    }
    // shortcut: materialise each configured projection, add streaming and pushdown for large sources.
    let mut cols = vec![Vec::<Option<String>>::new(); select.len()];
    let mut query = sqlx::query(AssertSqlSafe(sql));
    for (_, value) in predicates {
        query = query.bind(value);
    }
    if let Some(range) = fresh {
        query = query.bind(&range.start).bind(&range.end);
    }
    let mut rows = query.fetch(&mut *tx);
    while let Some(row) = rows.try_next().await? {
        for (i, col) in cols.iter_mut().enumerate() {
            let value: Option<&str> = row.try_get(i)?;
            serve::limits::reserve(64 + 2 * value.map_or(0, str::len))?;
            col.push(value.map(str::to_owned));
        }
    }
    drop(rows);
    tx.commit().await?;
    cast(cols, schema_ref)
}

pub fn cast(cols: Vec<Vec<Option<String>>>, schema_ref: Arc<Schema>) -> Result<RecordBatch> {
    let options = CastOptions { safe: false, ..Default::default() };
    let mut arrays = vec![];
    for (col, field) in cols.into_iter().zip(schema_ref.fields()) {
        arrays.push(cast_with_options(&StringArray::from(col), field.data_type(), &options)?);
    }
    Ok(RecordBatch::try_new(schema_ref, arrays)?)
}
