//! A single conditional PUT publishes data and its freshness token together.
use super::*;
use object_store::{
    Attribute, GetOptions, ObjectStore, PutMode, PutOptions, UpdateVersion, aws::AmazonS3Builder,
    path::Path as Key,
};

pub(super) struct Upload {
    store: Arc<dyn ObjectStore>,
    key: Key,
    mode: PutMode,
}

pub(super) fn location(target: &str) -> Result<(&str, &str)> {
    let (bucket, key) = target
        .strip_prefix("s3://")
        .and_then(|s| s.split_once('/'))
        .ok_or("invalid S3 target")?;
    if !(3..=63).contains(&bucket.len())
        || !bucket.split('.').all(|p| {
            !p.is_empty()
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        || !key
            .strip_suffix(".parquet")
            .is_some_and(|s| s.split('/').all(plain))
        || key.len() > 1024
    {
        return Err("expected s3://bucket/path/name.parquet without credentials or options".into());
    }
    Ok((bucket, key))
}

pub(super) async fn prepare(name: &str, target: &str) -> Result<(Upload, Option<String>)> {
    let (bucket, key) = location(target)?;
    let mut builder = AmazonS3Builder::new().with_bucket_name(bucket);
    for setting in [
        "ACCESS_KEY_ID",
        "SECRET_ACCESS_KEY",
        "SESSION_TOKEN",
        "REGION",
        "ENDPOINT",
        "ALLOW_HTTP",
    ] {
        let var = format!("ONTO_BUILD_AWS_{setting}");
        if let Ok(v) = std::env::var(&var)
            && !v.is_empty()
        {
            builder = builder.with_config(format!("aws_{}", setting.to_lowercase()).parse()?, v);
        } else if matches!(setting, "ACCESS_KEY_ID" | "SECRET_ACCESS_KEY" | "REGION") {
            return Err(format!("set {var} for S3 publication").into());
        }
    }
    let store = Arc::new(
        builder
            .build()
            .map_err(|_| "invalid S3 writer configuration")?,
    );
    inspect(store, key.into(), name).await
}

async fn inspect(
    store: Arc<dyn ObjectStore>,
    key: Key,
    name: &str,
) -> Result<(Upload, Option<String>)> {
    let (mode, saved) = match store
        .get_opts(
            &key,
            GetOptions {
                head: true,
                ..Default::default()
            },
        )
        .await
    {
        Err(object_store::Error::NotFound { .. }) => (PutMode::Create, None),
        Err(_) => return Err("cannot inspect S3 build target".into()),
        Ok(existing) => {
            let metadata = |key: &'static str| {
                existing
                    .attributes
                    .get(&Attribute::Metadata(key.into()))
                    .map(|v| v.as_ref())
            };
            if metadata("onto-object") != Some(name) || existing.meta.e_tag.is_none() {
                return Err("refusing to replace unrelated or unversioned S3 object".into());
            }
            let saved = metadata("onto-inputs").map(str::to_owned);
            (
                PutMode::Update(UpdateVersion {
                    e_tag: existing.meta.e_tag,
                    version: existing.meta.version,
                }),
                saved,
            )
        }
    };
    Ok((Upload { store, key, mode }, saved))
}

impl Upload {
    pub(super) async fn publish(self, name: &str, file: &Path, stamp: Option<&str>) -> Result<()> {
        // Bound memory for the conditional single-request upload.
        if file.metadata()?.len() > 512 * 1024 * 1024 {
            return Err("S3 build exceeds 512 MiB".into());
        }
        let mut opts = PutOptions {
            mode: self.mode,
            ..Default::default()
        };
        opts.attributes.insert(
            Attribute::Metadata("onto-object".into()),
            name.to_owned().into(),
        );
        if let Some(sig) = stamp {
            opts.attributes.insert(
                Attribute::Metadata("onto-inputs".into()),
                sig.to_owned().into(),
            );
        }
        self.store
            .put_opts(&self.key, fs::read(file)?.into(), opts)
            .await
            .map_err(|_| "S3 publication failed or target changed")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::{ObjectStoreExt, memory::InMemory};
    #[tokio::test]
    async fn conditional_publication() -> Result<()> {
        let store = Arc::new(InMemory::new());
        let key = Key::from("output.parquet");
        let prepare = || inspect(store.clone(), key.clone(), "Result");
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(b"first")?;
        let (a, _) = prepare().await?;
        let (b, _) = prepare().await?;
        a.publish("Result", tmp.path(), Some("original")).await?;
        assert!(b.publish("Result", tmp.path(), None).await.is_err());
        assert!(inspect(store.clone(), key.clone(), "Other").await.is_err());
        let (c, saved) = prepare().await?;
        assert_eq!(saved.as_deref(), Some("original"));
        let (d, _) = prepare().await?;
        tmp.write_all(b" updated")?;
        c.publish("Result", tmp.path(), None).await?;
        assert!(d.publish("Result", tmp.path(), None).await.is_err());
        assert_eq!(
            store.get(&key).await?.bytes().await?.as_ref(),
            b"first updated"
        );
        assert!(prepare().await?.1.is_none());
        Ok(())
    }
}
