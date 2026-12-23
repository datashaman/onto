use super::*;
use sqlx::{
    MySqlConnection,
    mysql::{MySqlConnectOptions, MySqlSslMode},
};

pub(super) async fn open(engine: &str, alias: &str, schema: &str) -> Result<MySqlConnection> {
    let var = format!("{}_DATABASE_URL", alias.to_ascii_uppercase());
    let url = std::env::var(&var).map_err(|_| format!("set {var} for the source"))?;
    let parsed = reqwest::Url::parse(&url).map_err(|_| format!("invalid {var}"))?;
    if !url.starts_with("mysql://")
        || parsed.fragment().is_some()
        || parsed.query_pairs().any(|(k, _)| !matches!(k.as_ref(), "ssl-ca" | "ssl-mode" | "sslmode" | "socket"))
    {
        return Err(format!("invalid connection options in {var}").into());
    }
    let opts = url.parse::<MySqlConnectOptions>().map_err(|_| format!("invalid {var}"))?;
    if opts.get_database() != Some(schema) {
        return Err(format!("check database in {var}").into());
    }
    let mode = if opts.get_socket().is_some() { MySqlSslMode::Disabled } else { MySqlSslMode::VerifyIdentity };
    let mut db = MySqlConnection::connect_with(&opts.ssl_mode(mode))
        .await
        .map_err(|_| format!("cannot connect using {var}, check TLS and credentials"))?;
    verify(&mut db, engine)
        .await
        .map_err(|_| format!("check {engine} engine and use a dedicated SELECT-only account in {var}"))?;
    Ok(db)
}

async fn verify(db: &mut MySqlConnection, engine: &str) -> Result<()> {
    let version: String = sqlx::query_scalar("SELECT VERSION()").fetch_one(&mut *db).await?;
    if version.contains("MariaDB") != (engine == "mariadb") {
        return Err("wrong engine".into());
    }
    // Only direct SELECT and USAGE grants. Roles and unfamiliar grant forms fail closed.
    let mut grants: Vec<String> = sqlx::query_scalar("SHOW GRANTS").fetch_all(&mut *db).await?;
    if engine == "mariadb" {
        grants.extend(sqlx::query_scalar::<_, String>("SHOW GRANTS FOR PUBLIC").fetch_all(&mut *db).await?);
    } else {
        let roles: String = sqlx::query_scalar("SELECT CURRENT_ROLE()").fetch_one(&mut *db).await?;
        if roles != "NONE" {
            return Err("active role".into());
        }
    }
    if grants.is_empty()
        || grants.iter().any(|g| {
            !(g.starts_with("GRANT USAGE ON ") || g.starts_with("GRANT SELECT ON ")) || g.contains("WITH GRANT OPTION")
        })
    {
        return Err("unsafe grants".into());
    }
    // MySQL 8.4 rejects transaction control in the prepared statement protocol.
    sqlx::Executor::execute(db, "START TRANSACTION READ ONLY").await?;
    Ok(())
}

fn column(ty: &str) -> Option<DataType> {
    let base = ty.split(['(', ' ']).next()?;
    Some(match base {
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" if ty.contains("unsigned") => DataType::UInt64,
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" => DataType::Int64,
        "float" | "double" => DataType::Float64,
        "varchar" | "char" | "text" | "tinytext" | "mediumtext" | "longtext" => DataType::Utf8,
        "decimal" => {
            let (p, s) = ty.strip_prefix("decimal(")?.split_once(')')?.0.split_once(',')?;
            let p = p.parse::<u8>().ok()?;
            let s = s.parse::<u8>().ok()?;
            if p > 38 || s > p {
                return None;
            }
            DataType::Decimal128(p, s as i8)
        }
        _ => return None,
    })
}

pub(super) async fn catalog(db: &mut MySqlConnection, tables: &[String], discover: bool) -> Result<(Tables, Links)> {
    let mut out = Tables::new();
    let mut rows = sqlx::query(
        "SELECT c.TABLE_NAME,c.COLUMN_NAME,c.COLUMN_TYPE,k.pk,c.EXTRA,c.PRIVILEGES,c.IS_NULLABLE
        FROM information_schema.COLUMNS c JOIN information_schema.TABLES t
        ON t.TABLE_SCHEMA=c.TABLE_SCHEMA AND t.TABLE_NAME=c.TABLE_NAME
        LEFT JOIN (SELECT TABLE_SCHEMA,TABLE_NAME,MIN(COLUMN_NAME) AS pk
                   FROM information_schema.KEY_COLUMN_USAGE
                   WHERE TABLE_SCHEMA=DATABASE() AND CONSTRAINT_NAME='PRIMARY'
                   GROUP BY TABLE_SCHEMA,TABLE_NAME HAVING COUNT(*)=1) k
        ON k.TABLE_SCHEMA=c.TABLE_SCHEMA AND k.TABLE_NAME=c.TABLE_NAME
        WHERE c.TABLE_SCHEMA=DATABASE() AND t.TABLE_TYPE='BASE TABLE' AND (? IS NULL OR c.TABLE_NAME=?)
        ORDER BY c.TABLE_NAME,c.ORDINAL_POSITION",
    )
    .bind(if discover { None } else { tables.first() })
    .bind(if discover { None } else { tables.first() })
    .fetch(&mut *db);
    while let Some(row) = rows.try_next().await? {
        let table: String = row.try_get(0)?;
        if !tables.is_empty() && !tables.contains(&table) {
            continue;
        }
        let name: String = row.try_get(1)?;
        let data = out.entry(table.clone()).or_default();
        if let Some(pk) = row.try_get::<Option<&str>, _>(3)? {
            data.key = pk.to_owned();
        }
        let extra = row.try_get::<&str, _>(4)?.to_ascii_lowercase();
        if let Some(ty) = column(row.try_get(2)?)
            && plain(&name)
            && !extra.contains("invisible")
            && !extra.contains(" generated")
            && row.try_get::<&str, _>(5)?.split(',').any(|v| v == "select")
        {
            data.nullable.insert(name.clone(), row.try_get::<&str, _>(6)? == "YES");
            data.fields.insert(name, ty);
        } else if discover {
            eprintln!("Skipped unsupported column {table:?}.{name:?}");
        }
    }
    drop(rows);
    if !discover {
        return Ok((out, Vec::new()));
    }
    let links = sqlx::query_as(
        "SELECT TABLE_NAME,COLUMN_NAME,REFERENCED_TABLE_NAME,REFERENCED_COLUMN_NAME
        FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA=DATABASE() AND REFERENCED_TABLE_SCHEMA=DATABASE()
        AND REFERENCED_TABLE_NAME IS NOT NULL AND (TABLE_NAME,CONSTRAINT_NAME) IN (
           SELECT TABLE_NAME,CONSTRAINT_NAME FROM information_schema.KEY_COLUMN_USAGE
           WHERE TABLE_SCHEMA=DATABASE() GROUP BY TABLE_NAME,CONSTRAINT_NAME HAVING COUNT(*)=1)",
    )
    .fetch_all(db)
    .await?;
    Ok((out, links))
}

pub(super) async fn read(mut db: MySqlConnection, table: &str, ob: &Object, schema_only: bool) -> Result<RecordBatch> {
    let (tables, _) = catalog(&mut db, &[table.into()], false).await?;
    let schema = projection(tables, table, ob)?;
    if schema_only {
        return Ok(RecordBatch::new_empty(schema));
    }
    // Only a single prepared projection, with validated identifiers. Keep decimal and unsigned text exact.
    let names =
        ob.properties.keys().map(|n| format!("CAST(`{n}` AS CHAR CHARACTER SET utf8mb4)")).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT {names} FROM `{table}`");
    let mut cols = vec![Vec::new(); ob.properties.len()];
    let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(&mut db);
    while let Some(row) = rows.try_next().await? {
        for (i, col) in cols.iter_mut().enumerate() {
            let value: Option<&str> = row.try_get(i)?;
            serve::limits::reserve(64 + 2 * value.map_or(0, str::len))?;
            col.push(value.map(str::to_owned));
        }
    }
    finish(cols, schema, ob)
}
