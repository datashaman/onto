//! A table over Parquet or newline-delimited JSON files that were already listed. DataFusion's own path-based tables look up
//! every file again (an S3 HEAD each, per query); passing the listing's sizes along skips that.

use std::sync::Arc;

use async_trait::async_trait;
use datafusion::{
    arrow::datatypes::SchemaRef,
    catalog::{Session, TableProvider},
    common::{DFSchema, Result},
    datasource::{
        TableType,
        file_format::file_compression_type::FileCompressionType,
        listing::PartitionedFile,
        physical_plan::{FileGroup, parquet::CachedParquetFileReaderFactory, FileScanConfigBuilder, FileSource, JsonSource, ParquetSource},
        source::DataSourceExec,
    },
    execution::object_store::ObjectStoreUrl,
    logical_expr::{Expr, TableProviderFilterPushDown, utils::conjunction},
    physical_plan::ExecutionPlan,
};
use object_store::ObjectMeta;

#[derive(Debug)]
pub struct ListedFiles {
    /// Newline-delimited JSON; otherwise Parquet.
    pub json: bool,
    /// How every file is compressed (JSON only; Parquet compresses inside the file).
    pub compression: FileCompressionType,
    pub store: ObjectStoreUrl,
    pub schema: SchemaRef,
    pub files: Vec<ObjectMeta>,
}

#[async_trait]
impl TableProvider for ListedFiles {
    fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }

    fn table_type(&self) -> TableType {
        TableType::Base
    }

    // Parquet uses filters to skip row groups (Inexact: DataFusion still applies them to rows);
    // JSON has nothing to skip with.
    fn supports_filters_pushdown(&self, filters: &[&Expr]) -> Result<Vec<TableProviderFilterPushDown>> {
        let how = if self.json { TableProviderFilterPushDown::Unsupported } else { TableProviderFilterPushDown::Inexact };
        Ok(vec![how; filters.len()])
    }

    async fn scan(&self, state: &dyn Session, projection: Option<&[usize]>, filters: &[Expr], limit: Option<usize>) -> Result<Arc<dyn ExecutionPlan>> {
        let source: Arc<dyn FileSource> = if self.json {
            Arc::new(JsonSource::new(self.schema.clone()))
        } else {
            // Footers are cached in the shared runtime, as ListingTable does; without this every query refetches them.
            let rt = state.runtime_env();
            let reader = CachedParquetFileReaderFactory::new(rt.object_store(&self.store)?, rt.cache_manager.get_file_metadata_cache());
            let mut parquet = ParquetSource::new(self.schema.clone())
                .with_table_parquet_options(state.table_options().parquet.clone())
                .with_parquet_file_reader_factory(Arc::new(reader));
            if let Some(filter) = conjunction(filters.iter().cloned()) {
                let df_schema = DFSchema::try_from(self.schema.as_ref().clone())?;
                parquet = parquet.with_predicate(state.create_physical_expr(filter, &df_schema)?);
            }
            Arc::new(parquet)
        };
        let files: Vec<PartitionedFile> = self.files.iter().cloned().map(PartitionedFile::from).collect();
        let config = FileScanConfigBuilder::new(self.store.clone(), source)
            .with_file_groups(FileGroup::new(files).split_files(state.config().target_partitions()))
            .with_projection_indices(projection.map(<[usize]>::to_vec))?
            .with_limit(limit)
            .with_file_compression_type(self.compression)
            .build();
        Ok(DataSourceExec::from_data_source(config))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fmt,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use futures::stream::BoxStream;
    use object_store::{
        CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectStore, ObjectStoreExt, PutMultipartOptions, PutOptions,
        PutPayload, PutResult, memory::InMemory, path::Path,
    };

    use crate::{ObjectStoreUrl, new_ctx, register_source};

    /// In-memory S3 that counts HEAD requests (object_store sends a HEAD as get_opts with head set)
    /// and GETs that read bytes.
    #[derive(Debug, Default)]
    struct CountingHeads {
        inner: InMemory,
        heads: AtomicUsize,
        gets: AtomicUsize,
    }

    impl fmt::Display for CountingHeads {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "CountingHeads")
        }
    }

    #[async_trait::async_trait]
    impl ObjectStore for CountingHeads {
        async fn put_opts(&self, p: &Path, payload: PutPayload, o: PutOptions) -> object_store::Result<PutResult> {
            self.inner.put_opts(p, payload, o).await
        }
        async fn put_multipart_opts(&self, p: &Path, o: PutMultipartOptions) -> object_store::Result<Box<dyn MultipartUpload>> {
            self.inner.put_multipart_opts(p, o).await
        }
        async fn get_opts(&self, p: &Path, o: GetOptions) -> object_store::Result<GetResult> {
            let counter = if o.head { &self.heads } else { &self.gets };
            counter.fetch_add(1, Ordering::SeqCst);
            self.inner.get_opts(p, o).await
        }
        fn delete_stream(&self, locations: BoxStream<'static, object_store::Result<Path>>) -> BoxStream<'static, object_store::Result<Path>> {
            self.inner.delete_stream(locations)
        }
        fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<object_store::ObjectMeta>> {
            self.inner.list(prefix)
        }
        async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
            self.inner.list_with_delimiter(prefix).await
        }
        async fn copy_opts(&self, from: &Path, to: &Path, o: CopyOptions) -> object_store::Result<()> {
            self.inner.copy_opts(from, to, o).await
        }
    }

    #[tokio::test]
    async fn action_preserves_key_case_and_validated_text() {
        use crate::{act, connect, get, load, test_database_url};
        let pool = connect(&test_database_url()).await.unwrap();
        let object = format!("Item{}", uuid::Uuid::new_v4().simple());
        let store = std::sync::Arc::new(CountingHeads::default());
        new_ctx().register_object_store(ObjectStoreUrl::parse("s3://onto-action-test").unwrap().as_ref(), store.clone());
        let body = PutPayload::from_static(br#"{"ID":1,"id":2,"label":"A"}
{"ID":2,"id":1,"label":"B"}
"#);
        store.put(&Path::from("rows.json"), body).await.unwrap();
        let yaml = format!(r#"
objects:
  {object}:
    source: s3://onto-action-test/rows.json
    key: ID
    properties: {{ID: {{}}, id: {{}}, label: {{}}}}
purposes:
  test: {{reads: ["*"]}}
actions:
  Rename: {{on: {object}, set: [label], rules: ["id = 2", "label = '1e-7'"], purposes: [test]}}
  Broken: {{on: {object}, set: [label], rules: ["id"], purposes: [test]}}
"#);
        let o = load(&yaml).unwrap();
        let params = serde_json::json!({"label": 1e-7});
        let edit = |action| act(&o, &pool, "test", "test", action, "1", params.as_object().unwrap(), "correction");
        assert!(edit("Broken").await.unwrap_err().to_string().contains("one boolean"));
        let reads = store.gets.load(Ordering::SeqCst);
        let id = edit("Rename").await.unwrap().id;
        assert_eq!(store.gets.load(Ordering::SeqCst) - reads, 1, "both rules reuse the fetched row");
        let edits = pool.history(&object, "1").await.unwrap();
        assert_eq!(edits.iter().find(|e| e["id"] == id).unwrap()["before"]["label"], "A");
        let row = get(&o, &pool, "test", "test", "", &object, "1").await.unwrap();
        assert_eq!(row["label"], "1e-7");
    }

    #[tokio::test]
    async fn listed_folders_are_read_without_a_head_per_file() {
        let store = std::sync::Arc::new(CountingHeads::default());
        for f in ["dt=2026-12-19/part-00000.snappy.parquet", "dt=2026-12-20/20261220_103000_00012_x7k2q_0f3c9a1e"] {
            let body = PutPayload::from(std::fs::read(format!("examples/listings/data/listings/{f}")).unwrap());
            store.put(&Path::from(format!("x/{f}")), body).await.unwrap();
        }
        let ctx = new_ctx();
        ctx.register_object_store(ObjectStoreUrl::parse("s3://onto-head-bucket").unwrap().as_ref(), store.clone());
        register_source(&ctx, "t", "s3://onto-head-bucket/x/", false).await.unwrap();
        // Column types come from the newest file's footer once, then from the cache.
        let gets = store.gets.load(Ordering::SeqCst);
        assert!(gets > 0, "the first registration reads the footer");
        register_source(&new_ctx(), "t", "s3://onto-head-bucket/x/", false).await.unwrap();
        assert_eq!(store.gets.load(Ordering::SeqCst), gets, "the second registration reads nothing");
        let out = ctx.sql("SELECT count(*) AS n, sum(price) AS total FROM t WHERE price > 0").await.unwrap().collect().await.unwrap();
        let out = datafusion::arrow::util::pretty::pretty_format_batches(&out).unwrap().to_string();
        assert!(out.contains("| 3 |"), "all three listings were read: {out}");
        assert_eq!(store.heads.load(Ordering::SeqCst), 0, "no per-file HEAD requests");

        // A single-file source needs one HEAD to learn its size, then reuses it across requests.
        let one = "s3://onto-head-bucket/x/dt=2026-12-19/part-00000.snappy.parquet";
        for _ in 0..3 {
            let ctx = new_ctx();
            register_source(&ctx, "single", one, false).await.unwrap();
            let out = ctx.sql("SELECT count(*) AS n FROM single WHERE price > 0").await.unwrap().collect().await.unwrap();
            assert!(datafusion::arrow::util::pretty::pretty_format_batches(&out).unwrap().to_string().contains("| 2 |"));
        }
        assert_eq!(store.heads.load(Ordering::SeqCst), 1, "one HEAD for three requests");

        // JSON sources the same: one HEAD, then reused.
        let agents = PutPayload::from(std::fs::read("examples/listings/data/agents.json").unwrap());
        store.put(&Path::from("y/agents.json"), agents).await.unwrap();
        for _ in 0..3 {
            let ctx = new_ctx();
            register_source(&ctx, "agents", "s3://onto-head-bucket/y/agents.json", true).await.unwrap();
            let out = ctx.sql("SELECT name FROM agents ORDER BY name").await.unwrap().collect().await.unwrap();
            assert!(datafusion::arrow::util::pretty::pretty_format_batches(&out).unwrap().to_string().contains("Ana Pop"));
        }
        assert_eq!(store.heads.load(Ordering::SeqCst), 2, "one more HEAD for three JSON requests");

        // Control, so a counter that never counts cannot pass the check above: a path-based table HEADs.
        ctx.register_parquet("one", "s3://onto-head-bucket/x/dt=2026-12-19/part-00000.snappy.parquet", Default::default()).await.unwrap();
        ctx.sql("SELECT price FROM one").await.unwrap().collect().await.unwrap();
        assert!(store.heads.load(Ordering::SeqCst) > 2, "the counter sees HEADs from a path-based table");
    }
}
