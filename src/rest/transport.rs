use super::*;
use reqwest::{Client, StatusCode, Url, header};
use std::{net::IpAddr, time::SystemTime};

const INVALID: &str = "expected a public HTTPS endpoint with a fixed path and no credentials, query or fragment";

pub(super) fn endpoint(s: &str) -> Result<Url> {
    let raw = s.strip_prefix("https://").ok_or(INVALID)?;
    let (authority, path) = raw.split_once('/').unwrap_or((raw, ""));
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if !host.contains('.')
        || host.split('.').any(|p| {
            p.is_empty()
                || p.starts_with('-')
                || p.ends_with('-')
                || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || !path.bytes().all(|c| c.is_ascii_alphanumeric() || b"/-._~".contains(&c))
        || path.contains("//")
        || path.split('/').any(|v| matches!(v, "." | ".."))
    {
        return Err(INVALID.into());
    }
    let url = Url::parse(s).map_err(|_| INVALID)?;
    if !url.domain().is_some_and(|d| d.eq_ignore_ascii_case(host)) {
        return Err(INVALID.into());
    }
    Ok(url)
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !matches!(
            v.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
                | [168, 63, 129, 16]
        ),
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && !(0x3fff == a && b < 0x1000)
        }
    }
}

fn check_addresses(addrs: &[std::net::SocketAddr]) -> Result<()> {
    if addrs.is_empty() || !addrs.iter().all(|a| public(a.ip())) {
        return Err("HTTP destination is not public".into());
    }
    Ok(())
}

pub(super) struct Endpoint {
    pub(super) url: Url,
    auth: Option<(header::HeaderName, header::HeaderValue)>,
    pub identity: String,
}

impl Endpoint {
    pub async fn load(alias: &str, auth: &str) -> Result<Self> {
        let url = endpoint(&std::env::var(format!("{alias}_HTTP_URL")).map_err(|_| format!("set {alias}_HTTP_URL"))?)?;
        let auth = match auth {
            "none" => None,
            mode => {
                let (name, suffix, prefix) = match mode {
                    "bearer" => (header::AUTHORIZATION, "ACCESS_TOKEN", "Bearer "),
                    "api_key" => (header::HeaderName::from_static("x-api-key"), "API_KEY", ""),
                    _ => return Err("invalid HTTP auth".into()),
                };
                let var = format!("{alias}_{suffix}");
                let secret = match std::env::var(&var) {
                    Ok(value) => Some(value),
                    Err(std::env::VarError::NotPresent) => {
                        auth::headless::resolve(&format!("{alias}_HTTP_{suffix}")).await?
                    }
                    Err(_) => None,
                }
                    .filter(|v| !v.trim().is_empty() && !v.chars().any(char::is_control))
                    .ok_or_else(|| format!("check {var}"))?;
                let mut value = header::HeaderValue::from_str(&format!("{prefix}{secret}"))
                    .map_err(|_| "invalid HTTP credential")?;
                value.set_sensitive(true);
                Some((name, value))
            }
        };
        let identity = format!(
            "{}:{}",
            url,
            temporal::hash(auth.as_ref().map_or(&[], |(_, v)| v.as_bytes()))
        );
        Ok(Self { url, auth, identity })
    }

    async fn client(&self) -> Result<Client> {
        let host = self.url.domain().ok_or(INVALID)?;
        let builder = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        #[cfg(test)]
        if host == "fixture.onto.test"
            && let Ok(port) = std::env::var("ONTO_TEST_TLS_PORT")
        {
            let cert = reqwest::Certificate::from_pem(&std::fs::read(std::env::var("ONTO_TEST_CA")?)?)?;
            return Ok(builder
                .tls_certs_only([cert])
                .resolve(host, format!("127.0.0.1:{port}").parse()?)
                .build()?);
        }
        // Pin the complete checked answer, retaining the original name for TLS.
        let addrs: Vec<_> = tokio::net::lookup_host((host, 443))
            .await
            .map_err(|_| "HTTP name resolution failed")?
            .collect();
        check_addresses(&addrs)?;
        builder
            .resolve_to_addrs(host, &addrs)
            .build()
            .map_err(|_| "cannot initialize HTTPS client".into())
    }

    fn next_value(&self, link: &str, param: &str) -> Result<String> {
        let (path, query) = link.split_once('?').ok_or("invalid continuation link")?;
        if link.contains('#')
            || link.chars().any(|c| c.is_control() || c.is_whitespace())
            || query.contains('&')
            || query.as_bytes().iter().enumerate().any(|(i, c)| {
                *c == b'%'
                    && !query
                        .as_bytes()
                        .get(i + 1..i + 3)
                        .is_some_and(|x| x.iter().all(u8::is_ascii_hexdigit))
            })
        {
            return Err("invalid continuation link".into());
        }
        if !path.is_empty()
            && path != self.url.path()
            && path != self.url.path().rsplit('/').next().unwrap_or("")
            && endpoint(path).ok().as_ref() != Some(&self.url)
        {
            return Err("continuation changed endpoint".into());
        }
        let url = self.url.join(link).map_err(|_| "invalid continuation link")?;
        let (name, value) = url.query_pairs().next().ok_or("missing continuation parameter")?;
        if name != param || value.is_empty() || value.contains('\u{fffd}') || value.chars().any(char::is_control) {
            return Err("invalid continuation parameter".into());
        }
        Ok(value.into_owned())
    }

    async fn page(&self, url: Url, budget: &mut Budget, state: &mut State) -> Result<Value> {
        if budget.requests >= 10 {
            return Err("HTTP request limit exceeded".into());
        }
        budget.requests += 1;
        let mut req = self
            .client()
            .await?
            .get(url)
            .header(header::ACCEPT, "application/json")
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some((name, value)) = &self.auth {
            req = req.header(name, value);
        }
        let mut res = req
            .send()
            .await
            .map_err(|_| "HTTP request failed, check connectivity and TLS")?;
        match res.status() {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(format!("HTTP {}, check credential and read scope", res.status().as_u16()).into());
            }
            StatusCode::TOO_MANY_REQUESTS => {
                let delay = res
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| {
                        v.parse::<u64>().ok().or_else(|| {
                            httpdate::parse_http_date(v).ok().map(|d| {
                                d.duration_since(SystemTime::now())
                                    .unwrap_or_default()
                                    .as_secs_f64()
                                    .ceil() as u64
                            })
                        })
                    })
                    .unwrap_or(60);
                state.wait = Some((Instant::now(), delay));
                return Err(format!("HTTP 429, retry in {delay} seconds").into());
            }
            status => return Err(format!("HTTP {} from provider", status.as_u16()).into()),
        }
        let h = res.headers();
        let mime = h
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !(mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json")))
            || h.get_all(header::CONTENT_ENCODING).iter().any(|v| v != "identity")
            || h.get_all(header::LINK)
                .iter()
                .any(|v| v.to_str().map_or(true, |s| s.to_ascii_lowercase().contains("next")))
        {
            return Err("expected identity-encoded JSON without a Link continuation".into());
        }
        if res
            .content_length()
            .is_some_and(|n| n > (16 << 20) - budget.bytes as u64)
        {
            return Err("HTTP byte limit exceeded".into());
        }
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| "incomplete HTTP body")? {
            budget.bytes += chunk.len();
            if budget.bytes > 16 << 20 {
                return Err("HTTP byte limit exceeded".into());
            }
            serve::limits::reserve(chunk.len() * 12)?;
            bytes.extend_from_slice(&chunk);
        }
        let serve::Unique(v) = serde_json::from_slice(&bytes).map_err(|_| "expected UTF-8 JSON with unique keys")?;
        Ok(v)
    }

    pub async fn fetch(&self, c: &Config, budget: &mut Budget, state: &mut State) -> Result<Vec<Value>> {
        let mut records = vec![];
        let mut cursors = HashSet::new();
        let mut pages = HashSet::new();
        let mut url = self.url.clone();
        loop {
            if let Some(o) = &c.offset {
                url = self.url.clone();
                url.query_pairs_mut()
                    .append_pair(&o.param, &records.len().to_string())
                    .append_pair(&o.limit, &o.size.to_string());
            }
            let mut doc = self.page(url.clone(), budget, state).await?;
            let rows = match &c.items {
                Some(k) => doc.get_mut(k).ok_or("missing HTTP collection")?,
                None => &mut doc,
            };
            let Value::Array(page) = rows.take() else {
                return Err("expected a JSON array".into());
            };
            let n = page.len();
            budget.rows += n;
            if budget.rows > 10000 {
                return Err("HTTP record limit exceeded".into());
            }
            if !page.iter().all(Value::is_object) {
                return Err("expected object records".into());
            }
            if !pages.insert(temporal::hash(&serde_json::to_vec(&page)?)) {
                return Err("repeated HTTP page".into());
            }
            records.extend(page);
            if let Some(o) = &c.offset {
                if n > o.size {
                    return Err("oversized offset page".into());
                }
                if n < o.size {
                    break;
                }
                continue;
            }
            let (field, param) = if let Some(p) = &c.cursor {
                (&p.next, &p.param)
            } else if let Some(p) = &c.next {
                (&p.field, &p.param)
            } else {
                break;
            };
            let cursor = match doc.get(field) {
                Some(Value::Null) => break,
                Some(Value::String(s)) if !s.is_empty() && s.len() <= 8192 => {
                    if c.next.is_some() {
                        self.next_value(s, param)?
                    } else {
                        s.clone()
                    }
                }
                _ => return Err("missing or invalid continuation".into()),
            };
            if !cursors.insert(cursor.clone()) {
                return Err("repeated HTTP continuation".into());
            }
            url = self.url.clone();
            url.query_pairs_mut().append_pair(param, &cursor);
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destinations_and_continuations() {
        for s in [
            "http://example.org",
            "https://127.0.0.1",
            "https://[::1]",
            "https://127.1",
            "https://a.test:80",
            "https://a.test/../b",
            "https://a.test/%2e",
            "https://u@a.test",
            "https://a.test?key=x",
            "https://a.test/#x",
        ] {
            assert!(endpoint(s).is_err(), "{s}");
        }
        for s in [
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "100.64.1.2",
            "10.0.0.1",
            "::1",
            "::ffff:8.8.8.8",
            "fc00::1",
            "2001:db8::1",
            "fe80::1",
        ] {
            assert!(!public(s.parse().unwrap()), "{s}");
        }
        assert!(public("8.8.8.8".parse().unwrap()));
        assert!(public("2606:4700:4700::1111".parse().unwrap()));
        let external = "8.8.8.8:443".parse().unwrap();
        let internal = "127.0.0.1:443".parse().unwrap();
        assert!(check_addresses(&[external]).is_ok());
        for answer in [&[external, internal][..], &[internal], &[]] {
            assert!(check_addresses(answer).is_err());
        }
        let e = Endpoint {
            url: endpoint("https://api.example.org/orders").unwrap(),
            auth: None,
            identity: String::new(),
        };
        for s in [
            "?x=v",
            "?p=1&p=2",
            "?p=%FF",
            "//other.test/orders?p=x",
            "https://a.test/orders?p=x",
            "/else?p=x",
            "?p=x#frag",
            "/a/../orders?p=x",
        ] {
            assert!(e.next_value(s, "p").is_err(), "{s}");
        }
        assert_eq!(e.next_value("/orders?p=a%2Bb%2Fc", "p").unwrap(), "a+b/c");
    }
}
