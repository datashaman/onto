use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

pub(super) struct Flow {
    pub code: String,
    pub redirect: String,
    pub verifier: String,
}

fn callback(bytes: &[u8], host: &str, state: &str) -> Option<Result<String>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(bytes).ok()?.is_complete() || request.method != Some("GET") {
        return None;
    }
    let mut hosts = request.headers.iter().filter(|h| h.name.eq_ignore_ascii_case("host"));
    if hosts.next()?.value != host.as_bytes() || hosts.next().is_some() {
        return None;
    }
    let path = request.path?.strip_prefix("/?")?;
    let url = Url::parse(&format!("http://{host}/?{path}")).ok()?;
    let mut values = BTreeMap::new();
    for (key, value) in url.query_pairs() {
        if values.insert(key, value).is_some() {
            return None;
        }
    }
    if values.get("state")? != state {
        return None;
    }
    match (values.get("code"), values.get("error")) {
        (Some(code), None) if valid(code) => Some(Ok(code.to_string())),
        (None, Some(_)) => Some(Err("Google consent declined or unavailable".into())),
        _ => None,
    }
}

async fn receive(mut socket: TcpStream, host: &str, state: &str) -> Option<Result<String>> {
    let mut bytes = [0; 16384];
    let mut n = 0;
    while n < bytes.len() {
        let count = socket.read(&mut bytes[n..]).await.ok()?;
        if count == 0 {
            return None;
        }
        n += count;
        if bytes[n.saturating_sub(count + 3)..n]
            .windows(4)
            .any(|b| b == b"\r\n\r\n")
        {
            break;
        }
    }
    let result = callback(&bytes[..n], host, state);
    let status = if result.is_some() { "200 OK" } else { "400 Bad Request" };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\nReturn to the Onto terminal to check sign-in."
    );
    let _ = socket.write_all(response.as_bytes()).await;
    result
}

fn authorization(id: &str, redirect: &str, state: &str, verifier: &str) -> Result<Url> {
    let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))),
    ]);
    Ok(url)
}

pub(super) async fn authorize(id: &str) -> Result<Flow> {
    let open = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    };
    launch(id, open, Duration::from_secs(120)).await
}

async fn launch(id: &str, open: &str, limit: Duration) -> Result<Flow> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let redirect = format!("http://{host}/");
    let state = uuid::Uuid::new_v4().to_string();
    let verifier = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let url = authorization(id, &redirect, &state, &verifier)?;
    let failed = "Cannot open system browser. For headless use set the alias access token";
    let mut child = tokio::process::Command::new(open)
        .arg(url.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| failed)?;
    let mut exited = false;
    timeout(limit, async {
        loop {
            tokio::select! {
                status=child.wait(),if !exited=>{
                    if !status.map_err(|_|failed)?.success(){return Err(failed.into())}
                    exited=true;
                }
                conn=listener.accept()=>{
                    if let Ok(Some(code))=timeout(Duration::from_secs(2),receive(conn?.0,&host,&state)).await{
                        return Ok(Flow{code:code?,redirect,verifier})
                    }
                }
            }
        }
    })
    .await
    .map_err(|_| "Google sign-in timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_closes_after_browser_callback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let script = dir.path().join("browser");
        let mut file = File::options().create_new(true).write(true).mode(0o700).open(&script)?;
        file.write_all(
            br#"#!/usr/bin/env python3
import sys, http.client, urllib.parse as url
params = dict(url.parse_qsl(url.urlsplit(sys.argv[1]).query))
host = url.urlsplit(params["redirect_uri"]).netloc
for state,status in [("wrong",400),(params["state"],200)]:
    c = http.client.HTTPConnection(host, timeout=2)
    c.request("GET","/?code=synthetic&state="+state)
    r = c.getresponse()
    assert r.status == status and b"synthetic" not in r.read()
"#,
        )?;
        drop(file);
        let flow = launch("client", script.to_str().unwrap(), Duration::from_secs(5)).await?;
        assert_eq!(flow.code, "synthetic");
        assert!(
            TcpStream::connect(flow.redirect.trim_start_matches("http://").trim_end_matches('/'))
                .await
                .is_err()
        );
        assert!(
            launch("client", "/usr/bin/false", Duration::from_secs(2))
                .await
                .is_err()
        );
        assert!(
            launch("client", "/usr/bin/true", Duration::from_millis(50))
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("timed out")
        );
        Ok(())
    }

    #[test]
    fn desktop_request_and_callback() -> Result<()> {
        let host = "127.0.0.1:45321";
        let redirect = format!("http://{host}/");
        let url = authorization(
            "client",
            &redirect,
            "random",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        )?;
        let q: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(q["redirect_uri"], redirect);
        assert_eq!(q["scope"], SCOPE);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["code_challenge"], "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let parse = |target: &str, h: &str| {
            callback(
                format!("GET {target} HTTP/1.1\r\nHost: {h}\r\n\r\n").as_bytes(),
                host,
                "random",
            )
        };
        assert_eq!(parse("/?state=random&code=x%2By", host).unwrap()?, "x+y");
        assert!(parse("/?state=random&error=denied", host).unwrap().is_err());
        assert!(parse("/?state=random&code=x", "other").is_none());
        for target in [
            "/?code=x",
            "/?state=no&code=x",
            "/other?state=random&code=x",
            "/?state=random&code=x&error=y",
            "/?state=random&state=random&code=x",
            "/?state=random&code=x&code=x",
        ] {
            assert!(parse(target, host).is_none());
        }
        Ok(())
    }
}
