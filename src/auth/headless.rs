//! Only the operator's environment can name a credential source.
use super::*;

fn read(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err("expected absolute credential path".into());
    }
    // Follow mounted secret symlinks, but check the opened inode on every read.
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !m.is_file() || ![0, unsafe { libc::geteuid() }].contains(&m.uid()) || m.mode() & 0o077 != 0
    {
        return Err("expected private credential file".into());
    }
    let mut data = String::new();
    file.take(65537).read_to_string(&mut data)?;
    if data.is_empty() || data.len() > 65536 {
        return Err("invalid credential length".into());
    }
    Ok(data)
}

type Slot = Arc<Mutex<Option<(String, Access)>>>;
static CACHE: Mutex<BTreeMap<String, Slot>> = Mutex::const_new(BTreeMap::new());

async fn cached(
    base: &str,
    source: &str,
    fetch: impl Future<Output = Result<Access>>,
) -> Result<String> {
    let slot = CACHE
        .lock()
        .await
        .entry(base.to_owned())
        .or_default()
        .clone();
    let mut slot = slot.lock().await;
    let key = temporal::hash(source.as_bytes());
    if let Some((prior, access)) = slot.as_ref()
        && prior == &key
        && access.expires > Instant::now() + Duration::from_secs(60)
    {
        return Ok(access.token.clone());
    }
    *slot = None;
    let access = fetch.await?;
    let token = access.token.clone();
    *slot = Some((key, access));
    Ok(token)
}

async fn command(spec: &str) -> Result<Access> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let argv: Vec<String> = serde_json::from_str(spec)?;
    let exe = argv
        .first()
        .filter(|s| Path::new(s).is_absolute())
        .ok_or(INVALID)?;
    let mut child = tokio::process::Command::new(exe)
        .args(&argv[1..])
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or(INVALID)?
        .take(65537)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > 65536 || !child.wait().await?.success() {
        return Err(INVALID.into());
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Output {
        access_token: String,
        expires_in: u64,
    }
    let Output {
        access_token,
        expires_in,
    } = serde_json::from_slice(&bytes)?;
    if !valid(&access_token) || expires_in == 0 {
        return Err(INVALID.into());
    }
    let expires = Instant::now()
        .checked_add(Duration::from_secs(expires_in))
        .ok_or(INVALID)?;
    Ok(Access {
        token: access_token,
        expires,
    })
}

pub async fn sheets(var: &str) -> Result<Option<String>> {
    let base = format!("{var}_SHEETS_ACCESS_TOKEN");
    let name = format!("{var}_SERVICE_ACCOUNT_FILE");
    let Some(path) = std::env::var_os(&name) else {
        return resolve(&base).await;
    };
    if ["FILE", "COMMAND"]
        .iter()
        .any(|kind| std::env::var_os(format!("{base}_{kind}")).is_some())
    {
        return Err(format!("choose one credential provider for {var}").into());
    }
    let data =
        read(Path::new(&path)).map_err(|_| format!("check {name} path, owner and permissions"))?;
    cached(&name, &data, service::token(&data)).await.map(Some)
}

pub async fn resolve(base: &str) -> Result<Option<String>> {
    let name = format!("{base}_FILE");
    let cmd = format!("{base}_COMMAND");
    if let Some(spec) = std::env::var_os(&cmd) {
        if std::env::var_os(&name).is_some() {
            return Err(format!("set only one of {name} and {cmd}").into());
        }
        let error = format!("check {cmd} executable, exit status and token response");
        let spec = spec.to_str().ok_or_else(|| error.clone())?;
        return cached(base, spec, async {
            tokio::time::timeout(Duration::from_secs(15), command(spec)).await?
        })
        .await
        .map(Some)
        .map_err(|_| error.into());
    }
    if let Some(path) = std::env::var_os(&name) {
        let value = read(Path::new(&path))
            .map_err(|_| format!("check {name} path, owner and permissions (0400 or 0600)"))?;
        return Ok(Some(value.trim_end_matches(['\r', '\n']).to_owned()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reread_private_mount_after_rotation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("token");
        let link = dir.path().join("mount");
        std::os::unix::fs::symlink(&path, &link)?;
        for token in ["first", "second"] {
            let next = dir.path().join("next");
            std::fs::write(&next, token)?;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(next, &path)?;
            assert_eq!(read(&link)?, token);
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        assert!(read(&link).is_err());
        assert!(read(Path::new("token")).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn command_cache_and_rejection() -> Result<()> {
        let spec = |ttl| {
            serde_json::json!([
                "/bin/echo",
                serde_json::json!({"access_token":"synthetic","expires_in":ttl}).to_string()
            ])
            .to_string()
        };
        let fresh = spec(3600);
        let short = spec(1);
        assert_eq!(cached("test", &fresh, command(&fresh)).await?, "synthetic");
        assert_eq!(
            cached("test", &fresh, command("invalid")).await?,
            "synthetic"
        );
        cached("test", &short, command(&short)).await?;
        assert!(cached("test", &short, command("invalid")).await.is_err());
        for bad in [
            r#"["echo","secret"]"#,
            r#"["/bin/false"]"#,
            r#"["/bin/echo","secret"]"#,
            &spec(0),
        ] {
            assert!(command(bad).await.is_err());
        }
        Ok(())
    }
}
