//! onto: purpose-bound ontology queries and actions.
//!
//! Reads: each object is its read-only source with the latest edits applied, built in a
//! private session. User SQL only sees per-request projections filtered by Cedar, so it cannot
//! reach the raw sources. Writes: actions are the only way to change data; each one is checked
//! by Cedar and the action's rules, then appended to an edit log that cannot be updated or deleted.
//! Derived objects are SQL over the other objects' full data; who may read them is set by their own
//! grants, like any object. That lets a purpose see aggregates without the rows behind them. They
//! cannot be edited.

use std::{collections::BTreeMap, error::Error, fs::OpenOptions, io::Write, str::FromStr, sync::{Arc, atomic::{AtomicBool, Ordering}}};

use cedar_policy::{
    Authorizer, Context, Decision, Entities, EntityId, EntityTypeName, EntityUid, PolicySet,
    Request,
};
use datafusion::{
    arrow::{
        array::{Array, ArrayRef, AsArray, StringArray},
        datatypes::{DataType, Field, Schema},
        record_batch::RecordBatch,
        util::pretty::pretty_format_batches,
    },
    common::Column,
    datasource::listing::ListingTableUrl,
    execution::{context::SQLOptions, object_store::ObjectStoreUrl},
    logical_expr::{LogicalPlan, Volatility},
    prelude::*,
    scalar::ScalarValue,
};
use futures::TryStreamExt;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::types::Json;
use storage::Store;
use temporal::{append_edit,cross};
#[cfg(test)]
use storage::connect;

mod activity;
mod batch;
mod connector;
use connector::Connector;
mod output;
mod diff;
mod doctor;
mod discover;
mod drift;
mod status;
mod materialize;
mod build;
mod quality;
mod metrics;
mod relationships;
mod guide;
mod help;
mod identifiers;
mod lineage;
mod listed;
mod mcp;
mod operator;
mod inspect;
mod postgres;
mod relational;
mod rest;
mod typed;
mod sheet;
mod auth;
mod storage;
mod temporal;
mod security;
mod serve;
mod approvals;
mod refunds;

// Send + Sync so futures can run on the MCP server's multi-threaded runtime.
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;


// Identifier fields are never readable without a stated justification, whatever the purpose says.
const FORBID_UNJUSTIFIED_IDENTIFIERS: &str = r#"forbid(principal, action, resource) when { resource has tags && resource.tags.contains("identifier") && context.justification == "" };"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ontology {
    #[serde(skip)]
    revision: String,
    #[serde(skip)]
    candidates: BTreeMap<String, DataFrame>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    security: Option<security::Security>,
    #[serde(default,deserialize_with="cross::definitions")]
    reconciliation: BTreeMap<String,cross::View>,
    objects: BTreeMap<String, Object>,
    purposes: BTreeMap<String, Purpose>,
    #[serde(default)]
    actions: BTreeMap<String, Action>,
    #[serde(skip)]
    policies: PolicySet,
    #[serde(skip)]
    entities: Entities,
}

/// Exactly one of `source` (a file or database table) or `sql` (a derived object) is set.
#[derive(Deserialize,Default)]
#[serde(deny_unknown_fields)]
struct Object {
    // Discovery validates the projected key after overlays and excludes invalid objects.
    #[serde(skip)]
    discovery_scan: bool,
    #[serde(default, deserialize_with = "security::required_if_present")]
    http: Option<rest::Config>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    freshness: Option<status::Rule>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    #[serde(rename = "materialize")]
    publication: Option<build::Publication>,
    #[serde(skip)]
    materialize: Option<materialize::Rule>,
    #[serde(skip)]
    target: Option<String>,
    #[serde(skip)]
    replace_on: Option<String>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    quality: Option<quality::Config>,
    #[serde(default, deserialize_with = "metrics::definitions")]
    metrics: BTreeMap<String, metrics::Definition>,
    #[serde(skip)]
    remote: Option<Arc<rest::Remote>>,
    #[serde(skip)]
    snapshot_root: Option<std::path::PathBuf>,
    tenant_key: Option<String>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    source_acl: Option<String>,
    source: Option<String>,
    /// `parquet` or `json` (newline-delimited). Only needed for a folder of JSON part files: folders
    /// default to Parquet and single files go by their extension.
    format: Option<String>,
    sql: Option<String>,
    sql_file: Option<String>,
    key: String,
    properties: BTreeMap<String, Property>,
    #[serde(default)]
    links: BTreeMap<String, Link>,
}

/// Many-to-one: this object's `via` field holds the key of one `to` object.
#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Link {
    to: String,
    via: String,
}

/// How a JSON file is compressed, from its name (`.gz`, `.zst`, as Athena and Spark write them).
// shortcut: gzip and zstd only; add BZIP2/XZ here if those exports show up.
fn compression_of(name: &str) -> datafusion::datasource::file_format::file_compression_type::FileCompressionType {
    use datafusion::datasource::file_format::file_compression_type::FileCompressionType as C;
    if name.ends_with(".gz") {
        C::GZIP
    } else if name.ends_with(".zst") {
        C::ZSTD
    } else {
        C::UNCOMPRESSED
    }
}

/// A file name without a compression suffix, so `agents.json.zst` checks as `agents.json`.
fn uncompressed_name(name: &str) -> &str {
    name.strip_suffix(".gz").or_else(|| name.strip_suffix(".zst")).unwrap_or(name)
}

impl Object {
    async fn register(&self, ctx: &SessionContext, schema_only: bool, predicates: &[(&str, &str)]) -> Result<()> {
        self.register_columns(ctx, schema_only, predicates, &[]).await
    }

    async fn register_columns(&self, ctx: &SessionContext, schema_only: bool, predicates: &[(&str, &str)], private: &[String]) -> Result<()> {
        if let Some(acl) = &self.source_acl
            && !predicates.iter().any(|(key, _)| key == acl) {
            return Err("missing source ACL context".into());
        }
        let path = self.source.as_deref().ok_or("derived object has no source")?;
        let connector = Connector::of(path);
        if connector.typed() {
            if !predicates.is_empty() || !private.is_empty() { return Err("typed source requires a local project".into()); }
            let batch = if schema_only {
                RecordBatch::new_empty(typed::schema(self)?)
            } else if self.http.is_some() {
                rest::fresh(self).await?
            } else {
                sheet::batches(std::path::Path::new("."), std::iter::once((path, self))).await?
                    .remove(path).ok_or("missing worksheet")?
            };
            ctx.register_batch("src", batch)?;
            return Ok(());
        }
        if connector == Connector::Relational {
            if !predicates.is_empty() || !private.is_empty() { return Err("database source requires a local project".into()); }
            ctx.register_table("src", Arc::new(relational::table(std::path::Path::new("."), path, self).await?))?;
            return Ok(());
        }
        if connector == Connector::Postgres {
            ctx.register_table("src", Arc::new(postgres::table(path, self, schema_only, predicates, private, None).await?))?;
            return Ok(());
        }
        if predicates.is_empty() {
            return register_source(ctx, "src", path, self.json()).await;
        }
        let raw = new_ctx();
        register_source(&raw, "src", path, self.json()).await?;
        let mut df = raw.table("src").await?;
        for &(key, value) in predicates {
            if !df.schema().field_with_unqualified_name(key)?.data_type().is_string() {
                return Err("scope columns must be text".into());
            }
            let field = Expr::Column(Column::from_name(key));
            df = df.filter(if self.source_acl.as_deref() == Some(key) {
                security::membership(field, value)
            } else {
                field.eq(lit(value))
            })?;
        }
        let df = df.select(self.properties.keys().chain(private).map(|k| Expr::Column(Column::from_name(k))))?;
        // Materialise the boundary before the optimizer can combine it with client expressions.
        let schema = df.schema().inner().clone();
        let batches = if schema_only { vec![] } else { serve::limits::collect(df, false).await? };
        ctx.register_table("src", Arc::new(datafusion::datasource::MemTable::try_new(schema, vec![batches])?))?;
        Ok(())
    }

    /// Whether the source is newline-delimited JSON: `format: json`, or a .json file.
    fn json(&self) -> bool {
        self.format.as_deref() == Some("json") || self.source.as_deref().is_some_and(|s| uncompressed_name(s).ends_with(".json"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Property {
    #[serde(default, deserialize_with = "security::required_if_present")]
    r#type: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Purpose {
    #[serde(default, deserialize_with = "security::required_if_present")]
    require_quality: Option<Vec<String>>,
    #[serde(default)]
    filters: BTreeMap<String, BTreeMap<String,String>>,
    reads: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    on: String,
    set: Vec<String>,
    #[serde(default)]
    rules: Vec<String>,
    purposes: Vec<String>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    approval: Option<Approval>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    execute: Option<Execution>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Execution {
    StripeTestRefund,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Approval {
    when: String,
    purpose: String,
    expires_in_seconds: std::num::NonZeroU32,
}

fn plain(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Parse and validate. Names must be plain identifiers (they are spliced into Cedar and SQL),
/// and every reference must point at a real object, property or purpose.
fn load(yaml: &str) -> Result<Ontology> {
    load_with(yaml, |path| read_sql(std::path::Path::new("."), path))
}

fn read_sql(dir: &std::path::Path, file: &str) -> Result<String> {
    let root = dir.canonicalize()?;
    let path = root.join(file);
    if path.canonicalize()? != path || !path.is_file() { return Err("expected a regular project SQL file".into()); }
    Ok(std::fs::read_to_string(path)?)
}

fn load_with(yaml: &str, read: impl Fn(&str) -> Result<String>) -> Result<Ontology> {
    let mut o: Ontology = serde_norway::from_str(yaml)?;
    for (name, ob) in &mut o.objects {
        if let Some(file) = &ob.sql_file {
            if o.security.is_some() || ob.sql.is_some() || ob.source.is_some()
                || !file.strip_suffix(".sql").is_some_and(|s| s.split('/').all(plain)) {
                return Err(format!("{name}: use a project-relative sql_file alone in a local project").into());
            }
            let sql = read(file).map_err(|_|format!("{name}: cannot read SQL file {file}"))?;
            if sql.trim().is_empty(){return Err(format!("{name}: empty SQL file").into())}
            ob.sql = Some(sql);
        }
    }
    let check = |ok: bool, msg: String| if ok { Ok(()) } else { Err(msg) };
    build::validate(&mut o)?;
    rest::validate(&mut o)?;
    for (name, obj) in &o.objects {
        for field in obj.properties.keys().chain([name]) {
            check(plain(field), format!("invalid name {field:?}"))?;
        }
        check(obj.properties.contains_key(&obj.key), format!("{name}: key {:?} is not a property", obj.key))?;
        check(obj.source.is_some() != obj.sql.is_some(), format!("{name}: needs exactly one of source or sql"))?;
        Connector::validate(name, obj, o.security.is_some())?;
        if let Some(f) = &obj.format {
            check(f == "parquet" || f == "json", format!("{name}: format {f:?} must be parquet or json"))?;
            let src = obj.source.as_deref().ok_or(format!("{name}: format only applies to a source"))?;
            let matches = src.ends_with('/') || uncompressed_name(src).ends_with(&format!(".{f}"));
            check(matches, format!("{name}: format {f} does not match source"))?;
        }
        for (link, l) in &obj.links {
            check(plain(link), format!("{name}: invalid link name {link:?}"))?;
            check(o.objects.contains_key(&l.to), format!("{name}.{link}: unknown object {:?}", l.to))?;
            check(obj.properties.contains_key(&l.via), format!("{name}.{link}: unknown field {name}.{}", l.via))?;
            // `get` nests the linked object under the link's name, next to the fields.
            check(!obj.properties.contains_key(link), format!("{name}.{link}: link name clashes with a field"))?;
        }
    }
    cross::install(&mut o)?;
    for (purpose, p) in &o.purposes {
        check(plain(purpose), format!("invalid purpose name {purpose:?}"))?;
        for read in p.reads.iter().filter(|r| *r != "*") {
            let (obj, field) = read.split_once('.').ok_or(format!("{purpose}: {read:?} is not Object.field"))?;
            let known = o.objects.get(obj).is_some_and(|ob| field == "*" || ob.properties.contains_key(field));
            check(known, format!("{purpose}: unknown field {read:?}"))?;
        }
    }
    for (name, a) in &o.actions {
        check(plain(name), format!("invalid action name {name:?}"))?;
        let ob = o.objects.get(&a.on).ok_or(format!("{name}: unknown object {:?}", a.on))?;
        check(ob.sql.is_none(), format!("{name}: {} is derived and cannot be edited", a.on))?;
        for field in &a.set {
            check(ob.properties.contains_key(field), format!("{name}: unknown field {}.{field}", a.on))?;
            check(field != "key" && field != "reason", format!("{name}: {field} is reserved for action arguments"))?;
            check(*field != ob.key, format!("{name}: cannot set key field {field}"))?;
        }
        for p in &a.purposes {
            check(o.purposes.contains_key(p), format!("{name}: unknown purpose {p:?}"))?;
        }
    }
    o.revision = temporal::hash(yaml.as_bytes());
    o.policies = PolicySet::from_str(&cedar_policies(&o))?;
    o.entities = field_entities(&o)?;
    security::validate(&o)?;
    status::validate(&o)?;
    materialize::validate(&mut o)?;
    metrics::validate(&o)?;
    cross::validate(&o)?;
    Ok(o)
}

/// Compile purposes and actions into Cedar.
fn cedar_policies(o: &Ontology) -> String {
    let mut out = format!("{FORBID_UNJUSTIFIED_IDENTIFIERS}\n");
    for (purpose, p) in &o.purposes {
        for read in &p.reads {
            // "*" grants every field of every object. Tagged identifiers still need a justification.
            if read == "*" {
                out += &format!("permit(principal, action == Action::\"read\", resource) when {{ context.purpose == \"{purpose}\" }};\n");
                continue;
            }
            let (obj, field) = read.split_once('.').expect("validated in load");
            let field_cond = if field == "*" { String::new() } else { format!(r#" && resource.field == "{field}""#) };
            out += &format!(
                "permit(principal, action == Action::\"read\", resource) when {{ context.purpose == \"{purpose}\" && resource.object == \"{obj}\"{field_cond} }};\n"
            );
        }
    }
    cross::policies(o,&mut out);
    for (name, a) in &o.actions {
        for purpose in &a.purposes {
            out += &format!(
                "permit(principal, action == Action::\"act:{name}\", resource == Object::\"{}\") when {{ context.purpose == \"{purpose}\" }};\n",
                a.on
            );
        }
    }
    out
}

fn uid(kind: &str, id: &str) -> Result<EntityUid> {
    Ok(EntityUid::from_type_name_and_id(EntityTypeName::from_str(kind)?, EntityId::new(id)))
}

fn field_entities(o: &Ontology) -> Result<Entities> {
    let list: Vec<_> = o
        .objects
        .iter()
        .flat_map(|(obj, ob)| {
            ob.properties.iter().map(move |(field, p)| {
                json!({
                    "uid": { "type": "Field", "id": format!("{obj}.{field}") },
                    "attrs": { "object": obj, "field": field, "tags": p.tags },
                    "parents": []
                })
            })
        })
        .collect();
    Ok(Entities::from_json_value(json!(list), None)?)
}

fn allowed(o: &Ontology, store: Option<&Store>, user: &str, action: &str, resource: EntityUid, purpose: &str, justification: &str) -> Result<bool> {
    let mut context = match store {
        Some(Store::Shared(scope)) => scope.context.clone(),
        _ => json!({ "purpose": purpose }),
    };
    context["justification"] = json!(justification);
    let request = Request::new(
        uid("User", user)?,
        uid("Action", action)?,
        resource,
        Context::from_json_value(context, None)?,
        None,
    )?;
    Ok(Authorizer::new().is_authorized(&request, &o.policies, &o.entities).decision() == Decision::Allow)
}

/// The `key=value` folders in a path relative to a source folder, e.g. `dt=2026-12-20/part0`.
/// Hive and Spark percent-encode characters such as `:` and `%` in folder names; values are decoded.
fn partitions(rel: &str) -> Partition {
    let folders = rel.rsplit_once('/').map_or("", |(dirs, _)| dirs);
    let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned();
    folders.split('/').filter_map(|f| f.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect()
}

/// Every session shares one runtime, so an object store registered while building a source (in a
/// private session) is also there when the request's session runs the plan, and S3 clients and their
/// credentials are made once per bucket per process.
static RUNTIME: std::sync::OnceLock<Arc<datafusion::execution::runtime_env::RuntimeEnv>> = std::sync::OnceLock::new();
fn new_ctx() -> SessionContext {
    let rt = RUNTIME.get_or_init(|| Arc::new(datafusion::execution::runtime_env::RuntimeEnv::default()));
    let mut ctx = SessionContext::new_with_config_rt(SessionConfig::new(), rt.clone());
    // Lake tables often store nested values as JSON text; json_get_str and friends read them in SQL.
    datafusion_functions_json::register_all(&mut ctx).expect("JSON functions register on a fresh context");
    ctx
}

/// Register an S3 store for an s3:// source's bucket, unless one is already registered (tests use
/// an in-memory one). Credentials, region and endpoint come from the standard AWS_* variables.
// The check-then-register can race between two first requests; both build the same store, so it is harmless.
fn ensure_store(ctx: &SessionContext, path: &str) -> Result<()> {
    let Some(rest) = path.strip_prefix("s3://") else { return Ok(()) };
    let bucket = rest.split('/').next().filter(|b| !b.is_empty()).ok_or(format!("{path}: no bucket"))?;
    let url = ObjectStoreUrl::parse(format!("s3://{bucket}"))?;
    if ctx.runtime_env().object_store(&url).is_err() {
        let s3 = object_store::aws::AmazonS3Builder::from_env().with_bucket_name(bucket).build()?;
        ctx.register_object_store(url.as_ref(), Arc::new(s3));
    }
    Ok(())
}

/// Data files under a local or s3:// folder, recursively, with their partition values. Paths with a
/// part starting with `_` or `.` are skipped (`_SUCCESS`, `.crc`, `_temporary/`): the Hadoop
/// convention that Spark and Athena write to. A single file (no trailing `/`) is looked up on its own,
/// so it can be scanned like a one-file folder.
async fn part_files(ctx: &SessionContext, folder: &str) -> Result<PartFiles> {
    let url = ListingTableUrl::parse(folder)?;
    let store = ctx.runtime_env().object_store(url.object_store())?;
    if !folder.ends_with('/') {
        return Ok(vec![(object_store::ObjectStoreExt::head(&store, url.prefix()).await?, Vec::new())]);
    }
    let objects: Vec<_> = store.list(Some(url.prefix())).try_collect().await?;
    let mut files = Vec::new();
    for o in objects {
        let location = o.location.as_ref();
        let rel = location.strip_prefix(url.prefix().as_ref()).unwrap_or(location).trim_start_matches('/');
        if rel.split('/').any(|part| part.starts_with(['_', '.'])) {
            continue;
        }
        let parts = partitions(rel);
        files.push((o, parts));
    }
    Ok(files)
}

// S3 folder listings are reused this long across requests; new files show up within it.
const S3_LISTING_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// A file's `key=value` partition folders, outermost first.
type Partition = Vec<(String, String)>;
type PartFiles = Vec<(object_store::ObjectMeta, Partition)>;

/// `part_files`, with s3:// listings cached for `ttl` across requests (one LIST per folder, or HEAD
/// per single file, per TTL rather than per request). Local folders are always listed fresh: it is cheap and edits show at once.
/// Empty listings are not cached, so a folder being filled is not stuck "empty" for the TTL.
async fn listed(ctx: &SessionContext, folder: &str, ttl: std::time::Duration) -> Result<PartFiles> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, (std::time::Instant, PartFiles)>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let remote = folder.starts_with("s3://");
    if remote && let Some((at, files)) = cache.lock().expect("cache lock").get(folder) && at.elapsed() < ttl {
        return Ok(files.clone());
    }
    let files = part_files(ctx, folder).await?;
    if remote && !files.is_empty() {
        cache.lock().expect("cache lock").insert(folder.to_string(), (std::time::Instant::now(), files.clone()));
    }
    Ok(files)
}

/// Register a source under `name`, local or s3://. A path ending in `/` is a folder of part files
/// (Parquet, or newline-delimited JSON when `json`), with or without an extension (Athena writes none). `key=value` folders become text
/// columns, NULL for files outside them; a file column of the same name must agree with its folder. Otherwise the format comes from the extension. Both are
/// checked in `load`. Every kind is scanned from listed file details (a single file is a folder of
/// one), so DataFusion never looks a file up again, and on S3 the listing is cached.
async fn register_source(ctx: &SessionContext, name: &str, path: &str, json: bool) -> Result<()> {
    use datafusion::{
        common::GetExt,
        datasource::file_format::{FileFormat, json::JsonFormat, parquet::ParquetFormat},
    };
    if path.ends_with(".csv") {
        let schema = discover::csv_schema(path, ctx.state().config().batch_size())?;
        let url = reqwest::Url::from_file_path(std::fs::canonicalize(path)?).map_err(|_| "invalid CSV path")?;
        let options = CsvReadOptions::new().schema(&schema).newlines_in_values(true).null_regex(Some("^$".into()));
        ctx.register_csv(name, url.as_str(), options).await?;
        return Ok(());
    }
    ensure_store(ctx, path)?;
    if !(json || path.ends_with(".parquet") || path.ends_with('/')) {
        return Err(format!("{path}: unknown source format, expected .parquet or .json").into());
    }
    let files = listed(ctx, path, S3_LISTING_TTL).await.map_err(|e| format!("{path}: {e}"))?;
    if files.is_empty() {
        return Err(format!("{path}: no part files").into());
    }
    // Files in the same partition folders are read together, then tagged with that folder's values.
    // JSON files are also split by compression (from the name), since one scan has one compression
    // setting; so a folder may mix gzip, zstd and plain parts. Parquet compresses inside the file.
    let compression = |m: &object_store::ObjectMeta| if json { compression_of(m.location.as_ref()) } else { compression_of("") };
    let mut groups: BTreeMap<(Partition, String), Vec<object_store::ObjectMeta>> = BTreeMap::new();
    for (f, parts) in files {
        // The extension string keys the group (the compression type itself is not orderable).
        groups.entry((parts, compression(&f).get_ext())).or_default().push(f);
    }
    let mut keys: Vec<String> = Vec::new();
    for (k, _) in groups.keys().flat_map(|(parts, _)| parts) {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    // One schema for all groups, from the newest file (most likely to have every column), read
    // using its listed size. Files missing a column read it as NULL.
    let url = ListingTableUrl::parse(path)?;
    let store = ctx.runtime_env().object_store(url.object_store())?;
    let newest = groups.values().flatten().max_by_key(|m| (m.last_modified, m.location.clone())).expect("files is not empty").clone();
    // Cached per source by the newest file's identity rather than a timer: while it is the same file
    // (path, size, modified time) its column types are too; a newer or rewritten file replaces the entry.
    type Schemas = BTreeMap<String, (String, datafusion::arrow::datatypes::SchemaRef)>;
    static SCHEMAS: std::sync::OnceLock<std::sync::Mutex<Schemas>> = std::sync::OnceLock::new();
    let source = format!("{}|{json}|{path}", url.object_store().as_str());
    let identity = format!("{}|{}|{}", newest.location, newest.size, newest.last_modified.to_rfc3339());
    let cached = SCHEMAS.get_or_init(Default::default).lock().expect("schema cache lock").get(&source).filter(|(id, _)| *id == identity).map(|(_, s)| s.clone());
    let schema = match cached {
        Some(s) => s,
        None => {
            let schema = if json {
                JsonFormat::default().with_file_compression_type(compression(&newest)).infer_schema(&ctx.state(), &store, &[newest]).await
            } else {
                ParquetFormat::default().infer_schema(&ctx.state(), &store, &[newest]).await
            }
            .map_err(|e| format!("{path}: {e}"))?;
            SCHEMAS.get_or_init(Default::default).lock().expect("schema cache lock").insert(source, (identity, schema.clone()));
            schema
        }
    };
    // Each group's partition values are constants, so a filter like dt = '...' simplifies to
    // false for the other groups and the optimizer drops them before any file is opened.
    let mut all: Option<DataFrame> = None;
    for ((parts, _), files) in groups {
        let compression = compression(&files[0]);
        let table = listed::ListedFiles { json, compression, store: url.object_store(), schema: schema.clone(), files };
        let mut df = ctx.read_table(Arc::new(table))?;
        for k in &keys {
            // Hive and Spark name the folder for rows with no value __HIVE_DEFAULT_PARTITION__.
            let v = parts.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone()).filter(|v| v != "__HIVE_DEFAULT_PARTITION__");
            let in_file = df.schema().has_column_with_unqualified_name(k);
            if in_file && v.is_none() {
                // Outside any k= folder the file's own value is the only one; keep it, as text like the folders'.
                df = df.with_column(k, cast(col(Column::from_name(k)), DataType::Utf8))?;
                continue;
            }
            if let (true, Some(folder)) = (in_file, v.clone()) {
                // A file may repeat its folder's value as a column; allowed while they agree (or the
                // file's is NULL), checked per row as the group is read. The column is then replaced
                // by the folder literal below, so partition filters still prune whole groups.
                let (path, k2) = (path.to_string(), k.clone());
                let agree = create_udf("partition_agrees", vec![DataType::Utf8], DataType::Boolean, Volatility::Immutable, Arc::new(move |args| {
                    let col = args[0].to_array(1)?;
                    for s in col.as_string::<i32>().iter().flatten() {
                        if s != folder {
                            return Err(datafusion::error::DataFusionError::Execution(format!("{path}: partition folder {k2}={folder} disagrees with a file's {k2} column value {s}")));
                        }
                    }
                    Ok(datafusion::logical_expr::ColumnarValue::Scalar(ScalarValue::Boolean(Some(true))))
                }));
                df = df.filter(agree.call(vec![cast(col(Column::from_name(k)), DataType::Utf8)]))?;
            }
            df = df.with_column(k, lit(ScalarValue::Utf8(v)))?;
        }
        all = Some(match all {
            None => df,
            Some(prev) => prev.union(df)?,
        });
    }
    ctx.register_table(name, all.expect("files is not empty").into_view())?;
    Ok(())
}

/// The object as it is now: source rows with the latest edit per (key, field) applied.
/// Built in a private session, so the raw source is never nameable from user SQL.
async fn current(name: &str, ob: &Object, pool: &Store) -> Result<DataFrame> {
    let predicates = match pool {
        Store::Shared(scope) => scope.predicates(name, ob)?,
        _ if ob.tenant_key.is_some() => return Err("missing tenant context".into()),
        _ => vec![],
    };
    let ctx = new_ctx();
    ob.register(&ctx, false, &predicates).await?;
    overlay(name, ob, ctx, pool.latest(name).await?).await
}

async fn overlay(name: &str, ob: &Object, ctx: SessionContext, rows: Vec<(String, String, String)>) -> Result<DataFrame> {
    let column = |pick: fn(&(String, String, String)) -> &str| -> ArrayRef {
        Arc::new(StringArray::from_iter_values(rows.iter().map(pick)))
    };
    let edits = RecordBatch::try_new(
        Arc::new(Schema::new(["key", "field", "value"].map(|n| Field::new(n, DataType::Utf8, false)).to_vec())),
        vec![column(|r| &r.0), column(|r| &r.1), column(|r| &r.2)],
    )?;

    ctx.register_batch("edits", edits)?;
    let src = ctx.table("src").await?;
    // Only fields that have edits get the overlay. Untouched fields stay plain source columns, so
    // filters on them (e.g. a dt partition) reach the source and skip the files they exclude.
    let edited: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    let (mut pivots, mut selects) = (Vec::new(), Vec::new());
    for field in ob.properties.keys() {
        let ty = src.schema().field_with_unqualified_name(field).map_err(|_| format!("{name}: source has no column {field:?}"))?.data_type();
        if edited.contains(field.as_str()) {
            pivots.push(format!(r#"max(CASE WHEN field = '{field}' THEN value END) AS "{field}""#));
            selects.push(format!(r#"CASE WHEN p."{field}" IS NULL THEN src."{field}" ELSE arrow_cast(p."{field}", '{ty}') END AS "{field}""#));
        } else {
            selects.push(format!(r#"src."{field}" AS "{field}""#));
        }
    }
    let sql = if pivots.is_empty() {
        format!("SELECT {} FROM src", selects.join(", "))
    } else {
        format!(
            r#"SELECT {} FROM src LEFT JOIN (SELECT key AS "edit.key", {} FROM edits GROUP BY key) p ON arrow_cast(src."{}", 'Utf8') = p."edit.key""#,
            selects.join(", "),
            pivots.join(", "),
            ob.key
        )
    };
    Ok(ctx.sql(&sql).await?)
}

/// A query session for one request, plus what lineage needs: each table's plan (to spot object
/// reads in a query plan) and each derived object's inputs.
struct Session {
    ctx: SessionContext,
    views: Vec<(String, LogicalPlan)>,
    derived: BTreeMap<String, Vec<String>>,
    identifiers: Vec<(String, Arc<AtomicBool>)>,
}

// Read-only SQL: CREATE EXTERNAL TABLE would otherwise read the raw files directly.
fn read_only() -> SQLOptions {
    SQLOptions::new().with_allow_ddl(false).with_allow_dml(false).with_allow_statements(false)
}

/// Build a query session for one request. Columns the request may not read become typed NULLs.
async fn session(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str) -> Result<Session> {
    session_for(o, pool, user, purpose, justification, None).await
}

async fn session_for(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str, fresh: Option<&materialize::Range>) -> Result<Session> {
    if let Some(required) = o.purposes.get(purpose).and_then(|p| p.require_quality.as_ref()) {
        status::gate(o, pool, required).await.map_err(|_| "quality gate unavailable or not passing")?;
    }
    let mut s = Session { ctx: new_ctx(), views: Vec::new(), derived: BTreeMap::new(), identifiers: Vec::new() };
    s.ctx.add_optimizer_rule(Arc::new(identifiers::Untrack));
    let register = |s: &mut Session, obj: &str, df: DataFrame| -> Result<()> {
        let ob = &o.objects[obj];
        let mut exprs = Vec::new();
        let mut visible = false;
        for f in df.schema().fields() {
            let name = f.name();
            let field = format!("{obj}.{name}");
            if !allowed(o, Some(pool), user, "read", uid("Field", &field)?, purpose, justification)? {
                exprs.push(lit(ScalarValue::try_from(f.data_type())?).alias(name));
                continue;
            }
            visible = true;
            let mut expr = Expr::Column(Column::from_name(name));
            if ob.properties[name].tags.iter().any(|t| t == "identifier") {
                // Counted when it survives projection pruning, including filters, joins and subqueries.
                let (tracked, used) = identifiers::track(&field, expr);
                s.identifiers.push((field.clone(), used));
                expr = tracked.alias(name);
            }
            exprs.push(expr);
        }
        let mut view = df.select(exprs)?;
        if !visible {
            view = view.limit(0, Some(0))?;
        }
        // DataFusion lowercases unquoted SQL identifiers, so `FROM Agent` resolves to "agent".
        s.views.push((obj.to_lowercase(), view.logical_plan().clone()));
        s.ctx.register_table(obj.to_lowercase(), view.into_view())?;
        Ok(())
    };
    if let Some(range) = fresh {
        let Store::Shared(scope) = pool else { return Err("shared summary required".into()) };
        let name = &range.object;
        let ob = o.objects.get(name).ok_or("unknown summary")?;
        let ctx = new_ctx();
        let table = postgres::table(ob.source.as_deref().ok_or("missing source")?, ob, false,
            &scope.predicates(name, ob)?, &[], Some(range)).await?;
        ctx.register_table("src", Arc::new(table))?;
        register(&mut s, name, ctx.table("src").await?)?;
        return Ok(s);
    }
    let live=!o.reconciliation.is_empty() && !matches!(pool,Store::Replay(..));
    let built=build_selected(o, Some(pool), &mut s.derived,None,live).await?;
    if !matches!(pool,Store::Replay(..)) {
        for name in o.reconciliation.keys() {
            if operator::decision(o,purpose,&format!("{name}.id"))?=="allowed" {
                // An incomplete identity scan must not disable unrelated source queries.
                if let Ok(df)=cross::table(o,pool,name,&built).await {register(&mut s,name,df)?;}
            }
        }
    }
    for (obj, df) in built {
        register(&mut s, obj, df)?;
    }
    Ok(s)
}

/// Without a store, plan the entire revision using only source schemas.
// Only validated object names and fixed hints may cross the service log boundary.
#[derive(Debug)]
struct PlanIssue(String);

impl std::fmt::Display for PlanIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl Error for PlanIssue {}

fn project_derived(obj: &str, ob: &Object, df: DataFrame) -> Result<DataFrame> {
    // Keep the SQL's column order; drop undeclared columns, like source columns are dropped.
    let props = &ob.properties;
    let cols: Vec<String> = df.schema().fields().iter().map(|f| f.name().clone()).filter(|n| props.contains_key(n)).collect();
    if let Some(missing) = props.keys().find(|p| !cols.contains(p)) {
        return Err(PlanIssue(format!("{obj}: sql does not return property {missing:?}")).into());
    }
    let df = df.select(cols.iter().map(|c| Expr::Column(Column::from_name(c))))?;
    Ok(df)
}

async fn build_objects<'a>(
    o: &'a Ontology, pool: Option<&Store>, derived: &mut BTreeMap<String, Vec<String>>,
) -> Result<Vec<(&'a String, DataFrame)>> {
    build_selected(o,pool,derived,None,false).await
}

async fn build_selected<'a>(
    o: &'a Ontology, pool: Option<&Store>, derived: &mut BTreeMap<String, Vec<String>>,
    selected: Option<&[String]>, isolate:bool,
) -> Result<Vec<(&'a String, DataFrame)>> {
    let wanted=|name:&String|selected.is_none_or(|names|names.contains(name));
    // Objects are built unmasked in a private session, so derived SQL sees full data and the raw
    // sources stay unnameable. Each object is then masked for this request on its own grants.
    // Identifier reads inside derived SQL are not audited: tag derived columns that carry identifiers.
    let private = new_ctx();
    let mut built: Vec<(&String, DataFrame)> = Vec::new();
    let mut plans = Vec::new();
    let mut batches = BTreeMap::new();
    if pool.is_some() {
        let sheets=sheet::batches(std::path::Path::new("."), o.objects.iter().filter(|(n,_)|wanted(n)).map(|(n, ob)| (n.as_str(), ob))).await;
        batches=match sheets {Err(_) if isolate=>BTreeMap::new(),other=>other?};
        batches.extend(rest::selected(o, false, selected, isolate).await?);
    }
    for (obj, ob) in o.objects.iter().filter(|(n, ob)| wanted(n)&&ob.sql.is_none()) {
        if isolate && ob.source.as_deref().is_some_and(|s| Connector::of(s).typed()) && !batches.contains_key(obj){continue}
        let frame = async {match (pool, batches.remove(obj)) {
            (Some(pool), Some(batch)) => {
                let ctx = new_ctx();
                ctx.register_batch("src", batch)?;
                overlay(obj, ob, ctx, pool.latest(obj).await?).await
            }
            (Some(pool), None) => current(obj, ob, pool).await,
            (None, _) => serve::validate_source(o, obj, ob).await,
        }}.await;
        let df = match frame {
            Err(_) if isolate => continue,
            Err(_) if pool.is_none() && o.security.is_some() => {
                return Err(PlanIssue(format!("{obj} schema: check source access, columns and action rules")).into());
            }
            other => other?,
        };
        plans.push((obj.to_lowercase(), df.logical_plan().clone()));
        private.register_table(obj.to_lowercase(), df.clone().into_view())?;
        built.push((obj, df));
    }
    if selected.is_some(){return Ok(built)}
    // Derived objects may build on each other: keep registering until all are in, or none can be.
    let mut pending: Vec<_> = o.objects.iter().filter(|(obj,_)|!o.reconciliation.contains_key(*obj)).filter_map(|(obj, ob)| Some((obj, ob.sql.as_deref()?))).collect();
    while !pending.is_empty() {
        let mut left = Vec::new();
        let mut first_err = None;
        for (obj, sql) in pending.iter().copied() {
            match private.sql_with_options(sql, read_only()).await {
                Ok(df) => {
                    if matches!(pool,Some(Store::Replay(..))){ temporal::deterministic(df.logical_plan())?; }
                    let df = project_derived(obj, &o.objects[obj], df)?;
                    derived.insert(obj.to_lowercase(), lineage::tables(df.logical_plan(), &plans));
                    let df = o.candidates.get(obj).cloned().unwrap_or(df);
                    plans.push((obj.to_lowercase(), df.logical_plan().clone()));
                    private.register_table(obj.to_lowercase(), df.clone().into_view())?;
                    built.push((obj, df));
                }
                Err(e) => {
                    first_err.get_or_insert((obj, e));
                    left.push((obj, sql));
                }
            }
        }
        if left.len() == pending.len() {
            if isolate && built.len()<o.objects.values().filter(|o|o.source.is_some()).count()+derived.len(){break}
            let (obj, error) = first_err.expect("nothing registered, so something failed");
            if pool.is_none() && o.security.is_some() {
                return Err(PlanIssue(format!("{obj}: check derived SQL, referenced objects, columns and dependency cycles")).into());
            }
            return Err(format!("{obj}: {error}").into());
        }
        pending = left;
    }
    Ok(built)
}

#[cfg(test)]
async fn query(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str, sql: &str) -> Result<Vec<RecordBatch>> {
    query_for(o, pool, user, purpose, justification, sql, None).await.map(|(rows,_)| rows)
}

async fn query_for(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str, sql: &str, fresh: Option<&materialize::Range>) -> Result<(Vec<RecordBatch>,Vec<String>)> {
    let justification = justification.trim();
    let (s, df, inputs) = plan_query(o, pool, user, purpose, justification, sql, fresh).await?;
    let out = serve::limits::collect(df, true).await?;
    report_reads(pool, &s, user, purpose, justification, "query", &inputs).await?;
    Ok((out,inputs))
}

async fn plan_query(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str, sql: &str, fresh: Option<&materialize::Range>) -> Result<(Session, DataFrame, Vec<String>)> {
    let s = session_for(o, pool, user, purpose, justification, fresh).await?;
    if o.security.is_some() || serve::limits::active() {
        use datafusion::sql::{parser::Statement, sqlparser::ast::Statement as Sql};
        let state = s.ctx.state();
        let stmt = state.sql_to_statement(sql, &state.config().options().sql_parser.dialect)?;
        if !matches!(stmt, Statement::Statement(q) if matches!(*q, Sql::Query(_))) {
            return Err("shared SQL accepts queries only".into());
        }
    }
    let df = s.ctx.sql_with_options(sql, read_only()).await?;
    let inputs = lineage::tables(df.logical_plan(), &s.views);
    if fresh.is_some() && inputs.is_empty() { return Err("summary reference required".into()); }
    Ok((s, df, inputs))
}

/// Lineage for a completed read. Derived objects are built inside the read, so their build steps
/// ran too: report them upstream first.
async fn report_reads(pool: &Store, s: &Session, user: &str, purpose: &str, justification: &str, job: &str, inputs: &[String]) -> Result<()> {
    if let Store::Shared(scope) = pool {
        let fields: Vec<_> = s.identifiers.iter().filter(|(_, used)| used.load(Ordering::Relaxed)).map(|(f, _)| f.clone()).collect();
        return security::audit(&mut *scope.db.acquire().await?, &scope.context, job, "allowed", &fields).await;
    }
    for (field, used) in &s.identifiers {
        if used.load(Ordering::Relaxed) {
            pool.audit(user, purpose, justification, field).await?;
        }
    }
    if matches!(pool, Store::Replay(..)) { return Ok(()); }
    for (name, from) in lineage::derivations(inputs, &s.derived) {
        lineage::emit(lineage::event(&format!("derive.{name}"), user, purpose, &from, &[name], json!({}))).await;
    }
    lineage::emit(lineage::event(&format!("{purpose}.{job}"), user, purpose, inputs, &[], json!({}))).await;
    Ok(())
}

/// The row of `table` whose `field` equals `value`, as a batch. Fields this request may not read are
/// NULL in the view and left out here. Filtering in the DataFrame API keeps `value` out of any SQL.
async fn row(ctx: &SessionContext, table: &str, field: &str, value: &str) -> Result<Option<RecordBatch>> {
    let df = ctx.table(table).await?.filter(cast(Expr::Column(Column::from_name(field)), DataType::Utf8).eq(lit(value)))?;
    let batches = serve::limits::collect(df.limit(0, Some(2))?, false).await?;
    match batches.iter().map(RecordBatch::num_rows).sum::<usize>() {
        0 => return Ok(None),
        1 => {}
        n => return Err(format!("{n} {table} rows have {field} = {value:?}").into()),
    }
    Ok(batches.into_iter().find(|b| b.num_rows() == 1))
}

fn record(batch: &RecordBatch, ob: &Object) -> Result<Map<String, Value>> {
    let [mut row]: [Map<String, Value>; 1] = serde_json::from_slice(&json_rows(std::slice::from_ref(batch))?)?;
    // Avoid decoding exact database decimals through a JSON floating-point number.
    if ob.source.as_deref().is_some_and(|p| Connector::of(p) == Connector::Relational) {
        for (i, field) in batch.schema().fields().iter().enumerate() {
            if matches!(field.data_type(), DataType::Decimal128(..)) && !batch.column(i).is_null(0) {
                let value = ScalarValue::try_from_array(batch.column(i), 0)?.cast_to(&DataType::Utf8)?;
                row.insert(field.name().clone(), json!(value.to_string()));
            }
        }
    }
    Ok(row)
}

fn json_rows(batches: &[RecordBatch]) -> Result<Vec<u8>> {
    let mut w = datafusion::arrow::json::ArrayWriter::new(Vec::new());
    w.write_batches(&batches.iter().collect::<Vec<_>>())?;
    w.finish()?;
    Ok(w.into_inner())
}

/// One object by key, with each link followed one step (nested under the link's name). A link
/// whose field or target this purpose cannot see is left out, as `describe` does.
async fn get(o: &Ontology, pool: &Store, user: &str, purpose: &str, justification: &str, object: &str, key: &str) -> Result<Value> {
    let ob = o.objects.get(object).ok_or(format!("unknown object {object:?}"))?;
    let justification = justification.trim();
    let s = session(o, pool, user, purpose, justification).await?;
    // A key this purpose cannot read is NULL, so a hidden object looks the same as a missing one.
    let batch = row(&s.ctx, &object.to_lowercase(), &ob.key, key).await?.ok_or(format!("no {object} with key {key:?}"))?;
    let mut found = record(&batch, ob)?;
    let mut inputs = vec![object.to_lowercase()];
    for (name, l) in &ob.links {
        // Match incoming traversal before JSON serialization can round a numeric join key.
        let via = ScalarValue::try_from_array(batch.column_by_name(&l.via).ok_or("missing link field")?, 0)?;
        if via.is_null() { continue; }
        let target = l.to.to_lowercase();
        let via = via.cast_to(&DataType::Utf8)?.to_string();
        if let Some(linked) = row(&s.ctx, &target, &o.objects[&l.to].key, &via).await? {
            found.insert(name.clone(), Value::Object(record(&linked, &o.objects[&l.to])?));
            inputs.push(target);
        }
    }
    inputs.sort();
    inputs.dedup();
    report_reads(pool, &s, user, purpose, justification, "get", &inputs).await?;
    Ok(Value::Object(found))
}

/// Run an action: check Cedar, the parameters and the rules, then append to the edit log.
/// Returns the committed edit and its recorded version when covered.
#[allow(clippy::too_many_arguments)]
async fn act(
    o: &Ontology, pool: &Store, user: &str, purpose: &str,
    action: &str, key: &str, params: &Map<String, Value>, reason: &str,
) -> Result<temporal::Receipt> {
    let object = &o.actions.get(action).ok_or("unknown action")?.on;
    let revision = pool.revision(object, key).await?;
    let (before, after) = match validate(o, Input::Store(pool), user, purpose, action, key, params, reason).await? {
        Validation::Denied => return Err(format!("{action} is not permitted for purpose {purpose:?}").into()),
        Validation::Rejected(rule) => return Err(format!("rule failed: {rule}").into()),
        Validation::Accepted(before, after, _) => (before, after),
    };
    append_edit(o, None, pool, user, purpose, action, object, key, reason, revision, before, after).await?
        .ok_or_else(|| "record changed, reread before editing".into())
}

enum Input<'a> { Store(&'a Store), Fixture(DataFrame) }
enum Validation { Denied, Rejected(String), Accepted(Map<String, Value>, Map<String, Value>, bool) }

#[allow(clippy::too_many_arguments)]
async fn validate(
    o: &Ontology, input: Input<'_>, user: &str, purpose: &str,
    action: &str, key: &str, params: &Map<String, Value>, reason: &str,
) -> Result<Validation> {
    let a = o.actions.get(action).ok_or(format!("unknown action {action:?}"))?;
    if reason.trim().is_empty() {
        return Err("a reason is required".into());
    }
    let store = match &input {
        Input::Store(pool) => Some(*pool),
        Input::Fixture(_) => None,
    };
    if !allowed(o, store, user, &format!("act:{action}"), uid("Object", &a.on)?, purpose, reason)? {
        return Ok(Validation::Denied);
    }
    let mut given: Vec<_> = params.keys().collect();
    let mut wanted: Vec<_> = a.set.iter().collect();
    given.sort();
    wanted.sort();
    if given != wanted {
        return Err(format!("{action} takes exactly {:?}", a.set).into());
    }

    let ob = &o.objects[&a.on];
    let source = match input {
        Input::Store(pool) => current(&a.on, ob, pool).await?,
        Input::Fixture(df) => df,
    };
    let batch = unique_row(source, ob, key).await?.ok_or(format!("no {} with key {key:?}", a.on))?;
    validate_row(a, batch, params).await
}

async fn unique_row(source: DataFrame, ob: &Object, key: &str) -> Result<Option<RecordBatch>> {
    let row = source.filter(cast(Expr::Column(Column::from_name(&ob.key)), DataType::Utf8).eq(lit(key)))?;
    let batches = serve::limits::collect(row.limit(0, Some(2))?, false).await?;
    if batches.iter().map(RecordBatch::num_rows).sum::<usize>() != 1 {
        return Ok(None);
    }
    Ok(batches.into_iter().find(|b| b.num_rows() == 1))
}

async fn validate_row(a: &Action, batch: RecordBatch, params: &Map<String, Value>) -> Result<Validation> {
    let refund = a.execute.is_some();
    if refund && !refunds::valid_amount(&batch, params)? {
        return Ok(Validation::Rejected("invalid sandbox refund".into()));
    }
    // The proposed object: current row with the parameters swapped in, typed like the source.
    let mut before = Map::new();
    let mut after = Map::new();
    let mut proposed = Vec::new();
    for (i, f) in batch.schema().fields().iter().enumerate() {
        let name = f.name();
        match params.get(name) {
            Some(v) => {
                let old = ScalarValue::try_from_array(batch.column(i), 0)?;
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => return Err(format!("{name}: unsupported value {v}").into()),
                };
                let typed = ScalarValue::Utf8(Some(text.clone())).cast_to(f.data_type()).map_err(|e| format!("{name}: {e}"))?;
                if a.approval.is_some() {
                    before.insert(name.clone(), approvals::typed(&old)?);
                    if typed.is_null() { return Err("invalid approval value".into()); }
                    after.insert(name.clone(), approvals::typed(&typed)?);
                } else {
                    before.insert(name.clone(), if old.is_null() { Value::Null } else { json!(old.to_string()) });
                    // JSONB rewrites floating-point notation. Replay the exact text that passed the cast.
                    after.insert(name.clone(), if v.is_f64() { Value::String(text) } else { v.clone() });
                }
                proposed.push(lit(typed).alias(name));
            }
            None => proposed.push(Expr::Column(Column::from_name(name))),
        }
    }
    if refund {
        before.insert("refunded".into(), refunds::value(&batch, "refunded")?);
    }
    let ctx = new_ctx();
    ctx.register_table("proposed", ctx.read_batch(batch)?.select(proposed)?.into_view())?;
    if let Some(rule) = failed_rule(a, &ctx).await? {
        return Ok(Validation::Rejected(rule));
    }
    let review = match &a.approval {
        Some(policy) => evaluate_rule(approvals::plan_condition(&ctx, &policy.when).await?, &policy.when).await?.ok_or("NULL approval condition")?,
        None => false,
    };
    let mandatory = refund && params["amount"].as_i64().is_some_and(|n| n > refunds::REVIEW_LIMIT);
    Ok(Validation::Accepted(before, after, review || mandatory))
}

async fn failed_rule(a: &Action, ctx: &SessionContext) -> Result<Option<String>> {
    for rule in &a.rules {
        if evaluate_rule(plan_rule(ctx, rule).await?, rule).await? != Some(true) {
            return Ok(Some(rule.clone()));
        }
    }

    Ok(None)
}

async fn evaluate_rule(plan: DataFrame, rule: &str) -> Result<Option<bool>> {
    let out = plan.collect().await?;
    let mut rows = out.iter().filter(|b| b.num_rows() > 0);
    let ok = rows.next().filter(|b| b.num_rows() == 1 && rows.next().is_none())
        .and_then(|b| b.column(0).as_boolean_opt())
        .ok_or_else(|| format!("rule must return one boolean: {rule}"))?;
    Ok((!ok.is_null(0)).then(|| ok.value(0)))
}

async fn plan_rule(ctx: &SessionContext, rule: &str) -> Result<DataFrame> {
    let df = ctx.sql_with_options(&format!("SELECT ({rule}) AS ok FROM proposed"), read_only()).await?;
    if df.schema().fields().len() != 1 || df.schema().field(0).data_type() != &DataType::Boolean {
        return Err(format!("rule must return one boolean: {rule}").into());
    }
    Ok(df)
}

#[tokio::main]
async fn main() -> Result<()> {
    cli(std::env::args().skip(1).collect()).await
}

async fn cli(args: Vec<String>) -> Result<()> {
    let argv = args.iter().map(String::as_str).collect::<Vec<_>>();
    if help::show(&argv)? {
        return Ok(());
    }
    if let ["auth", cmd, "google"] = argv.as_slice() { return auth::run(cmd).await; }
    if argv.first() == Some(&"auth") { return Err("usage: onto auth <login|status|logout> google".into()); }
    if let [cmd @ ("status" | "drift" | "diff" | "doctor" | "compare"), args @ ..] = argv.as_slice() {
        let result = match *cmd {
            "diff" => diff::run(args),
            "status" => status::run(args).await,
            "drift" => drift::run(args).await,
            "compare" => diff::purposes(args),
            _ => doctor::run(args).await,
        };
        match result {
            Ok(false) => return Ok(()),
            Ok(true) => std::process::exit(1),
            Err(msg) => { eprintln!("{msg}"); std::process::exit(2); }
        }
    }
    if let ["refresh", args @ ..] = argv.as_slice() { return materialize::run(args).await; }
    if let ["approvals", args @ ..] = argv.as_slice() { return approvals::cli(args).await; }
    if argv == ["demo"] { return operator::demo().await; }
    match argv[..] {
        ["demo", "--interactive"] => return inspect::demo(None).await,
        ["demo", "--interactive", "--output", path] => return inspect::demo(Some(path)).await,
        ["inspect", dataset, tenant, "--output", path] => return inspect::run(dataset, tenant, path).await,
        _ => (),
    }
    if argv == ["serve"] { return serve::run(serve::Mode::Shared).await; }
    // MCP clients launch servers from arbitrary directories; ONTO_DIR points at the ontology.
    let author = argv.first() == Some(&"author");
    if let Some(dir) = std::env::var_os("ONTO_DIR") && let Err(e) = std::env::set_current_dir(dir) {
        if author { eprintln!("cannot open ONTO_DIR"); std::process::exit(2); }
        return Err(e.into());
    }
    if let ["reconcile", rest @ ..] = argv.as_slice() {
        match cross::cli(rest).await {
            Ok(true)=>std::process::exit(1), Ok(false)=>return Ok(()),
            Err(e)=>{eprintln!("{e}");std::process::exit(2)}
        }
    }
    if let ["discover", rest @ ..] = argv.as_slice() {
        return relationships::run(rest).await;
    }
    if author {
        let mode = match argv.as_slice() {
            ["author"] => serve::Mode::Author(None),
            ["author", "--assist"] => serve::Mode::Assist(false),
            ["author", "--assist", "--new"] => serve::Mode::Assist(true),
            _ => { eprintln!("usage: onto author [--assist [--new]]"); std::process::exit(2); }
        };
        if let Err(e) = serve::run(mode).await {
            eprintln!("{e}");
            std::process::exit(2);
        }
        return Ok(());
    }
    if argv == ["init"] || argv == ["init", "--playground"] { return discover::starter(argv.len() == 2); }
    if let ["init", dir, keys @ ..] = argv.as_slice() {
        if *dir == "--guided" {
            let (source, args) = keys.split_first().ok_or("use onto init --guided <directory> or see onto init --help")?;
            return guide::run(source, args).await;
        }
        if dir.starts_with("https://docs.google.com/") && !keys.contains(&"--alias") {
            return guide::run(dir, keys).await;
        }
        if *dir == "--draft" {
            let [name, source, args @ ..] = keys else { return Err("use onto init --draft NAME SOURCE [options]".into()) };
            if !plain(name) || source.starts_with("--") { return Err("expected a plain draft name and scripted source".into()); }
            return discover::init(source, args, Some(name)).await;
        }
        return discover::init(dir, keys, None).await;
    }
    match argv[..] {
        ["serve", "--local"] => return serve::run(serve::Mode::Local(None)).await,
        ["serve", "--local", purpose] => return serve::run(serve::Mode::Local(Some(purpose))).await,
        _ => (),
    }
    let o = load(&std::fs::read_to_string("ontology.yaml")?)?;
    if let ["projection", args @ ..] = argv.as_slice() {
        return storage::projection(&o, args).await;
    }
    if let Some(sec) = &o.security {
        match argv[..] {
            ["history", dataset, tenant, object, key] => return security::history(&o, dataset, tenant, object, key).await,
            ["runs", ref args @ ..] => return activity::operator(sec,args).await,
            ["audit", dataset, tenant, id] => return security::decisions(sec, dataset, tenant, id).await,
            ["policies"] | ["test"] | ["metrics", _] | ["explain", _, _] => (),
            _ => return Err("shared projects require onto serve or scoped operator history or audit".into()),
        }
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "unknown".into());
    if temporal::cli(&o, &user, &argv).await? { return Ok(()); }
    match argv[..] {
        ["build", ref args @ ..] => build::run(o, args, &user).await?,
        ["explain", purpose, field] => operator::explain(&o, purpose, field)?,
        ["metrics", purpose] => metrics::catalog(&o, purpose)?,
        ["test", "transforms"] => build::test(&o, &user).await?,
        ["test", "metrics"] | ["test", "metrics", "--details"] => metrics::suite(&o, &user, "onto.metrics.yaml", argv.len() == 3).await?,
        ["test"] => operator::test(&o, &std::fs::read_to_string("onto.tests.yaml")?).await?,
        ["history", object, key] => {
            if !o.objects.contains_key(object) { return Err(format!("unknown object {object}").into()); }
            println!("{}", serde_json::to_string_pretty(&storage::open().await?.history(object, key).await?)?);
        }
        ["policies"] => print!("{}", cedar_policies(&o)),
        ["runs", ref args @ ..] => activity::cli(&storage::open().await?, &user, args).await?,
        ["audit"] => println!("{}", serde_json::to_string_pretty(&storage::open().await?.audit_log().await?)?),
        ["query", purpose, sql, ref rest @ ..] => {
            output::query(&o, &storage::open().await?, &user, purpose, sql, rest).await?;
        }
        ["get", purpose, object, key] | ["get", purpose, object, key, _] => {
            let justification = args.get(4).map_or("", String::as_str);
            let out = get(&o, &storage::open().await?, &user, purpose, justification, object, key).await?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        ["act", purpose, "--batch", input, reason] | ["act", purpose, "--batch", input, reason, "--preview"] => {
            let steps: Vec<batch::Step> = serde_json::from_str(input)?;
            let result = batch::local(&o,&storage::open().await?,&user,purpose,&steps,reason,argv.len()==6).await?;
            println!("{result}");
        }
        ["act", purpose, action, key, params, reason] => {
            let params: Map<String, Value> = serde_json::from_str(params)?;
            let db = storage::open().await?;
            let receipt = act(&o, &db, &user, purpose, action, key, &params, reason).await?;
            println!("{receipt}");
        }
        ["mcp", purpose] => {
            // stdout carries the protocol; nothing else may print to it on this path.
            use rmcp::ServiceExt;
            if std::env::var_os("ONTO_BOUNDED_MCP").is_some() {
                serve::limits::init(&serve::limits::load()?)?;
            }
            let server = mcp::OntoMcp::new(o, storage::open().await?, &user, purpose);
            server.serve(rmcp::transport::stdio()).await?.waiting().await?;
        }
        _ => return Err("invalid arguments, see onto <command> --help".into()),
    }
    Ok(())
}

/// Tests write real edits, so they get their own database and never touch the real edit log.
#[cfg(test)]
fn test_database_url() -> String {
    std::env::var("TEST_DATABASE_URL").expect("tests need TEST_DATABASE_URL: a scratch database, not the real edit log")
}

#[cfg(test)]
fn check_test_database(db: &str, live: Option<&str>) -> Result<()> {
    if db != "onto_test" {
        return Err("tests require a dedicated database named onto_test".into());
    }
    if let Some(url) = live {
        let options = url.parse::<sqlx::postgres::PgConnectOptions>()?;
        if options.get_database().unwrap_or(options.get_username()) == db {
            return Err("DATABASE_URL must not use the test database name".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Needs Postgres: TEST_DATABASE_URL=postgres://onto@127.0.0.1:54329/onto_test cargo test --locked -- --test-threads=1
    use super::*;
    use operator::LISTINGS;

    pub(super) fn listings(yaml: &str) -> Ontology {
        load(&yaml.replace("source: data/", "source: examples/listings/data/")).unwrap()
    }

    async fn setup() -> (Ontology, Store) {
        let o = listings(LISTINGS);
        let url = test_database_url();
        (o, connect(&url).await.unwrap())
    }

    async fn run(purpose: &str, sql: &str, justification: &str) -> Result<String> {
        let (o, pool) = setup().await;
        Ok(pretty_format_batches(&query(&o, &pool, "test", purpose, justification, sql).await?)?.to_string())
    }

    async fn correct_price(purpose: &str, key: &str, price: Value, reason: &str) -> Result<i64> {
        let (o, pool) = setup().await;
        let params = json!({ "price": price }).as_object().unwrap().clone();
        act(&o, &pool, "test", purpose, "CorrectPrice", key, &params, reason).await.map(|r| r.id)
    }

    #[tokio::test]
    async fn purpose_masks_fields_it_does_not_list() {
        let out = run("listing-maintenance", "SELECT name, phone FROM agent", "").await.unwrap();
        assert!(out.contains("Ana Pop"), "{out}");
        assert!(!out.contains("+4070"), "{out}");
    }

    #[tokio::test]
    async fn identifiers_need_justification_even_when_purpose_allows() {
        let out = run("agent-outreach", "SELECT phone FROM agent", "").await.unwrap();
        assert!(!out.contains("+4070"), "{out}");

        let out = run("agent-outreach", "SELECT phone FROM agent", "renewal-call-xyz").await.unwrap();
        assert!(out.contains("+40700000001"), "{out}");
        let (_, pool) = setup().await;
        assert!(pool.audit_log().await.unwrap().iter().any(|e| e["justification"] == "renewal-call-xyz"));
    }

    #[tokio::test]
    async fn unknown_purpose_sees_nothing() {
        let out = run("curiosity", "SELECT * FROM listing", "").await.unwrap();
        assert!(!out.contains("120000"), "{out}");
        for purpose in ["curiosity", "agent-outreach"] {
            let out = run(purpose, "SELECT count(*) AS n FROM listing", "").await.unwrap();
            assert!(out.contains("| 0 |"), "{out}");
        }
    }

    #[tokio::test]
    async fn audit_only_successful_identifier_accesses() {
        let (o, pool) = setup().await;
        let marker = uuid::Uuid::new_v4().to_string();
        let why = format!("  {marker}  ");
        let q = |sql| query(&o, &pool, "test", "owner", &why, sql);
        let logged = async || pool.audit_log().await.unwrap().iter().filter(|e| e["justification"] == marker.as_str()).count();
        let out = run("owner", "SELECT phone FROM agent", " \t ").await.unwrap();
        assert!(!out.contains("+4070"));
        q("SELECT 1").await.unwrap();
        q("SELECT name FROM agent").await.unwrap();
        q("SELECT count(*) FROM agent").await.unwrap();
        assert!(q("SELECT missing FROM agent").await.is_err());
        get(&o, &pool, "test", "owner", &why, "Street", "10").await.unwrap();
        assert!(get(&o, &pool, "test", "owner", &why, "Agent", "999").await.is_err());
        assert_eq!(logged().await, 0);
        q("SELECT name FROM agent a WHERE a.phone IS NOT NULL").await.unwrap();
        assert_eq!(logged().await, 1);
        q("SELECT * FROM listing WHERE agent_id IN (SELECT agent_id FROM agent WHERE phone LIKE '+4%')").await.unwrap();
        assert_eq!(logged().await, 2);
        get(&o, &pool, "test", "owner", &why, "Listing", "1").await.unwrap();
        assert_eq!(logged().await, 3);
    }

    #[tokio::test]
    async fn legacy_audit_log_is_imported_once_and_kept() {
        let (_, pool) = setup().await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("audit.log");
        let marker = uuid::Uuid::new_v4().to_string();
        let line = json!({ "ts": 1766000000, "user": "ana", "purpose": "owner", "justification": marker, "field": "Agent.phone" });
        std::fs::write(&file, format!("{line}\n")).unwrap();
        let ours = async || pool.audit_log().await.unwrap().into_iter().filter(|e| e["justification"] == marker.as_str()).collect::<Vec<_>>();
        pool.import_audit_log(&file).await.unwrap();
        pool.import_audit_log(&file).await.unwrap();
        let rows = ours().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0]["timestamp"].as_str().unwrap().starts_with("2025-12-17"), "{rows:?}");
        assert!(!file.exists() && std::fs::read_dir(dir.path()).unwrap().count() == 1, "kept under a new name");
        std::fs::write(&file, "not json\n").unwrap();
        assert!(pool.import_audit_log(&file).await.is_err_and(|e| e.to_string().contains("line 1")));
        assert!(file.exists() && ours().await.len() == 1, "a bad file is left alone");
    }

    #[tokio::test]
    async fn postgres_pushes_down_projections_and_row_filters() {
        use sqlx::{Connection, Executor};
        let url = test_database_url();
        let mut admin = sqlx::PgConnection::connect(&url).await.unwrap();
        admin.execute("DROP TABLE IF EXISTS projected; CREATE TABLE projected (id int PRIMARY KEY, a text, b text, d date, flag boolean);
            INSERT INTO projected VALUES (1, 'x', 'y', '2026-01-01', true), (2, 'z', NULL, '2026-01-02', false);
            DO $$ BEGIN CREATE ROLE onto_reader LOGIN; EXCEPTION WHEN duplicate_object THEN NULL; END $$;
            GRANT SELECT ON projected TO onto_reader").await.unwrap();
        // SAFETY: tests run on one thread (see the module note); nothing reads the environment concurrently.
        unsafe { std::env::set_var("PGSRC_DATABASE_URL", url.replacen("onto@", "onto_reader@", 1)) };
        let o = load("objects:\n  P:\n    source: postgres://pgsrc/public/projected\n    key: id\n    properties: { id: {}, a: {}, b: {}, d: {}, flag: {} }\npurposes: {}\n").unwrap();
        let ctx = SessionContext::new_with_config(SessionConfig::new().with_batch_size(2));
        o.objects["P"].register(&ctx, false, &[]).await.unwrap();
        let q = async |sql: &str| ctx.sql(sql).await.unwrap().collect().await.map(|b| pretty_format_batches(&b).unwrap().to_string());
        for predicate in ["flag = false", "1 < id AND b IS NULL AND a = 'z'", "d >= DATE '2026-01-02'", "CAST(id AS VARCHAR) = '2'"] {
            let sql = format!("SELECT count(*) AS n FROM src WHERE {predicate}");
            let plan = q(&format!("EXPLAIN {sql}")).await.unwrap();
            assert!(!plan.contains("FilterExec"), "{plan}");
            assert!(q(&sql).await.unwrap().contains("| 1 |"), "{sql}");
        }
        for predicate in ["a = 'x'' OR true --'", "CAST(id AS VARCHAR) = '01'", "id > 1 AND upper(a) = 'X'", "flag = false AND id = 1"] {
            let sql = format!("SELECT count(*) AS n FROM src WHERE {predicate}");
            assert!(q(&sql).await.unwrap().contains("| 0 |"), "{sql}");
        }
        // Registered with column b; once it is gone, only queries that use b can notice.
        admin.execute("ALTER TABLE projected DROP COLUMN b").await.unwrap();
        let out = q("SELECT id, a FROM src ORDER BY id").await.unwrap();
        assert!(out.contains("| 1  | x |") && out.contains("| 2  | z |"), "{out}");
        assert!(q("SELECT count(*) AS n FROM src").await.unwrap().contains("| 2 |"), "no columns, only the row count");
        assert!(q("SELECT b FROM src").await.is_err(), "b is read only when asked for");
        assert!(q("EXPLAIN SELECT b FROM src").await.is_ok(), "planning must not read source rows");
        admin.execute("INSERT INTO projected (id) VALUES (3), (4), (5)").await.unwrap();
        let mut stream = ctx.sql("SELECT id FROM src").await.unwrap().execute_stream().await.unwrap();
        for expected in [2, 2, 1] {
            assert_eq!(stream.try_next().await.unwrap().unwrap().num_rows(), expected);
        }
        assert!(stream.try_next().await.unwrap().is_none());
        assert!(q("SELECT count(*) AS n FROM src").await.unwrap().contains("| 5 |"));
        let mut early = ctx.sql("SELECT id FROM src").await.unwrap().execute_stream().await.unwrap();
        early.try_next().await.unwrap().unwrap();
        drop(early);
        admin.execute("SET lock_timeout = '5s'").await.unwrap();
        admin.execute("DROP TABLE projected").await.unwrap();
    }

    #[tokio::test]
    async fn filters_on_identifiers_reach_the_parquet_scan() {
        let o = listings(&LISTINGS.replacen("area_m2: {}", "area_m2: { tags: [identifier] }", 1));
        let (_, pool) = setup().await;
        let batches = query(&o, &pool, "test", "owner", "pruning-check", "EXPLAIN SELECT listing_id FROM listing WHERE area_m2 > 100").await.unwrap();
        let plan = pretty_format_batches(&batches).unwrap().to_string();
        let scans: Vec<_> = plan.lines().filter(|l| l.contains("DataSourceExec")).collect();
        assert!(!scans.is_empty() && scans.iter().all(|l| l.contains("predicate=area_m2@")), "Parquet can skip row groups: {plan}");
        assert!(!plan.contains("Listing.area_m2("), "the tracker is gone before execution: {plan}");
    }

    #[test]
    fn configuration_rejects_typos_and_reserved_action_arguments() {
        let yaml = LISTINGS;
        for (from, to) in [("tags:", "tag:"), ("rules:", "rule:")] {
            assert!(load(&yaml.replace(from, to)).err().unwrap().to_string().contains("unknown field"));
        }
        for field in ["key", "reason"] {
            let bad = yaml.replace("price: {}", &format!("price: {{}}\n      {field}: {{}}"))
                .replace("set: [price]", &format!("set: [{field}]"));
            assert!(load(&bad).err().unwrap().to_string().contains("reserved"));
        }
    }

    #[test]
    fn tests_require_a_separate_database_even_with_different_url_options() {
        assert!(check_test_database("onto", None).is_err());
        assert!(check_test_database("onto_test", Some("postgres://localhost/onto_test?application_name=live")).is_err());
        assert!(check_test_database("onto_test", Some("postgres://localhost/onto")).is_ok());
    }

    // Compares against a join-free query, so it holds whatever edits the database already has.
    #[tokio::test]
    async fn joins_work_within_purpose() {
        let joined = run(
            "listing-maintenance",
            "SELECT sum(l.price) AS total FROM listing l JOIN street s ON l.street_id = s.street_id WHERE s.name = 'Strada Lipscani'",
            "",
        )
        .await
        .unwrap();
        let direct = run("listing-maintenance", "SELECT sum(price) AS total FROM listing WHERE street_id = 10", "").await.unwrap();
        assert_eq!(joined, direct);
        assert!(joined.chars().any(|c| c.is_ascii_digit()), "join returned no total: {joined}");
    }

    #[tokio::test]
    async fn ddl_cannot_reach_raw_files() {
        let sql = "CREATE EXTERNAL TABLE raw STORED AS JSON LOCATION 'examples/listings/data/agents.json'";
        let err = run("listing-maintenance", sql, "").await.err().unwrap().to_string();
        assert!(err.contains("DDL not supported"), "{err}");
    }

    #[tokio::test]
    async fn derived_object_matches_its_definition_over_live_data() {
        // One statement, so both sides see the same edits even while other tests write prices.
        let out = run(
            "listing-maintenance",
            "SELECT count(*) AS mismatches, count(d.street_id) AS derived_rows FROM streetstats d FULL JOIN \
             (SELECT s.street_id, count(l.listing_id) AS listings, sum(l.price) AS total_price FROM street s \
              LEFT JOIN listing l ON l.street_id = s.street_id GROUP BY s.street_id) x ON d.street_id = x.street_id \
             WHERE d.street_id IS NULL OR x.street_id IS NULL OR d.listings <> x.listings \
                OR d.total_price IS DISTINCT FROM x.total_price",
            "",
        )
        .await
        .unwrap();
        assert!(out.contains("| 0          | 0            |"), "{out}");
        let rows = run("listing-maintenance", "SELECT * FROM streetstats", "").await.unwrap();
        assert!(rows.contains("Strada Lipscani"), "{rows}");
    }

    pub(super) async fn with_purpose(reads: &str) -> (Ontology, Store) {
        let yaml = LISTINGS;
        let pool = connect(&test_database_url()).await.unwrap();
        (listings(&yaml.replacen("purposes:\n", &format!("purposes:\n  probe:\n    reads: {reads}\n"), 1)), pool)
    }

    async fn rows(o: &Ontology, pool: &Store, sql: &str) -> usize {
        query(o, pool, "test", "probe", "", sql).await.unwrap().iter().map(RecordBatch::num_rows).sum()
    }

    #[tokio::test]
    async fn derived_object_gives_aggregates_without_the_rows() {
        let (o, pool) = with_purpose("[StreetStats.*]").await;
        assert_eq!(rows(&o, &pool, "SELECT * FROM streetstats WHERE total_price > 0 AND name IS NOT NULL").await, 2);
        assert_eq!(rows(&o, &pool, "SELECT * FROM listing WHERE price IS NOT NULL").await, 0, "listing rows stay hidden");
    }

    #[tokio::test]
    async fn star_grants_everything_but_identifiers_still_need_a_reason() {
        let (o, pool) = with_purpose(r#"["*"]"#).await;
        assert_eq!(rows(&o, &pool, "SELECT * FROM listing WHERE price IS NOT NULL").await, 3);
        assert_eq!(rows(&o, &pool, "SELECT * FROM streetstats WHERE total_price IS NOT NULL").await, 2);
        assert_eq!(rows(&o, &pool, "SELECT * FROM agent WHERE name IS NOT NULL").await, 2);
        assert_eq!(rows(&o, &pool, "SELECT * FROM agent WHERE phone IS NOT NULL").await, 0);
    }

    #[test]
    fn derived_objects_cannot_be_edited_or_ambiguous() {
        let yaml = LISTINGS;
        let on_derived = yaml.replace("    on: Listing\n    set: [price]", "    on: StreetStats\n    set: [name]");
        assert!(load(&on_derived).err().unwrap().to_string().contains("derived and cannot be edited"));
        let both = yaml.replace("  StreetStats:\n", "  StreetStats:\n    source: data/streets.json\n");
        assert!(load(&both).err().unwrap().to_string().contains("exactly one of source or sql"));
    }

    #[tokio::test]
    async fn derived_object_must_return_every_declared_property() {
        let yaml = LISTINGS.replace("sum(l.price) AS total_price", "sum(l.price) AS total");
        let (_, pool) = setup().await;
        let err = query(&listings(&yaml), &pool, "test", "listing-maintenance", "", "SELECT 1").await.unwrap_err();
        assert!(err.to_string().contains(r#"StreetStats: sql does not return property "total_price""#), "{err}");
    }

    #[test]
    fn unknown_source_format_fails_load() {
        let yaml = LISTINGS.replace("data/agents.json", "data/agents.txt");
        assert!(load(&yaml).err().unwrap().to_string().contains(r#"Agent: source "data/agents.txt" must be a .csv, .parquet, .json, .json.gz or .json.zst file, or a folder ending in /"#));
    }

    #[test]
    fn partition_folders_become_key_values() {
        assert_eq!(partitions("dt=2026-12-20/region=ro/part0"), [("dt".into(), "2026-12-20".into()), ("region".into(), "ro".into())]);
        assert_eq!(partitions("part0.parquet"), []);
        assert_eq!(partitions("batch1/part0"), [], "plain folders are not partitions");
        assert_eq!(partitions("ts=2026-12-20 10%3A00/part0"), [("ts".into(), "2026-12-20 10:00".into())], "Hive percent-encodes");
        assert_eq!(partitions("k=100%25/part0"), [("k".into(), "100%".into())]);
    }

    #[tokio::test]
    async fn csv_preserves_text_and_checks_the_whole_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("test #1.csv");
        let path = file.to_str().unwrap();
        std::fs::write(&file, "\u{feff}id,note\r\n001,\"line\n\"\"two\"\"\"\r\n002,\r\n003,\"\"\r\n")?;
        let ctx = new_ctx();
        register_source(&ctx, "t", path, false).await?;
        let batches = ctx.sql("select id, note from t order by id").await?.collect().await?;
        assert!(!batches[0].schema().field(0).is_nullable());
        assert!(batches[0].schema().field(1).is_nullable());
        assert_eq!(batches[0].column(0).as_string::<i32>().value(0), "001");
        let notes = batches[0].column(1).as_string::<i32>();
        assert_eq!(notes.value(0), "line\n\"two\"");
        assert_eq!(notes.null_count(), 2);
        for bad in ["3,\"open", "3,bad\"quote", "3,a,b"] {
            std::fs::write(&file, format!("id,note\n1,ok\n2,ok\n{bad}"))?;
            assert!(discover::csv_schema(path, 2).unwrap_err().to_string().contains("row 4"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn sql_reads_values_inside_json_text() {
        // Lake rows like {"location": "[{\"depth\":\"1\",\"slug\":\"springfield\"}, ...]"}: pick a level by its depth.
        let sql = r#"SELECT listing_id, json_get_str(l, 'slug') AS slug
            FROM (SELECT listing_id, unnest(json_get_array('[{"depth":"1","slug":"springfield"},{"depth":"2","slug":"downtown"}]')) AS l FROM listing WHERE listing_id = 1)
            WHERE json_get_str(l, 'depth') = '2'"#;
        let out = run("owner", sql, "").await.unwrap();
        assert!(out.contains("| 1          | downtown |"), "{out}");
        let out = run("owner", r#"SELECT '{"offer_type":{"id":"for-sale"}}' ->> 'offer_type' AS o"#, "").await;
        assert!(out.is_ok_and(|o| o.contains(r#"{"id":"for-sale"}"#)), "operators work too");
    }

    #[tokio::test]
    async fn partition_values_are_readable_columns() {
        let out = run("owner", "SELECT listing_id, dt FROM listing ORDER BY listing_id", "").await.unwrap();
        for row in ["| 1          | 2026-12-19 |", "| 2          | 2026-12-19 |", "| 3          | 2026-12-20 |"] {
            assert!(out.contains(row), "{out}");
        }
    }

    #[tokio::test]
    async fn hive_partition_folder_names_read_as_written_values() {
        use datafusion::dataframe::DataFrameWriteOptions;
        let dir = tempfile::tempdir().unwrap();
        let ctx = new_ctx();
        let out = dir.path().join("ts=2026-12-20 10%3A00").join("part.parquet");
        ctx.sql("SELECT 1 AS id").await.unwrap().write_parquet(out.to_str().unwrap(), DataFrameWriteOptions::new(), None).await.unwrap();
        register_source(&ctx, "t", &format!("{}/", dir.path().display()), false).await.unwrap();
        let b = ctx.sql("SELECT ts FROM t WHERE ts = '2026-12-20 10:00'").await.unwrap().collect().await.unwrap();
        let out = pretty_format_batches(&b).unwrap().to_string();
        assert!(out.contains("| 2026-12-20 10:00 |"), "{out}");
        let out = dir.path().join("ts=__HIVE_DEFAULT_PARTITION__").join("part.parquet");
        ctx.sql("SELECT 2 AS id").await.unwrap().write_parquet(out.to_str().unwrap(), DataFrameWriteOptions::new(), None).await.unwrap();
        let ctx = new_ctx();
        register_source(&ctx, "t", &format!("{}/", dir.path().display()), false).await.unwrap();
        let b = ctx.sql("SELECT id FROM t WHERE ts IS NULL").await.unwrap().collect().await.unwrap();
        let out = pretty_format_batches(&b).unwrap().to_string();
        assert!(out.contains("| 2  |") && !out.contains("| 1  |"), "Hive's default partition reads as NULL: {out}");
    }

    #[tokio::test]
    async fn partition_folder_may_repeat_a_file_column_that_agrees() {
        use datafusion::dataframe::DataFrameWriteOptions;
        let dir = tempfile::tempdir().unwrap();
        let ctx = new_ctx();
        for (folder, row) in [
            ("dt=2026-12-19", "1, '2026-12-19'"),
            ("dt=2026-12-20", "2, NULL"),
            ("", "3, '2026-12-21'"),
            ("dt=2026-12-22", "4, '2026-12-19'"),
        ] {
            let out = dir.path().join(folder).join(format!("part-{folder}.parquet"));
            // A NULL row keeps dt nullable in the file, as lake writers leave it.
            let sql = format!("SELECT id, CAST(dt AS DATE) AS dt FROM (VALUES ({row}), (NULL, NULL)) AS v(id, dt) WHERE id IS NOT NULL");
            ctx.sql(&sql).await.unwrap().write_parquet(out.to_str().unwrap(), DataFrameWriteOptions::new(), None).await.unwrap();
        }
        let path = format!("{}/", dir.path().display());
        register_source(&ctx, "t", &path, false).await.unwrap();
        let q = async |sql: &str| ctx.sql(sql).await.unwrap().collect().await.map(|b| pretty_format_batches(&b).unwrap().to_string());
        let out = q("SELECT id, dt FROM t WHERE dt <> '2026-12-22' ORDER BY id").await.unwrap();
        for row in ["| 1  | 2026-12-19 |", "| 2  | 2026-12-20 |", "| 3  | 2026-12-21 |"] {
            assert!(out.contains(row), "agreeing, NULL and folderless values read: {out}");
        }
        let err = q("SELECT id FROM t").await.unwrap_err().to_string();
        assert!(err.contains("partition folder dt=2026-12-22 disagrees with a file's dt column value 2026-12-19"), "{err}");
    }

    #[tokio::test]
    async fn partition_filters_skip_other_folders() {
        let plan = run("owner", "EXPLAIN SELECT listing_id, price FROM listing WHERE dt = '2026-12-20'", "").await.unwrap();
        assert!(plan.contains("20261220_103000"), "the matching partition is read: {plan}");
        assert!(!plan.contains("part-00000"), "the other partition is skipped: {plan}");
        let all = run("owner", "EXPLAIN SELECT listing_id FROM listing", "").await.unwrap();
        assert!(all.contains("part-00000") && all.contains("20261220_103000"), "{all}");
    }

    #[tokio::test]
    async fn s3_folders_read_like_local_ones() {
        // An in-memory store stands in for S3, registered where every session finds it, and the
        // ontology reads Listing from it through a full query: listing, reading, partitions, pruning.
        use object_store::{ObjectStoreExt, PutPayload, memory::InMemory, path::Path};
        let mem = Arc::new(InMemory::new());
        let local = |f: &str| PutPayload::from(std::fs::read(format!("examples/listings/data/listings/{f}")).unwrap());
        for (key, body) in [
            ("dt=2026-12-19/part-00000.snappy.parquet", local("dt=2026-12-19/part-00000.snappy.parquet")),
            ("dt=2026-12-20/20261220_103000_00012_x7k2q_0f3c9a1e", local("dt=2026-12-20/20261220_103000_00012_x7k2q_0f3c9a1e")),
            ("_SUCCESS", PutPayload::from_static(b"")),
            ("_temporary/0/part-9", PutPayload::from_static(b"not parquet")),
        ] {
            mem.put(&Path::from(format!("exports/listings/{key}")), body).await.unwrap();
        }
        new_ctx().register_object_store(ObjectStoreUrl::parse("s3://onto-test-bucket").unwrap().as_ref(), mem);
        let yaml = LISTINGS.replace("source: data/listings/", "source: s3://onto-test-bucket/exports/listings/");
        let o = listings(&yaml);
        let (_, pool) = setup().await;
        let q = |sql| query(&o, &pool, "test", "owner", "", sql);
        let out = pretty_format_batches(&q("SELECT dt, count(*) AS n FROM listing GROUP BY dt ORDER BY dt").await.unwrap()).unwrap().to_string();
        assert!(out.contains("| 2026-12-19 | 2 |") && out.contains("| 2026-12-20 | 1 |"), "{out}");
        let plan = pretty_format_batches(&q("EXPLAIN SELECT price FROM listing WHERE dt = '2026-12-20'").await.unwrap()).unwrap().to_string();
        assert!(plan.contains("exports/listings/dt=2026-12-20/20261220_103000"), "reads the S3 object: {plan}");
        assert!(!plan.contains("part-00000"), "pruned on S3 too: {plan}");
    }

    #[tokio::test]
    async fn s3_listings_are_reused_within_the_ttl() {
        use object_store::{ObjectStoreExt, PutPayload, memory::InMemory, path::Path};
        let mem = Arc::new(InMemory::new());
        let ctx = new_ctx();
        ctx.register_object_store(ObjectStoreUrl::parse("s3://onto-cache-bucket").unwrap().as_ref(), mem.clone());
        let put = async |k: &str| mem.put(&Path::from(format!("x/{k}")), PutPayload::from_static(b"p")).await;
        let n = async |ttl| listed(&ctx, "s3://onto-cache-bucket/x/", ttl).await.unwrap().len();
        let (minute, zero) = (std::time::Duration::from_secs(60), std::time::Duration::ZERO);

        assert_eq!(n(minute).await, 0);
        put("a").await.unwrap();
        assert_eq!(n(minute).await, 1, "empty listings are not cached");
        put("b").await.unwrap();
        assert_eq!(n(minute).await, 1, "within the TTL the cached listing is reused");
        assert_eq!(n(zero).await, 2, "after the TTL the folder is listed again");
    }

    #[tokio::test]
    async fn json_folders_read_like_parquet_ones() {
        let dir = std::env::temp_dir().join(format!("onto-json-{}", std::process::id()));
        let write = |rel: &str, body: &str| {
            let f = dir.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        };
        write("dt=2026-12-19/part-00000.json", "{\"id\": 1, \"name\": \"a\"}\n{\"id\": 2, \"name\": \"b\"}\n");
        write("dt=2026-12-20/20261220_x_00001", "{\"id\": 3, \"name\": \"c\"}\n");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, b"{\"id\": 4, \"name\": \"d\"}\n").unwrap();
        std::fs::write(dir.join("dt=2026-12-20/20261220_x_00002.gz"), gz.finish().unwrap()).unwrap();
        let zst = zstd::encode_all(&b"{\"id\": 5, \"name\": \"e\"}\n"[..], 0).unwrap();
        std::fs::write(dir.join("dt=2026-12-20/part-00003.json.zst"), zst).unwrap();
        write("_SUCCESS", "");
        write("_temporary/junk", "not json");
        let ctx = new_ctx();
        register_source(&ctx, "t", &format!("{}/", dir.display()), true).await.unwrap();
        let out = ctx.sql("SELECT dt, count(*) AS n, max(name) AS last FROM t GROUP BY dt ORDER BY dt").await.unwrap().collect().await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let out = pretty_format_batches(&out).unwrap().to_string();
        assert!(out.contains("| 2026-12-19 | 2 | b    |") && out.contains("| 2026-12-20 | 3 | e    |"), "plain, gzip and zstd parts: {out}");
    }

    #[test]
    fn format_must_be_known_and_match_the_source() {
        let yaml = LISTINGS;
        let with = |src: &str, fmt: &str| yaml.replace("    source: data/agents.json\n", &format!("    source: {src}\n    format: {fmt}\n"));
        assert!(load(&with("data/agents/", "json")).is_ok());
        assert!(load(&with("data/agents/", "jsn")).err().unwrap().to_string().contains(r#"format "jsn" must be parquet or json"#));
        assert!(load(&with("data/agents.json", "parquet")).err().unwrap().to_string().contains("format parquet does not match"));
    }

    #[tokio::test]
    async fn column_types_follow_the_newest_file() {
        // Local folders are listed fresh, so a rewritten newest file must show its new column.
        let dir = std::env::temp_dir().join(format!("onto-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = format!("{}/", dir.display());
        let columns = async || {
            let ctx = new_ctx();
            register_source(&ctx, "t", &path, true).await.unwrap();
            ctx.table("t").await.unwrap().schema().fields().iter().map(|f| f.name().clone()).collect::<Vec<_>>()
        };
        std::fs::write(dir.join("part-0.json"), "{\"id\": 1}\n").unwrap();
        assert_eq!(columns().await, ["id"]);
        assert_eq!(columns().await, ["id"], "same file, same (cached) types");
        std::fs::write(dir.join("part-0.json"), "{\"id\": 1, \"extra\": \"x\"}\n").unwrap();
        let after = columns().await;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(after, ["id", "extra"], "a rewritten file is read again");
    }

    #[tokio::test]
    async fn folder_with_only_markers_is_an_error_not_an_empty_object() {
        let dir = std::env::temp_dir().join(format!("onto-empty-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("_temporary")).unwrap();
        std::fs::write(dir.join("_SUCCESS"), "").unwrap();
        let path = format!("{}/", dir.display());
        let err = register_source(&SessionContext::new(), "t", &path, false).await.unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(err.to_string().contains("no part files"), "{err}");
    }

    #[test]
    fn local_actions_cannot_request_review() {
        let yaml = LISTINGS;
        let reviewed = yaml.replacen("    set:", "    approval: {when: 'true', purpose: owner, expires_in_seconds: 60}\n    set:", 1);
        assert!(load(&reviewed).err().unwrap().to_string().contains("approval requires shared mode"));
        assert!(load(&yaml.replacen("    set:", "    approval: null\n    set:", 1)).is_err());
    }

    #[test]
    fn broken_links_fail_load() {
        let yaml = LISTINGS;
        let to = yaml.replacen("agent: { to: Agent,", "agent: { to: Agnet,", 1);
        assert!(load(&to).err().unwrap().to_string().contains(r#"Listing.agent: unknown object "Agnet""#));
        let via = yaml.replacen("via: agent_id }", "via: agentid }", 1);
        assert!(load(&via).err().unwrap().to_string().contains("Listing.agent: unknown field Listing.agentid"));
    }

    #[test]
    fn typo_in_purpose_fails_load() {
        let yaml = LISTINGS.replace("Agent.name,", "Agent.nmae,");
        assert!(load(&yaml).err().unwrap().to_string().contains("Agent.nmae"));
    }

    #[test]
    fn action_on_unknown_field_fails_load() {
        let yaml = LISTINGS.replace("set: [price]", "set: [prize]");
        assert!(load(&yaml).err().unwrap().to_string().contains("Listing.prize"));
    }

    #[tokio::test]
    async fn action_edits_reads_and_logs_before_and_after() {
        // A fresh value per run, so the assertion can't pass on a previous run's edit.
        let price = 90_000 + (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() % 9_000) as i64;
        let id = correct_price("listing-maintenance", "2", json!(price), "agent typo").await.unwrap();

        let out = run("listing-maintenance", "SELECT price FROM listing WHERE listing_id = 2", "").await.unwrap();
        assert!(out.contains(&price.to_string()), "{out}");

        let (_, Store::Postgres(pool)) = setup().await else { unreachable!() };
        let (actor, before, after): (String, Json<Value>, Json<Value>) =
            sqlx::query_as("SELECT actor, before, after FROM edits WHERE id = $1").bind(id).fetch_one(&pool).await.unwrap();
        assert_eq!(actor, "test");
        assert!(before.0["price"].is_string(), "{:?}", before.0);
        assert_eq!(after.0["price"], json!(price));
    }

    #[tokio::test]
    async fn rules_reject_bad_values() {
        let err = correct_price("listing-maintenance", "2", json!(-5), "oops").await.err().unwrap().to_string();
        assert!(err.contains("price > 0"), "{err}");
        let err = correct_price("listing-maintenance", "2", json!("cheap"), "oops").await.err().unwrap().to_string();
        assert!(err.starts_with("price:"), "{err}");
    }

    #[tokio::test]
    async fn actions_need_an_allowed_purpose_a_reason_and_a_real_key() {
        let err = correct_price("agent-outreach", "2", json!(100), "x").await.err().unwrap().to_string();
        assert!(err.contains("not permitted"), "{err}");
        let err = correct_price("listing-maintenance", "2", json!(100), " ").await.err().unwrap().to_string();
        assert!(err.contains("reason"), "{err}");
        let err = correct_price("listing-maintenance", "999", json!(100), "x").await.err().unwrap().to_string();
        assert!(err.contains("no Listing"), "{err}");
    }

    #[tokio::test]
    async fn edit_log_is_append_only() {
        let (_, Store::Postgres(pool)) = setup().await else { unreachable!() };
        assert!(sqlx::query("TRUNCATE edits").execute(&pool).await.is_err());
        for sql in ["UPDATE edits SET reason = 'rewritten'", "DELETE FROM edits", "TRUNCATE edits, onto_versions, onto_decisions, onto_batch_edits",
                    "UPDATE onto_batch_edits SET batch_id = 'rewritten'", "DELETE FROM onto_batch_edits", "TRUNCATE onto_batch_edits",
                    "UPDATE onto_versions SET covered = true", "DELETE FROM onto_versions", "TRUNCATE onto_versions, onto_decisions",
                    "UPDATE onto_decisions SET field = 'rewritten'", "DELETE FROM onto_decisions", "TRUNCATE onto_decisions"] {
            let err = sqlx::query(sql).execute(&pool).await.err().unwrap().to_string();
            assert!(err.contains("append-only"), "{sql}: {err}");
        }
    }
}
