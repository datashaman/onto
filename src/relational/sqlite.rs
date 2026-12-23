use super::*;
use sqlx::{SqliteConnection, TypeInfo, ValueRef, sqlite::SqliteConnectOptions};
use std::os::unix::fs::MetadataExt;

pub(super) async fn open(dir: &Path, file: &str) -> Result<SqliteConnection> {
    connect(dir, file).await.map_err(|_| {
        "cannot open SQLite source, use an existing unlinked rollback-mode file without pending recovery".into()
    })
}

async fn connect(dir: &Path, file: &str) -> Result<SqliteConnection> {
    let root = dir.canonicalize()?;
    let path = root.join(file);
    let initial = path.metadata()?;
    if path.canonicalize()? != path || !initial.is_file() || initial.nlink() != 1 {
        return Err("invalid source".into());
    }
    for suffix in ["-wal", "-journal", "-shm"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if Path::new(&side).is_symlink() || Path::new(&side).try_exists()? {
            return Err("pending journal".into());
        }
    }
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .read_only(true)
        .pragma("query_only", "ON")
        .pragma("trusted_schema", "OFF")
        .pragma("temp_store", "MEMORY");
    let mut db = SqliteConnection::connect_with(&options).await?;
    {
        use libsqlite3_sys as ffi;
        let mut lock = db.lock_handle().await?;
        let handle = lock.as_raw_handle().as_ptr();
        let mut moved = 1i32;
        let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
        let mut header = [0u8; 20];
        // Read the header through SQLite. Closing another fd can release the process's SQLite locks.
        // SAFETY: SQLx holds the handle lock. The VFS file and methods live until the database closes.
        unsafe {
            ffi::sqlite3_limit(handle, ffi::SQLITE_LIMIT_ATTACHED, 0);
            let main = c"main".as_ptr();
            if ffi::sqlite3_file_control(handle, main, ffi::SQLITE_FCNTL_HAS_MOVED, (&raw mut moved).cast())
                != ffi::SQLITE_OK
                || ffi::sqlite3_file_control(handle, main, ffi::SQLITE_FCNTL_FILE_POINTER, (&raw mut file).cast())
                    != ffi::SQLITE_OK
                || file.is_null()
                || (*file).pMethods.is_null()
            {
                return Err("cannot identify SQLite file".into());
            }
            let read = (*(*file).pMethods).xRead.ok_or("missing SQLite file reader")?;
            if read(file, header.as_mut_ptr().cast(), header.len() as i32, 0) != ffi::SQLITE_OK
                || &header[..16] != b"SQLite format 3\0"
                || header[18..] != [1, 1]
            {
                return Err("unsupported SQLite journal".into());
            }
        }
        let meta = path.metadata()?;
        if moved != 0 || meta.nlink() != 1 || (meta.dev(), meta.ino()) != (initial.dev(), initial.ino()) {
            return Err("source changed".into());
        }
    }
    sqlx::query("BEGIN").execute(&mut db).await?;
    Ok(db)
}

pub(super) async fn catalog(db: &mut SqliteConnection, tables: &[String], discover: bool) -> Result<(Tables, Links)> {
    let mut out = Tables::new();
    let mut links = Links::new();
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table' AND name NOT GLOB 'sqlite_*' ORDER BY name",
    )
    .fetch_all(&mut *db)
    .await?;
    for table in names {
        if !tables.is_empty() && !tables.contains(&table) {
            continue;
        }
        let data = out.entry(table.clone()).or_default();
        let mut pk = vec![];
        for row in sqlx::query("SELECT name,type,pk,hidden,[notnull] FROM pragma_table_xinfo(?) ORDER BY cid")
            .bind(&table)
            .fetch_all(&mut *db)
            .await?
        {
            let name: String = row.try_get(0)?;
            if row.try_get::<i64, _>(2)? != 0 {
                pk.push(name.clone());
            }
            let ty: String = row.try_get(1)?;
            let kind = ty.split('(').next().unwrap_or_default().trim().to_ascii_uppercase();
            let field = match kind.as_str() {
                "INTEGER" | "INT" | "BIGINT" | "SMALLINT" | "TINYINT" | "MEDIUMINT" | "INT2" | "INT8" => {
                    Some(DataType::Int64)
                }
                "REAL" | "FLOAT" | "DOUBLE" | "DOUBLE PRECISION" => Some(DataType::Float64),
                "TEXT" | "CHAR" | "VARCHAR" | "CLOB" | "NVARCHAR" => Some(DataType::Utf8),
                _ => None,
            };
            if let Some(ty) = field
                && plain(&name)
                && row.try_get::<i64, _>(3)? == 0
            {
                data.nullable.insert(name.clone(), row.try_get::<i64, _>(4)? == 0);
                data.fields.insert(name, ty);
            } else if discover {
                eprintln!("Skipped unsupported column {table:?}.{name:?}");
            }
        }
        if pk.len() == 1 {
            data.key = pk.remove(0);
        }
        if !discover {
            continue;
        }
        for row in
            sqlx::query(r#"SELECT "from","table","to",count(*) OVER(PARTITION BY id) FROM pragma_foreign_key_list(?)"#)
                .bind(&table)
                .fetch_all(&mut *db)
                .await?
        {
            if row.try_get::<i64, _>(3)? == 1 {
                links.push((
                    table.clone(),
                    row.try_get(0)?,
                    row.try_get(1)?,
                    row.try_get::<Option<String>, _>(2)?.unwrap_or_default(),
                ));
            }
        }
    }
    for (_, _, to, key) in &mut links {
        if key.is_empty()
            && let Some(target) = out.get(to)
        {
            key.clone_from(&target.key);
        }
    }
    Ok((out, links))
}

pub(super) async fn read(mut db: SqliteConnection, table: &str, ob: &Object, schema_only: bool) -> Result<RecordBatch> {
    let (tables, _) = catalog(&mut db, &[table.into()], false).await?;
    let schema = projection(tables, table, ob)?;
    if schema_only {
        return Ok(RecordBatch::new_empty(schema));
    }
    let names = ob.properties.keys().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT {names} FROM main.`{table}`");
    let mut cols = vec![Vec::new(); ob.properties.len()];
    let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(&mut db);
    while let Some(row) = rows.try_next().await? {
        for (i, col) in cols.iter_mut().enumerate() {
            let raw = row.try_get_raw(i)?;
            let value = if raw.is_null() {
                None
            } else {
                Some(match (schema.field(i).data_type(), raw.type_info().name()) {
                    (DataType::Int64, "INTEGER") => row.try_get::<i64, _>(i)?.to_string(),
                    (DataType::Float64, "REAL") => {
                        let f: f64 = row.try_get(i)?;
                        if !f.is_finite() {
                            return Err("non-finite".into());
                        }
                        f.to_string()
                    }
                    (DataType::Utf8, "TEXT") => row.try_get(i)?,
                    _ => return Err("incompatible storage class".into()),
                })
            };
            serve::limits::reserve(64 + 2 * value.as_ref().map_or(0, String::len))?;
            col.push(value);
        }
    }
    finish(cols, schema, ob)
}
