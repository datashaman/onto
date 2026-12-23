//! Local read-only databases. Only declared projections cross into DataFusion.
use super::*;
use discover::Dataset;
use sqlx::{AssertSqlSafe, Connection, Row};
use std::{collections::HashSet, path::Path};

mod mysql;
mod sqlite;

type Tables = BTreeMap<String, Dataset>;
type Links = Vec<(String, String, String, String)>;

pub fn matches(path: &str) -> bool {
    ["sqlite:", "mysql:", "mariadb:"].iter().any(|s| path.starts_with(s))
}

fn database(path: &str) -> Result<(&str, &str, &str)> {
    if let Some(file) = path.strip_prefix("sqlite://./") {
        if !file.contains(['?', '#', '%', '\\', ':'])
            && !file.chars().any(char::is_control)
            && file.split('/').all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".onto"))
        {
            return Ok(("sqlite", file, ""));
        }
        return Err("expected sqlite://./FILE inside the project".into());
    }
    if let Some((engine, rest)) = path.split_once("://")
        && matches!(engine, "mysql" | "mariadb")
        && let Some((alias, schema)) = rest.split_once('/')
        && postgres::valid_alias(alias)
        && plain(schema)
        && !["information_schema", "performance_schema", "sys", "mysql"].contains(&schema.to_ascii_lowercase().as_str())
    {
        return Ok((engine, alias, schema));
    }
    Err("expected mysql://alias/schema or mariadb://alias/schema without credentials".into())
}

pub fn source(path: &str) -> Result<(&str, &str)> {
    let sep = if path.starts_with("sqlite:") { '#' } else { '/' };
    let (base, table) = path.rsplit_once(sep).filter(|(_, t)| plain(t)).ok_or("expected a database source with a table")?;
    database(base)?;
    Ok((base, table))
}

pub async fn discover(dir: &str, args: &[&str]) -> Result<Tables> {
    let (base, rest) = if dir.starts_with("sqlite:") {
        (dir.to_owned(), args)
    } else {
        let ["--schema", schema, rest @ ..] = args else {
            return Err("expected --schema NAME [--table NAME ...]".into());
        };
        (format!("{dir}/{schema}"), rest)
    };
    let (engine, location, schema) = database(&base)?;
    let tables = discover::tables(rest)?;
    let (mut datasets, mut links) = if engine == "sqlite" {
        sqlite::catalog(&mut sqlite::open(Path::new("."), location).await?, &tables, true).await
    } else {
        mysql::catalog(&mut mysql::open(engine, location, schema).await?, &tables, true).await
    }
    .map_err(|_| "cannot inspect database metadata, check read permissions")?;
    datasets.retain(|name, data| {
        if !plain(name) || data.key.is_empty() || !data.fields.contains_key(&data.key) {
            eprintln!("Skipped {:?}: requires a supported single-column primary key and plain name", name);
            return false;
        }
        let sep = if engine == "sqlite" { '#' } else { '/' };
        data.source = format!("{base}{sep}{name}");
        println!("{name}: primary key {}", data.key);
        true
    });
    if tables.iter().any(|t| !datasets.contains_key(t)) {
        return Err("requested table missing, unsupported or unreadable".into());
    }
    links.sort();
    discover::link(&mut datasets, links);
    Ok(datasets)
}

pub async fn metadata(path: &str) -> Result<Option<discover::Dataset>> {
    let (base, table) = source(path)?;
    let (engine, location, schema) = database(base)?;
    let tables = &[table.to_owned()];
    if engine == "sqlite" {
        return Ok(sqlite::catalog(&mut sqlite::open(Path::new("."), location).await?, tables, false).await?.0.remove(table));
    }
    let mut db = mysql::open(engine, location, schema).await?;
    let data = mysql::catalog(&mut db, tables, false).await?.0.remove(table);
    if data.is_none() {
        // A hidden table is indistinguishable from a missing one in information_schema.
        let sql = format!("SELECT 1 FROM `{table}` LIMIT 0");
        if let Err(sqlx::Error::Database(e)) = sqlx::query(AssertSqlSafe(sql)).execute(&mut db).await
            && e.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>().is_some_and(|err| err.number() == 1146)
        {
            return Ok(None);
        }
        return Err("cannot inspect table".into());
    }
    Ok(data)
}

pub async fn batch(dir: &Path, path: &str, ob: &Object, schema_only: bool) -> Result<RecordBatch> {
    let (base, table) = source(path)?;
    let (engine, location, schema) = database(base)?;
    let result = if engine == "sqlite" {
        sqlite::read(sqlite::open(dir, location).await?, table, ob, schema_only).await
    } else {
        mysql::read(mysql::open(engine, location, schema).await?, table, ob, schema_only).await
    };
    result
        .map_err(|_| format!("cannot read {table}, check permissions, primary key, column types and service limits").into())
}

fn projection(mut tables: Tables, table: &str, ob: &Object) -> Result<Arc<Schema>> {
    let data = tables.remove(table).ok_or("missing table")?;
    if data.key != ob.key {
        return Err("primary key changed".into());
    }
    let mut fields = vec![];
    for name in ob.properties.keys() {
        let ty = data.fields.get(name).ok_or("unsupported column")?;
        fields.push(Field::new(name, ty.clone(), true));
    }
    Ok(Arc::new(Schema::new(fields)))
}

fn finish(cols: Vec<Vec<Option<String>>>, schema: Arc<Schema>, ob: &Object) -> Result<RecordBatch> {
    if ob.discovery_scan { return postgres::cast(cols, schema); }
    let mut keys = HashSet::new();
    for key in &cols[schema.index_of(&ob.key)?] {
        if !keys.insert(key.as_ref().ok_or("null key")?) {
            return Err("duplicate key".into());
        }
    }
    postgres::cast(cols, schema)
}
