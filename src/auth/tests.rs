use super::*;
use keyring::mock::MockCredential;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn fixture() -> Result<(tempfile::TempDir, Vault)> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_owned();
    fs::create_dir_all(home.join(".config/onto"))?;
    let mut f = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(home.join(".config/onto/google-client.json"))?;
    f.write_all(br#"{"installed":{"client_id":"client","client_secret":"private","token_uri":"http://invalid"}}"#)?;
    let entry = Arc::new(Entry::new_with_credential(Box::<MockCredential>::default()));
    Ok((dir, Vault { home, entry }))
}

#[test]
fn desktop_file_is_private_and_unambiguous() -> Result<()> {
    let (dir, v) = fixture()?;
    let file = dir.path().join(".config/onto/google-client.json");
    assert_eq!(v.client()?.id, "client");
    let link = dir.path().join("link");
    symlink(&file, &link)?;
    assert!(desktop(&link).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    assert!(v.client().is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    for s in [
        r#"{"web":{}}"#,
        r#"{"type":"service_account"}"#,
        r#"{"installed":{"client_id":"x"}}"#,
        r#"{"installed":{"client_id":"x","client_secret":"private","client_id":"y"}}"#,
    ] {
        fs::write(&file, s)?;
        assert_eq!(v.client().err().unwrap().to_string(), CLIENT);
    }
    Ok(())
}

fn grant() -> Grant {
    Grant {
        client: "client".into(),
        generation: "first".into(),
        refresh: "refresh".into(),
    }
}

#[test]
fn failed_save_and_late_refresh_preserve_current_login() -> Result<()> {
    let (_dir, v) = fixture()?;
    let first = grant();
    let other = Grant {
        generation: "second".into(),
        ..grant()
    };
    v.update(None, Some(&first))?;
    let mock = v.entry.get_credential().downcast_ref::<MockCredential>().unwrap();
    mock.set_error(keyring::Error::NoStorageAccess("locked".into()));
    assert!(v.update(None, Some(&other)).is_err());
    assert!(v.read()?.as_ref() == Some(&first));
    v.update(None, Some(&other))?;
    assert!(v.update(Some(&first), Some(&first)).is_err());
    v.update(None, None)?;
    v.update(None, None)?;
    assert!(v.update(Some(&other), Some(&first)).is_err());
    assert!(v.read()?.is_none());
    Ok(())
}

// A one-use token endpoint. Production callers always use Google's fixed URL.
pub(super) async fn provider(status: u16, body: Value) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/token", listener.local_addr()?);
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        drop(listener);
        let mut data = Vec::new();
        loop {
            let mut buf = [0; 1024];
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            data.extend_from_slice(&buf[..n]);
            let request = String::from_utf8_lossy(&data);
            if let Some((head, form)) = request.split_once("\r\n\r\n") {
                let size: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if form.len() < size {
                    continue;
                }
                assert!(head.starts_with("POST /token ") && !head.contains("private"));
                if form.contains("assertion=") {
                    assert!(form.starts_with("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion="));
                    assert!(!form.contains("client_secret"));
                } else {
                    assert!(form.contains("client_secret=private"));
                }
                break;
            }
        }
        let body = body.to_string();
        socket
            .write_all(
                format!(
                    "HTTP/1.1 {status} response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    Ok(url)
}

fn reply() -> Value {
    json!({"access_token":"access","token_type":"Bearer","scope":SCOPE,"expires_in":3600})
}

#[tokio::test]
async fn login_requires_complete_read_only_grant() -> Result<()> {
    let (_dir, v) = fixture()?;
    let client = v.client()?;
    let params = [("grant_type", "authorization_code"), ("code", "synthetic")];
    let mut response = reply();
    assert!(
        client
            .exchange(&provider(200, response.clone()).await?, &params)
            .await
            .is_err()
    );
    response["refresh_token"] = json!("refresh");
    assert!(
        client
            .exchange(&provider(200, response.clone()).await?, &params)
            .await?
            .is_some()
    );
    response["scope"] = json!("other");
    assert!(client.exchange(&provider(200, response).await?, &params).await.is_err());
    Ok(())
}

#[tokio::test]
async fn refresh_cache_rotation_and_logout() -> Result<()> {
    let (_dir, v) = fixture()?;
    v.update(None, Some(&grant()))?;
    let session = Mutex::new(Session::default());
    let endpoint = provider(200, reply()).await?;
    let get = async || session.lock().await.token(v.clone(), &endpoint, None).await;
    let (a, b) = tokio::join!(get(), get());
    assert_eq!(a?, "access");
    assert_eq!(b?, "access");
    assert!(v.read()? == Some(grant()));
    let mut rotated = reply();
    rotated["refresh_token"] = json!("rotated");
    rotated["access_token"] = json!("next");
    let mut s = session.lock().await;
    assert_eq!(
        s.token(v.clone(), &provider(200, rotated).await?, Some("access"))
            .await?,
        "next"
    );
    assert_eq!(v.read()?.unwrap().refresh, "rotated");
    s.access.as_mut().unwrap().expires = Instant::now();
    assert!(
        s.token(v.clone(), &provider(503, json!({"error":"private"})).await?, None)
            .await
            .is_err()
    );
    assert_eq!(v.read()?.unwrap().refresh, "rotated");
    s.token(v.clone(), &provider(200, reply()).await?, None).await?;
    v.update(None, None)?;
    assert!(s.token(v.clone(), &endpoint, None).await.is_err());
    v.update(
        None,
        Some(&Grant {
            generation: "second".into(),
            ..grant()
        }),
    )?;
    assert_eq!(
        s.token(v.clone(), &endpoint, None).await.unwrap_err().to_string(),
        CHANGED
    );
    let bad = provider(400, json!({"error":"invalid_grant"})).await?;
    assert_eq!(
        Session::default()
            .token(v.clone(), &bad, None)
            .await
            .unwrap_err()
            .to_string(),
        LOGIN
    );
    assert!(v.read()?.unwrap().refresh.is_empty());
    Ok(())
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires an unlocked desktop keyring")]
fn native_round_trip() -> Result<()> {
    #[cfg(target_os = "macos")]
    unattended()?;
    let dir = tempfile::tempdir()?;
    let service = format!("org.datashaman.onto.test.{}", uuid::Uuid::new_v4());
    let open = || -> Result<Vault> {
        Ok(Vault {
            home: dir.path().into(),
            entry: Arc::new(Entry::new(&service, "synthetic")?),
        })
    };
    let vault = open()?;
    assert!(vault.read()?.is_none());
    vault.update(None, Some(&grant()))?;
    let saved = open()?.read();
    vault.update(None, None)?;
    assert!(saved? == Some(grant()));
    assert!(open()?.read()?.is_none());
    Ok(())
}
