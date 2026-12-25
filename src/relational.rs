//! Local read-only databases. Only declared projections cross into DataFusion.
use super::*;
use discover::Dataset;
use sqlx::{AssertSqlSafe, Connection, Row};
use std::path::{Path, PathBuf};
use datafusion::{
    catalog::{Session, TableProvider},
    error::{DataFusionError, Result as DfResult},
    execution::{TaskContext, memory_pool::MemoryConsumer},
    logical_expr::{TableProviderFilterPushDown as Pushdown, TableType},
    physical_plan::{ExecutionPlan, SendableRecordBatchStream, stream::RecordBatchReceiverStreamBuilder, streaming::{PartitionStream, StreamingTableExec}},
};

mod mysql;
mod sqlite;

type Tables = BTreeMap<String, Dataset>;
type Links = Vec<(String, String, String, String)>;

pub fn matches(path: &str) -> bool {
    ["sqlite:", "mysql:", "mariadb:"].iter().any(|s| path.starts_with(s))
}

pub(crate) fn database(path: &str) -> Result<(&str, &str, &str)> {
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

enum Db {
    Sqlite(sqlx::SqliteConnection),
    Mysql(sqlx::MySqlConnection),
}

async fn connect(dir: &Path, base: &str, name: &str) -> Result<(Db, Dataset)> {
    let (engine, location, schema) = database(base)?;
    let names = &[name.to_owned()];
    let (db, mut tables) = if engine == "sqlite" {
        let mut db = sqlite::open(dir, location).await?;
        let tables = sqlite::catalog(&mut db, names, false).await?.0;
        (Db::Sqlite(db), tables)
    } else {
        let mut db = mysql::open(engine, location, schema).await?;
        let tables = mysql::catalog(&mut db, names, false).await?.0;
        (Db::Mysql(db), tables)
    };
    Ok((db, tables.remove(name).ok_or("missing table")?))
}

#[derive(Clone)]
pub struct Table {
    dir: PathBuf,
    base: String,
    name: String,
    schema: Arc<Schema>,
    key: String,
    discovery: bool,
    first: Arc<std::sync::Mutex<Option<Db>>>,
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("relational::Table").field(&self.name).finish()
    }
}

pub async fn table(dir: &Path, path: &str, ob: &Object) -> Result<Table> {
    let (base, name) = source(path)?;
    let (db, data) = connect(dir, base, name).await?;
    if data.key != ob.key { return Err("primary key changed".into()); }
    let mut fields = vec![];
    for name in ob.properties.keys() {
        let ty = data.fields.get(name).ok_or("unsupported column")?;
        fields.push(Field::new(name, ty.clone(), true));
    }
    Ok(Table {
        dir: dir.into(), base: base.into(), name: name.into(), schema: Arc::new(Schema::new(fields)),
        key: ob.key.clone(), discovery: ob.discovery_scan, first: Arc::new(std::sync::Mutex::new(Some(db))),
    })
}

impl Table {
    fn sqlite(&self) -> bool { self.base.starts_with("sqlite:") }

    fn predicate(&self, filter: &Expr) -> Option<(String, Option<String>)> {
        if let Expr::IsNull(expr) | Expr::IsNotNull(expr) = filter {
            let Expr::Column(c) = expr.as_ref() else { return None };
            let name = self.schema.field_with_name(&c.name).ok()?.name();
            let test = if matches!(filter, Expr::IsNull(_)) { "IS NULL" } else { "IS NOT NULL" };
            return Some((format!("`{name}` {test}"), None));
        }
        let (expr, op, value) = postgres::comparison(filter)?;
        let (expr, as_text) = match expr {
            Expr::Cast(c) if c.field.data_type() == &DataType::Utf8 => (c.expr.as_ref(), true),
            _ => (expr, false),
        };
        let Expr::Column(c) = expr else { return None };
        let field = self.schema.field_with_name(&c.name).ok()?;
        let col = format!("`{}`", field.name());
        let ty = field.data_type();
        let (condition, bind, storage) = match value {
            ScalarValue::Int64(Some(_)) | ScalarValue::UInt64(Some(_))
                if !as_text && &value.data_type() == ty => {
                let cast = if self.sqlite() { "INTEGER" } else { "DECIMAL(20,0)" };
                (format!("{col} {op} CAST(? AS {cast})"), value.to_string(), "integer")
            }
            ScalarValue::Utf8(Some(v)) | ScalarValue::Utf8View(Some(v)) | ScalarValue::LargeUtf8(Some(v))
                if ty == &DataType::Utf8 || (as_text && ty.is_integer()) => {
                let sql = if self.sqlite() {
                    format!("CAST({col} AS TEXT) COLLATE BINARY {op} ?")
                } else {
                    format!("CAST(CAST({col} AS CHAR CHARACTER SET utf8mb4) AS BINARY) {op} CAST(? AS BINARY)")
                };
                (sql, v.clone(), if ty.is_integer() { "integer" } else { "text" })
            }
            _ => return None,
        };
        // SQLite affinity permits malformed values. Keep those rows for the decoder to reject.
        let sql = if self.sqlite() {
            format!("({condition} OR typeof({col}) NOT IN ('null','{storage}'))")
        } else { condition };
        Some((sql, Some(bind)))
    }
}

#[derive(Clone)]
struct Scan {
    table: Table,
    schema: Arc<Schema>,
    sql: String,
    binds: Vec<String>,
}

impl std::fmt::Debug for Scan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.table.fmt(f) }
}

#[async_trait::async_trait]
impl TableProvider for Table {
    fn schema(&self) -> Arc<Schema> { self.schema.clone() }
    fn table_type(&self) -> TableType { TableType::Base }

    fn supports_filters_pushdown(&self, filters: &[&Expr]) -> DfResult<Vec<Pushdown>> {
        Ok(filters.iter().map(|f| match self.predicate(f) {
            None => Pushdown::Unsupported,
            Some(_) if self.sqlite() => Pushdown::Inexact,
            Some(_) => Pushdown::Exact,
        }).collect())
    }

    async fn scan(&self, _: &dyn Session, projection: Option<&[usize]>, filters: &[Expr], limit: Option<usize>) -> DfResult<Arc<dyn ExecutionPlan>> {
        let schema = match projection {
            Some(p) => Arc::new(self.schema.project(p)?),
            None => self.schema.clone(),
        };
        let mut names = schema.fields().iter().map(|f| {
            let name = f.name();
            if self.sqlite() { format!("`{name}`") } else { format!("CAST(`{name}` AS CHAR CHARACTER SET utf8mb4)") }
        }).collect::<Vec<_>>();
        if names.is_empty() { names.push("1".into()); }
        let prefix = if self.sqlite() { "main." } else { "" };
        let mut sql = format!("SELECT {} FROM {prefix}`{}`", names.join(","), self.name);
        let mut binds = vec![];
        for (i, filter) in filters.iter().enumerate() {
            let (condition, value) = self.predicate(filter).ok_or_else(|| DataFusionError::Internal("unsupported database filter".into()))?;
            sql.push_str(if i == 0 { " WHERE " } else { " AND " });
            sql.push_str(&condition);
            binds.extend(value);
        }
        if let Some(n) = limit { sql.push_str(&format!(" LIMIT {n}")); }
        let scan = Scan { table: self.clone(), schema: schema.clone(), sql, binds };
        Ok(Arc::new(StreamingTableExec::try_new(schema, vec![Arc::new(scan)], None, [], false, limit)?))
    }
}

type Output = tokio::sync::mpsc::Sender<DfResult<RecordBatch>>;

impl PartitionStream for Scan {
    fn schema(&self) -> &Arc<Schema> { &self.schema }

    fn execute(&self, ctx: Arc<TaskContext>) -> SendableRecordBatchStream {
        let mut stream = RecordBatchReceiverStreamBuilder::new(self.schema.clone(), 1);
        let out = stream.tx();
        let scan = self.clone();
        stream.spawn(async move {
            scan.read(ctx, out).await.map_err(|e| match e.downcast::<DataFusionError>() {
                Ok(e) => *e,
                Err(_) => DataFusionError::Execution("cannot read database source, check permissions, primary key and column types".into()),
            })
        });
        stream.build()
    }
}

impl Scan {
    async fn read(self, ctx: Arc<TaskContext>, out: Output) -> Result<()> {
        let t = &self.table;
        let first = t.first.lock().expect("connection lock").take();
        let db = if let Some(db) = first { db } else {
            let (db, data) = connect(&t.dir, &t.base, &t.name).await?;
            if data.key != t.key || t.schema.fields().iter().any(|f| data.fields.get(f.name()) != Some(f.data_type())) {
                return Err("source changed".into());
            }
            db
        };
        match db {
            Db::Sqlite(mut db) => {
                // SQLite permits NULL primary keys. A user filter must never hide one.
                if !t.discovery {
                    let sql = format!("SELECT 1 FROM main.`{}` WHERE `{}` IS NULL LIMIT 1", t.name, t.key);
                    if sqlx::query(AssertSqlSafe(sql)).fetch_optional(&mut db).await?.is_some() {
                        return Err("null key".into());
                    }
                }
                let mut query = sqlx::query(AssertSqlSafe(self.sql));
                for value in self.binds { query = query.bind(value); }
                batches(query.fetch(&mut db), sqlite::value, self.schema, ctx, out).await
            }
            Db::Mysql(mut db) => {
                let mut query = sqlx::query(AssertSqlSafe(self.sql));
                for value in self.binds { query = query.bind(value); }
                batches(query.fetch(&mut db), |row, i, _| Ok(row.try_get(i)?), self.schema, ctx, out).await
            }
        }
    }
}

async fn batches<R>(
    mut rows: futures::stream::BoxStream<'_, sqlx::Result<R>>,
    value: fn(&R, usize, &DataType) -> Result<Option<String>>,
    schema: Arc<Schema>, ctx: Arc<TaskContext>, out: Output,
) -> Result<()> {
    let memory = MemoryConsumer::new("Database scan").register(ctx.memory_pool());
    let size = ctx.session_config().batch_size();
    while let Ok(slot) = out.reserve().await {
        memory.free();
        let mut cols = vec![Vec::new(); schema.fields().len()];
        let mut count = 0;
        while count < size {
            let Some(row) = rows.try_next().await? else { break };
            count += 1;
            memory.try_grow(64)?;
            for (i, col) in cols.iter_mut().enumerate() {
                let cell = value(&row, i, schema.field(i).data_type())?;
                memory.try_grow(64 + 2 * cell.as_ref().map_or(0, String::len))?;
                col.push(cell);
            }
        }
        if count == 0 { break; }
        let batch = if cols.is_empty() {
            let options = datafusion::arrow::array::RecordBatchOptions::new().with_row_count(Some(count));
            RecordBatch::try_new_with_options(schema.clone(), vec![], &options)?
        } else {
            postgres::cast(cols, schema.clone())?
        };
        slot.send(Ok(batch));
        if count < size { break; }
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_streams_projected_batches_and_stops_early() {
    use sqlx::Executor;
    let dir = tempfile::tempdir().unwrap();
    let opts = sqlx::sqlite::SqliteConnectOptions::new().filename(dir.path().join("data.db")).create_if_missing(true);
    let mut db = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
    db.execute("CREATE TABLE items(id INTEGER PRIMARY KEY, n INTEGER);
                INSERT INTO items VALUES(1, 1), (2, 2), (3, 'bad')").await.unwrap();
    let o = load("objects:\n  Items:\n    source: sqlite://./data.db#items\n    key: id\n    properties: { id: {}, n: {} }\npurposes: {}\n").unwrap();
    let ob = &o.objects["Items"];
    let ctx = SessionContext::new_with_config(SessionConfig::new().with_batch_size(2));
    let provider = table(dir.path(), ob.source.as_deref().unwrap(), ob).await.unwrap();
    ctx.register_table("items", Arc::new(provider)).unwrap();
    let mut stream = ctx.sql("SELECT id FROM items").await.unwrap().execute_stream().await.unwrap();
    for n in [2, 1] {
        assert_eq!(stream.try_next().await.unwrap().unwrap().num_rows(), n);
    }
    assert!(stream.try_next().await.unwrap().is_none());
    assert!(ctx.sql("SELECT n FROM items LIMIT 2").await.unwrap().collect().await.is_ok());
    assert!(ctx.sql("SELECT n FROM items").await.unwrap().collect().await.is_err());
}
