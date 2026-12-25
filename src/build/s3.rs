//! Publish data and freshness metadata together with a conditional PUT or multipart completion.
use super::*;
use object_store::{
    Attribute, GetOptions, ObjectStore, PutMode, PutOptions, UpdateVersion, aws::AmazonS3Builder,
    path::Path as Key,
};
use object_store::{
    ClientOptions, HeaderMap, PutMultipartOptions, aws::AmazonS3, multipart::MultipartStore,
};
use std::io::Read;

const PART: u64 = 8 * 1024 * 1024;

pub(super) struct Upload<S = AmazonS3> {
    store: Arc<S>,
    builder: Box<AmazonS3Builder>,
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
            .clone()
            .build()
            .map_err(|_| "invalid S3 writer configuration")?,
    );
    inspect(store, key.into(), name, builder).await
}

async fn inspect<S: ObjectStore>(
    store: Arc<S>,
    key: Key,
    name: &str,
    builder: AmazonS3Builder,
) -> Result<(Upload<S>, Option<String>)> {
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
    Ok((
        Upload {
            store,
            key,
            mode,
            builder: Box::new(builder),
        },
        saved,
    ))
}

impl<S: ObjectStore + MultipartStore> Upload<S> {
    pub(super) async fn download(&self, file: &mut File) -> Result<bool> {
        let PutMode::Update(version) = &self.mode else {
            return Ok(false);
        };
        let mut stream = self
            .store
            .get_opts(
                &self.key,
                GetOptions {
                    if_match: version.e_tag.clone(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| "cannot read previous S3 build or target changed")?
            .into_stream();
        while let Some(bytes) = stream
            .try_next()
            .await
            .map_err(|_| "cannot download previous S3 build")?
        {
            file.write_all(&bytes)?;
        }
        Ok(true)
    }

    pub(super) async fn publish(self, name: &str, file: &Path, stamp: Option<&str>) -> Result<()> {
        let len = file.metadata()?.len();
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
        if len <= PART {
            self.store
                .put_opts(&self.key, fs::read(file)?.into(), opts)
                .await
                .map_err(|_| "S3 publication failed or target changed")?;
            return Ok(());
        }
        // Only CompleteMultipartUpload may replace the object. Sign the condition
        // on that request alone, never on part uploads or aborts.
        let mut headers = HeaderMap::new();
        match opts.mode {
            PutMode::Create => headers.insert("if-none-match", "*".parse()?),
            PutMode::Update(version) => {
                headers.insert("if-match", version.e_tag.ok_or("missing S3 ETag")?.parse()?)
            }
            _ => return Err("missing S3 write condition".into()),
        };
        let allow_http = self
            .builder
            .get_config_value(&"aws_allow_http".parse()?)
            .is_some_and(|s| s == "true");
        let finish = self
            .builder
            .with_client_options(
                ClientOptions::default()
                    .with_allow_http(allow_http)
                    .with_default_headers(headers),
            )
            .build()
            .map_err(|_| "invalid S3 writer configuration")?;
        let size = part_size(len)?;
        let mut input = File::open(file)?;
        let id = self
            .store
            .create_multipart_opts(
                &self.key,
                PutMultipartOptions {
                    attributes: opts.attributes,
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| "cannot initiate S3 upload")?;
        let result: Result<()> = async {
            let mut remaining = len;
            let mut parts = vec![];
            while remaining > 0 {
                let n = remaining.min(size);
                let mut buf = vec![0; n as usize];
                input.read_exact(&mut buf)?;
                parts.push(
                    self.store
                        .put_part(&self.key, &id, parts.len(), buf.into())
                        .await?,
                );
                remaining -= n;
            }
            finish.complete_multipart(&self.key, &id, parts).await?;
            Ok(())
        }
        .await;
        if result.is_err() {
            if self.store.abort_multipart(&self.key, &id).await.is_err() {
                return Err(
                    "S3 upload failed and cleanup could not be confirmed, check incomplete uploads"
                        .into(),
                );
            }
            return Err("S3 multipart publication failed or target changed".into());
        }
        Ok(())
    }
}

fn part_size(len: u64) -> Result<u64> {
    // S3 accepts at most 10,000 parts, each at most 5 GiB.
    let size = PART.max(len.div_ceil(10_000));
    if size > 5 * 1024 * 1024 * 1024 {
        return Err("object exceeds S3 multipart capacity".into());
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::{ObjectStoreExt, memory::InMemory};
    #[test]
    fn scale_only_for_the_part_count_limit() {
        assert_eq!(part_size(513 * 1024 * 1024).unwrap(), PART);
        assert_eq!(part_size(PART * 10_000 + 1).unwrap(), PART + 1);
        assert!(part_size(5 * 1024 * 1024 * 1024 * 10_000 + 1).is_err());
    }

    #[tokio::test]
    async fn conditional_publication() -> Result<()> {
        let store = Arc::new(InMemory::new());
        let key = Key::from("output.parquet");
        let prepare = || inspect(store.clone(), key.clone(), "Result", AmazonS3Builder::new());
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(b"first")?;
        let (a, _) = prepare().await?;
        let (b, _) = prepare().await?;
        a.publish("Result", tmp.path(), Some("original")).await?;
        assert!(b.publish("Result", tmp.path(), None).await.is_err());
        assert!(
            inspect(store.clone(), key.clone(), "Other", AmazonS3Builder::new())
                .await
                .is_err()
        );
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
