//! Only operator builds open these connections. Identifiers are validated before quoting.
//! Values are always bound, including when loading generated staging tables.
use super::*;
use sqlx::{AnyConnection, AssertSqlSafe, Connection};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Pg,
    Sqlite,
    Mysql,
    Maria,
}

pub(super) struct Table<'a> {
    engine: Engine,
    alias: &'a str,
    schema: &'a str,
    name: &'a str,
}
impl<'a> Table<'a> {
    pub(super) fn parse(target: &'a str) -> Result<Self> {
        let (engine, alias, schema, name) = if target.starts_with("postgres://") {
            let (alias, schema, name) = postgres::source(target)?;
            (Engine::Pg, alias, schema, name)
        } else {
            let (base, name) = relational::source(target)?;
            let (kind, alias, schema) = relational::database(base)?;
            let engine = match kind {
                "sqlite" => Engine::Sqlite,
                "mysql" => Engine::Mysql,
                _ => Engine::Maria,
            };
            (engine, alias, schema, name)
        };
        if name.len() > 63
            || schema.len() > 63
            || name.to_ascii_lowercase().starts_with("__onto")
            || schema.to_ascii_lowercase().starts_with("pg_")
            || schema.eq_ignore_ascii_case("information_schema")
            || engine == Engine::Sqlite
                && ![".db", ".sqlite", ".sqlite3"]
                    .iter()
                    .any(|ext| alias.ends_with(ext))
        {
            return Err("invalid build database, schema or table".into());
        }
        Ok(Self {
            engine,
            alias,
            schema,
            name,
        })
    }

    fn mysql(&self) -> bool {
        matches!(self.engine, Engine::Mysql | Engine::Maria)
    }
    fn quoted(&self) -> String {
        match self.engine {
            Engine::Pg => format!(r#""{}"."{}""#, self.schema, self.name),
            Engine::Sqlite => format!(r#""{}""#, self.name),
            _ => format!("`{}`", self.name),
        }
    }

    fn url(&self, check: bool) -> Result<Option<String>> {
        if self.engine == Engine::Sqlite {
            let path = std::env::current_dir()?.join(self.alias);
            let parent = path.parent().unwrap();
            if parent.canonicalize()? != parent || path.is_symlink() {
                return Err("unsafe SQLite destination".into());
            }
            if !path.try_exists()? {
                if check {
                    return Ok(None);
                }
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)?;
            }
            let meta = path.metadata()?;
            if meta.mode() & 0o077 != 0
                || !meta.is_file()
                || meta.nlink() != 1
                || ["-wal", "-journal", "-shm"]
                    .iter()
                    .any(|s| Path::new(&format!("{}{s}", self.alias)).is_symlink())
            {
                return Err(
                    "use a private, unlinked SQLite file with owner-only permissions".into(),
                );
            }
            let mut url = reqwest::Url::from_file_path(path)
                .map_err(|_| "invalid SQLite path")?
                .to_string()
                .replacen("file:", "sqlite:", 1);
            url.push_str(if check { "?mode=ro" } else { "?mode=rw" });
            return Ok(Some(url));
        }
        let alias = self.alias.to_ascii_uppercase();
        let var = format!("{alias}_BUILD_DATABASE_URL");
        let raw = std::env::var(&var).map_err(|_| format!("set {var} for publication"))?;
        let mut url = reqwest::Url::parse(&raw).map_err(|_| "invalid build connection URL")?;
        if url.username().is_empty()
            || url.fragment().is_some()
            || [format!("{alias}_DATABASE_URL"), "DATABASE_URL".into()]
                .iter()
                .any(|k| {
                    std::env::var(k)
                        .ok()
                        .and_then(|s| reqwest::Url::parse(&s).ok())
                        .is_some_and(|r| {
                            (r.scheme() == url.scheme()
                                || matches!(r.scheme(), "postgres" | "postgresql")
                                    && matches!(url.scheme(), "postgres" | "postgresql"))
                                && r.username() == url.username()
                                && r.host_str() == url.host_str()
                        })
                })
        {
            return Err("use a dedicated build writer account".into());
        }
        if self.mysql() {
            if url.scheme() != "mysql"
                || url.path() != format!("/{}", self.schema)
                || url.query_pairs().any(|(k, _)| {
                    !matches!(k.as_ref(), "ssl-ca" | "socket" | "ssl-mode" | "sslmode")
                })
            {
                return Err("check MySQL build database and options".into());
            }
            let socket = url.query_pairs().any(|(k, _)| k == "socket");
            url.query_pairs_mut().append_pair(
                "ssl-mode",
                if socket {
                    "DISABLED"
                } else {
                    "VERIFY_IDENTITY"
                },
            );
        } else {
            if !matches!(url.scheme(), "postgres" | "postgresql") {
                return Err("expected PostgreSQL build URL".into());
            }
            postgres::secure_options(&raw)?;
        }
        Ok(Some(url.into()))
    }

    async fn open(&self, check: bool) -> Result<Option<AnyConnection>> {
        let Some(url) = self.url(check)? else {
            return Ok(None);
        };
        sqlx::any::install_default_drivers();
        let mut db = AnyConnection::connect(&url)
            .await
            .map_err(|_| "cannot connect to build database, check credentials and TLS")?;
        if self.mysql() {
            let version: String = sqlx::query_scalar("SELECT VERSION()")
                .fetch_one(&mut db)
                .await?;
            if version.contains("MariaDB") != (self.engine == Engine::Maria) {
                return Err("wrong build database engine".into());
            }
            sqlx::query("SET SESSION sql_mode='STRICT_ALL_TABLES'")
                .execute(&mut db)
                .await?;
        } else if self.engine == Engine::Pg {
            sqlx::query("BEGIN").execute(&mut db).await?;
            sqlx::query("SET LOCAL search_path=pg_catalog")
                .execute(&mut db)
                .await?;
            sqlx::query("SET LOCAL lock_timeout='10s'")
                .execute(&mut db)
                .await?;
        } else {
            sqlx::query("PRAGMA trusted_schema=OFF")
                .execute(&mut db)
                .await?;
            sqlx::query(if check { "BEGIN" } else { "BEGIN IMMEDIATE" })
                .execute(&mut db)
                .await?;
        }
        Ok(Some(db))
    }

    // Compare the physical columns as well as the ownership marker before reusing a publication.
    async fn inspect(
        &self,
        db: &mut AnyConnection,
        columns: &[(String, String)],
        owner: &str,
    ) -> Result<Option<String>> {
        // The connection is shared, but every target needs its own lock.
        if self.mysql() {
            let lock = format!("{}.{}", self.schema, self.name).to_lowercase();
            let held: i64 = sqlx::query_scalar("SELECT CAST(GET_LOCK(?,0) AS SIGNED)")
                .bind(temporal::hash(lock.as_bytes()))
                .fetch_one(&mut *db)
                .await?;
            if held != 1 {
                return Err("another build is active".into());
            }
        } else if self.engine == Engine::Pg {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                .bind(self.quoted())
                .execute(&mut *db)
                .await?;
        }
        let (schema, table) = (self.schema, self.name);
        let (metadata, fields) = match self.engine {
            Engine::Pg => (
                format!(
                    "SELECT coalesce(obj_description(c.oid,'pg_class'),'') FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='{schema}' AND c.relname='{table}' AND c.relkind='r'"
                ),
                format!(
                    "SELECT column_name::text,data_type::text FROM information_schema.columns WHERE table_schema='{schema}' AND table_name='{table}' ORDER BY ordinal_position"
                ),
            ),
            Engine::Sqlite => (
                format!(
                    "SELECT sql FROM sqlite_schema WHERE type='table' AND name='{table}' COLLATE NOCASE"
                ),
                format!("SELECT name,lower(type) FROM pragma_table_xinfo('{table}') ORDER BY cid"),
            ),
            _ => (
                format!(
                    "SELECT TABLE_COMMENT FROM information_schema.tables WHERE table_schema=DATABASE() AND table_name='{table}' AND engine='InnoDB'"
                ),
                format!(
                    "SELECT column_name, CASE WHEN data_type='varchar' THEN column_type ELSE data_type END FROM information_schema.columns WHERE table_schema=DATABASE() AND table_name='{table}' ORDER BY ordinal_position"
                ),
            ),
        };
        let Some(comment): Option<String> = sqlx::query_scalar(AssertSqlSafe(metadata))
            .fetch_optional(&mut *db)
            .await?
        else {
            return Ok(None);
        };
        let marker = if self.engine == Engine::Sqlite {
            comment
                .split_once("/*")
                .and_then(|(_, s)| s.split_once("*/"))
                .map(|(s, _)| s)
                .unwrap_or("")
        } else {
            &comment
        };
        let saved = marker
            .strip_prefix(owner)
            .ok_or("refusing to replace an unrelated table")?;
        let actual = sqlx::query_as::<_, (String, String)>(AssertSqlSafe(fields))
            .fetch_all(&mut *db)
            .await?;
        if actual != columns {
            return Err("build target schema changed, use a new target".into());
        }
        // Replacing a table must not cascade to other tables or discard custom objects.
        let unsafe_target = match self.engine {
            Engine::Pg=>format!("SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
                WHERE n.nspname='{schema}' AND c.relname='{table}' AND (c.relhastriggers OR c.relrowsecurity OR c.relhassubclass
                OR NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid=c.oid AND i.indisprimary)) LIMIT 1"),
            Engine::Sqlite=>format!("SELECT 1 FROM sqlite_schema WHERE tbl_name='{table}' COLLATE NOCASE AND type IN ('index','trigger') AND sql IS NOT NULL
                UNION ALL SELECT 1 FROM sqlite_schema s,pragma_foreign_key_list(s.name) f WHERE s.type='table' AND f.[table]='{table}' COLLATE NOCASE LIMIT 1"),
            _=>format!("SELECT 1 FROM information_schema.statistics WHERE table_schema=DATABASE() AND table_name='{table}' AND index_name<>'PRIMARY'
                UNION ALL SELECT 1 FROM information_schema.triggers WHERE event_object_schema=DATABASE() AND event_object_table='{table}'
                UNION ALL SELECT 1 FROM information_schema.key_column_usage WHERE referenced_table_schema=DATABASE() AND referenced_table_name='{table}' LIMIT 1")
        };
        if sqlx::query(AssertSqlSafe(unsafe_target))
            .fetch_optional(&mut *db)
            .await?
            .is_some()
        {
            return Err(
                "use an independent build table without foreign keys, triggers or custom indexes"
                    .into(),
            );
        }
        Ok(Some(saved.to_owned()))
    }
}

pub(super) struct Writer {
    db: AnyConnection,
    pub(super) group: String,
    table: String,
    engine: Engine,
    exists: bool,
    ddl: String,
    owner: String,
    swaps: Vec<Swap>,
}

struct Swap {
    stage: String,
    table: String,
    old: Option<String>,
}

pub(super) async fn prepare(
    target: &str,
    name: &str,
    ob: &Object,
    df: &DataFrame,
    check: bool,
    writers: &mut BTreeMap<String, Box<Writer>>,
) -> Result<(Option<Writer>, Option<String>)> {
    let t = Table::parse(target)?;
    let mut columns = vec![];
    let mut ddl = vec![];
    let quote = if t.mysql() { '`' } else { '"' };
    for field in df.schema().fields() {
        let col = field.name();
        if col.len() > 63 {
            return Err("build column name too long".into());
        }
        let key = col == &ob.key;
        let ty = match field.data_type() {
            ty if ty.is_integer() || *ty == DataType::Boolean => "bigint",
            ty if ty.is_floating() => match t.engine {
                Engine::Pg => "double precision",
                Engine::Sqlite => "real",
                _ => "double",
            },
            ty if ty.is_string() => match (t.mysql(), key) {
                (true, true) => "varchar(512)",
                (true, false) => "longtext",
                _ => "text",
            },
            _ => {
                return Err(
                    format!("unsupported database build type for {col}, cast it in SQL").into(),
                );
            }
        };
        columns.push((col.clone(), ty.to_owned()));
        ddl.push(format!(
            "{quote}{col}{quote} {ty}{}",
            if key { " NOT NULL PRIMARY KEY" } else { "" }
        ));
    }
    let owner = format!(
        "onto:{}:",
        temporal::hash(format!("{name}:{}", ob.key).as_bytes())
    );
    // A writer alias selects one database. PostgreSQL schemas share the transaction.
    let alias = t.alias.to_ascii_uppercase();
    let key = match t.engine {
        Engine::Sqlite => format!("sqlite:{}", t.alias),
        Engine::Pg => format!("postgres:{alias}"),
        Engine::Mysql => format!("mysql:{alias}/{}", t.schema),
        Engine::Maria => format!("mariadb:{alias}/{}", t.schema),
    };
    let (db, swaps, saved) = if let Some(writer) = writers.get_mut(&key) {
        // Leave earlier stages in the cleanup map until inspection succeeds.
        let saved = t.inspect(&mut writer.db, &columns, &owner).await.map_err(safe_error)?;
        let writer = writers.remove(&key).unwrap();
        (writer.db, writer.swaps, saved)
    } else {
        let Some(mut db) = t.open(check).await.map_err(safe_error)? else {
            return Ok((None, None));
        };
        let saved = t.inspect(&mut db, &columns, &owner).await.map_err(safe_error)?;
        (db, Vec::new(), saved)
    };
    Ok((
        Some(Writer {
            db,
            group: key,
            table: t.quoted(),
            engine: t.engine,
            exists: saved.is_some(),
            ddl: ddl.join(","),
            owner,
            swaps,
        }),
        saved,
    ))
}

fn safe_error(e: Box<dyn Error + Send + Sync>) -> Box<dyn Error + Send + Sync> {
    if e.is::<sqlx::Error>() {
        "database build failed, check schema, grants and key uniqueness".into()
    } else {
        e
    }
}

impl Writer {
    pub(super) async fn export(&mut self, file: &mut File, schema: Arc<Schema>) -> Result<bool> {
        use sqlx::Row;
        if !self.exists && self.swaps.is_empty() {
            return Ok(false);
        }
        // Stored rows can contain nulls even when this batch has only literals.
        let schema = Arc::new(Schema::new(
            schema
                .fields()
                .iter()
                .map(|f| f.as_ref().clone().with_nullable(true))
                .collect::<Vec<_>>(),
        ));
        let mut out = ArrowWriter::try_new(file, schema.clone(), None)?;
        let mut chunks = sqlx::query(AssertSqlSafe(format!("SELECT * FROM {}", self.swaps.last().map_or(&self.table, |s| &s.stage))))
            .fetch(&mut self.db)
            .try_chunks(4096);
        while let Some(rows) = chunks
            .try_next()
            .await
            .map_err(|_| "cannot read previous database build")?
        {
            let mut cols = vec![];
            for (i, field) in schema.fields().iter().enumerate() {
                let values = rows
                    .iter()
                    .map(|r| {
                        Ok(match field.data_type() {
                            t if t.is_string() => ScalarValue::Utf8(r.try_get(i)?),
                            t if t.is_floating() => ScalarValue::Float64(r.try_get(i)?),
                            _ => ScalarValue::Int64(r.try_get(i)?),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let array = ScalarValue::iter_to_array(values)?;
                cols.push(datafusion::arrow::compute::cast_with_options(
                    &array,
                    field.data_type(),
                    &datafusion::arrow::compute::CastOptions {
                        safe: false,
                        ..Default::default()
                    },
                )?);
            }
            out.write(&RecordBatch::try_new(schema.clone(), cols)?)?;
        }
        out.close()?;
        Ok(true)
    }

    pub(super) async fn publish(
        &mut self,
        path: &Path,
        stamp: Option<&str>,
        field: Option<&str>,
    ) -> Result<()> {
        let result = match self.stage(path, stamp, field).await {
            Ok(()) => self.commit().await,
            Err(e) => Err(e),
        };
        self.discard().await;
        result
    }

    pub(super) async fn stage(&mut self, path: &Path, stamp: Option<&str>, field: Option<&str>) -> Result<()> {
        self.write(path, stamp, field.filter(|_| self.exists)).await.map_err(safe_error)?;
        // A new transactional table is readable here before its first commit.
        if self.swaps.is_empty() {
            self.exists = true;
        }
        Ok(())
    }

    async fn write(&mut self, path: &Path, stamp: Option<&str>, field: Option<&str>) -> Result<()> {
        let marker = format!("{}{}", self.owner, stamp.unwrap_or(""));
        let table = &self.table;
        let ddl = &self.ddl;
        let db = &mut self.db;
        match self.engine {
            Engine::Pg => {
                if self.exists {
                    sqlx::query(AssertSqlSafe(format!(
                        "LOCK TABLE {table} IN EXCLUSIVE MODE"
                    )))
                    .execute(&mut *db)
                    .await?;
                } else {
                    sqlx::query(AssertSqlSafe(format!("CREATE TABLE {table} ({ddl})")))
                        .execute(&mut *db)
                        .await?;
                }
                sqlx::query(AssertSqlSafe(format!(
                    "CREATE TEMP TABLE onto_stage ({ddl}) ON COMMIT DROP"
                )))
                .execute(&mut *db)
                .await?;
                load_rows(db, path, "onto_stage", true).await?;
                let predicate = field
                    .map(|f| format!(r#" WHERE "{f}" IN (SELECT "{f}" FROM onto_stage)"#))
                    .unwrap_or_default();
                sqlx::query(AssertSqlSafe(format!("DELETE FROM {table}{predicate}")))
                    .execute(&mut *db)
                    .await?;
                sqlx::query(AssertSqlSafe(format!(
                    "INSERT INTO {table} SELECT * FROM onto_stage"
                )))
                .execute(&mut *db)
                .await?;
                sqlx::query("DROP TABLE pg_temp.onto_stage").execute(&mut *db).await?;
                sqlx::query(AssertSqlSafe(format!(
                    "COMMENT ON TABLE {table} IS '{marker}'"
                )))
                .execute(&mut *db)
                .await?;
            }
            Engine::Sqlite => {
                if field.is_some() {
                    sqlx::query(AssertSqlSafe(format!(
                        "CREATE TEMP TABLE __onto_previous AS SELECT * FROM {table}"
                    )))
                    .execute(&mut *db)
                    .await?;
                }
                if self.exists {
                    sqlx::query(AssertSqlSafe(format!("DROP TABLE {table}")))
                        .execute(&mut *db)
                        .await?;
                }
                sqlx::query(AssertSqlSafe(format!(
                    "CREATE TABLE {table} (/*{marker}*/ {ddl})"
                )))
                .execute(&mut *db)
                .await?;
                load_rows(db, path, table, false).await?;
                if let Some(f) = field {
                    sqlx::query(AssertSqlSafe(format!(r#"INSERT INTO {table} SELECT p.* FROM __onto_previous p LEFT JOIN {table} n ON p."{f}"=n."{f}" WHERE n."{f}" IS NULL"#))).execute(&mut *db).await?;
                    sqlx::query("DROP TABLE temp.__onto_previous").execute(&mut *db).await?;
                }
            }
            _ => {
                let id = uuid::Uuid::new_v4().simple();
                let stage = format!("__onto_new_{id}");
                sqlx::query(AssertSqlSafe(format!("CREATE TABLE {stage} ({ddl}) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin COMMENT='{marker}'"))).execute(&mut *db).await?;
                self.swaps.push(Swap {
                    stage: stage.clone(),
                    table: table.clone(),
                    old: self.exists.then(|| format!("__onto_old_{id}")),
                });
                load_rows(db, path, &stage, false).await?;
                if let Some(f) = field {
                    sqlx::query(AssertSqlSafe(format!("INSERT INTO {stage} SELECT p.* FROM {table} p LEFT JOIN {stage} n ON p.`{f}`=n.`{f}` WHERE n.`{f}` IS NULL"))).execute(&mut *db).await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn commit(&mut self) -> Result<()> {
        if !self.swaps.is_empty() {
            let mut renames = vec![];
            for Swap { stage, table, old } in &self.swaps {
                if let Some(old) = old {
                    renames.push(format!("{table} TO {old}"));
                }
                renames.push(format!("{stage} TO {table}"));
            }
            let sql = format!("RENAME TABLE {}", renames.join(", "));
            sqlx::query(AssertSqlSafe(sql)).execute(&mut self.db).await
                .map_err(|_| "cannot swap staged build tables")?;
            for swap in std::mem::take(&mut self.swaps) {
                if let Some(old) = swap.old {
                    self.drop_table(old).await;
                }
            }
        } else {
            sqlx::query("COMMIT").execute(&mut self.db).await
                .map_err(|_| "cannot commit build table")?;
        }
        self.exists = true;
        Ok(())
    }

    // PostgreSQL and SQLite roll back on disconnect. MySQL staging tables survive it.
    pub(super) async fn discard(&mut self) {
        for swap in std::mem::take(&mut self.swaps) {
            self.drop_table(swap.stage).await;
        }
    }

    async fn drop_table(&mut self, tmp: String) {
        if sqlx::query(AssertSqlSafe(format!("DROP TABLE {tmp}")))
                .execute(&mut self.db).await.is_err()
        {
            eprintln!("check leftover build table {tmp}");
        }
    }
}

async fn load_rows(db: &mut AnyConnection, path: &Path, table: &str, pg: bool) -> Result<()> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?.build()?;
    for batch in reader {
        let batch = batch?;
        let mut columns = vec![];
        for c in batch.columns() {
            let ty = match c.data_type() {
                t if t.is_string() => DataType::Utf8,
                t if t.is_floating() => DataType::Float64,
                _ => DataType::Int64,
            };
            columns.push(datafusion::arrow::compute::cast_with_options(
                c,
                &ty,
                &datafusion::arrow::compute::CastOptions {
                    safe: false,
                    ..Default::default()
                },
            )?);
        }
        let chunk = (10000 / columns.len()).clamp(1, 256);
        for start in (0..batch.num_rows()).step_by(chunk) {
            let end = (start + chunk).min(batch.num_rows());
            let mut index = 0;
            let rows = (start..end)
                .map(|_| {
                    let params = columns
                        .iter()
                        .map(|_| {
                            index += 1;
                            if pg { format!("${index}") } else { "?".into() }
                        })
                        .collect::<Vec<_>>();
                    format!("({})", params.join(","))
                })
                .collect::<Vec<_>>();
            let mut query = sqlx::query(AssertSqlSafe(format!(
                "INSERT INTO {table} VALUES {}",
                rows.join(",")
            )));
            for i in start..end {
                for c in &columns {
                    query = match ScalarValue::try_from_array(c, i)? {
                        ScalarValue::Int64(v) => query.bind(v),
                        ScalarValue::Float64(v) if v.is_none_or(f64::is_finite) => query.bind(v),
                        ScalarValue::Utf8(v) => query.bind(v),
                        _ => return Err("invalid database value".into()),
                    };
                }
            }
            query.execute(&mut *db).await?;
        }
    }
    Ok(())
}
