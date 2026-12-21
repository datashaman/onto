//! Single-instance HTTP MCP behind a trusted HTTPS reverse proxy.
use super::*;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request as HttpRequest, Response, StatusCode as Status,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use security::{Assignment, Scope};
use std::{
    convert::Infallible,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    task::JoinSet,
};
use uuid::Uuid;

// serde_json::Value normally keeps the last occurrence of a duplicate key.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
                let mut map = Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if map.contains_key(&k) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    map.insert(k, a.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(map)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
                let mut items = vec![];
                while let Some(Unique(v)) = a.next_element()? {
                    items.push(v);
                }
                Ok(Unique(Value::Array(items)))
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        d.deserialize_any(JsonVisitor)
    }
}

type Reply = Response<Full<Bytes>>;
fn reply(code: Status, data: Value) -> Reply {
    let bytes = if data.is_null() { Bytes::new() } else { Bytes::from(data.to_string()) };
    Response::builder()
        .status(code)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(Full::new(bytes))
        .unwrap()
}

pub async fn validate_source(o: &Ontology, name: &str, ob: &Object) -> Result<DataFrame> {
    let mut columns = vec![(ob.tenant_key.as_deref().ok_or("missing tenant key")?, "")];
    for purpose in o.purposes.values() {
        if let Some(filters) = purpose.filters.get(name) {
            columns.extend(filters.keys().map(|k| (k.as_str(), "")));
        }
    }
    let ctx = new_ctx();
    ob.register(&ctx, true, &columns).await?;
    let df = ctx.table("src").await?;
    let rules = new_ctx();
    rules.register_table("proposed", df.clone().into_view())?;
    for action in o.actions.values().filter(|a| a.on == name) {
        if action.execute.is_some() {
            let ty = |name: &str| df.schema().field_with_unqualified_name(name).map(|f|f.data_type());
            if !ty(&ob.key)?.is_string() || !ty("currency")?.is_string()
                || !ty("amount")?.is_signed_integer() || !ty("refunded")?.is_signed_integer() {
                return Err("invalid sandbox charge schema".into());
            }
        }
        if let Some(policy) = &action.approval {
            approvals::plan_condition(&rules, &policy.when).await?;
        }
        for rule in &action.rules {
            plan_rule(&rules, rule).await?;
        }
    }
    Ok(df)
}

struct Service {
    ontology: Arc<Ontology>,
    db: sqlx::PgPool,
    client: reqwest::Client,
    client_id: String,
    secret: String,
    revision: String,
    generation: String,
    stripe: Option<Arc<refunds::Stripe>>,
    sessions: Mutex<BTreeMap<String, (Assignment, Instant)>>,
}

impl Service {
    async fn load_revision() -> Result<Self> {
        let config = std::fs::read_to_string("ontology.yaml")?;
        let o = load(&config)?;
        o.security.as_ref().ok_or("serve requires security")?;
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5));
        if let Some(file) = std::env::var_os("ONTO_OAUTH_CA") {
            builder = builder.tls_certs_only(reqwest::Certificate::from_pem_bundle(&std::fs::read(file)?)?);
        }
        let client_id = std::env::var("ONTO_OAUTH_CLIENT_ID")?;
        let secret = std::env::var("ONTO_OAUTH_CLIENT_SECRET")?;
        if client_id.trim().is_empty() || secret.trim().is_empty() {
            return Err("missing introspection credentials".into());
        }
        build_objects(&o, None, &mut BTreeMap::new()).await?;
        let client = builder.build()?;
        let revision = Uuid::new_v4().to_string();
        let stripe = o.actions.values().any(|a|a.execute.is_some()).then(refunds::Stripe::load).transpose()?.map(Arc::new);
        let (db, generation) = security::database(&config, &revision).await?;
        Ok(Self {
            ontology: Arc::new(o),
            db,
            generation,
            stripe,
            client,
            client_id,
            secret,
            revision,
            sessions: Mutex::new(BTreeMap::new()),
        })
    }

    async fn authenticate(&self, req: &HttpRequest<Incoming>) -> std::result::Result<(Assignment, bool), Status> {
        let sec = self.ontology.security.as_ref().unwrap();
        let headers = req.headers();
        if headers.get_all("authorization").iter().count() != 1 {
            return Err(Status::UNAUTHORIZED);
        }
        let token = headers["authorization"]
            .to_str()
            .ok()
            .and_then(|s| s.split_once(' '))
            .filter(|(kind, t)| kind.eq_ignore_ascii_case("bearer") && !t.is_empty() && !t.contains(char::is_whitespace))
            .ok_or(Status::UNAUTHORIZED)?
            .1;
        let response = self
            .client
            .post(&sec.introspection_endpoint)
            .basic_auth(&self.client_id, Some(&self.secret))
            .form(&[("token", token)])
            .send()
            .await
            .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
        if response.status() != Status::OK {
            return Err(Status::SERVICE_UNAVAILABLE);
        }
        let claims: Value = response.json().await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
        let audience = &claims["aud"];
        if claims["active"] != true
            || claims["iss"] != sec.issuer
            || !(audience == &sec.resource || audience.as_array().is_some_and(|a| a.iter().any(|v| v == &sec.resource)))
            || claims["exp"].as_i64().is_none_or(|t| t <= chrono::Utc::now().timestamp())
            || claims["nbf"].as_i64().is_some_and(|t| t > chrono::Utc::now().timestamp())
            || claims["sub"].as_str().is_none_or(str::is_empty)
            || claims["client_id"].as_str().is_none_or(str::is_empty)
        {
            return Err(Status::UNAUTHORIZED);
        }
        let scopes = claims["scope"].as_str().ok_or(Status::FORBIDDEN)?;
        if !scopes.split_ascii_whitespace().any(|part| part == "onto:use") {
            return Err(Status::FORBIDDEN);
        }
        sec.assignments
            .iter()
            .find(|a| claims["sub"] == a.subject && claims["client_id"] == a.client_id)
            .cloned()
            .map(|identity| (identity, scopes.split_ascii_whitespace().any(|s| s == "onto:review")))
            .ok_or(Status::FORBIDDEN)
    }

    async fn handle(&self, req: HttpRequest<Incoming>) -> Reply {
        let sec = self.ontology.security.as_ref().unwrap();
        let path = req.uri().path();
        if req.method() == "GET"
            && matches!(path, "/.well-known/oauth-protected-resource/mcp" | "/.well-known/oauth-protected-resource")
        {
            return reply(
                Status::OK,
                json!({"resource":sec.resource,"authorization_servers":[sec.issuer],"scopes_supported":["onto:use"]}),
            );
        }
        let reviewing = path == "/approvals";
        if !reviewing && path != "/mcp" {
            return reply(Status::NOT_FOUND, Value::Null);
        }
        let mut context = json!({"request_id":Uuid::new_v4().to_string(),"revision":self.revision});
        let mut operation = String::from("authentication");
        let mut recorded = false;
        let mut tool_error = false;
        let result: std::result::Result<Reply, Status> = async {
            let (identity, review_scope) = self.authenticate(&req).await?;
            context["issuer"] = json!(sec.issuer);
            context["dataset"] = json!(sec.dataset);
            context.as_object_mut().unwrap().extend(json!(identity).as_object().unwrap().clone());
            let h = req.headers();
            let origin = sec.resource.trim_end_matches("/mcp");
            if req.uri().query().is_some()
                || h.get_all("origin").iter().any(|v| v != origin)
                || ["x-tenant", "x-tenant-id", "x-subject", "x-user", "x-purpose"].iter().any(|k| h.contains_key(*k))
            {
                return Err(Status::FORBIDDEN);
            }
            let sid = h.get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
            if h.get_all("mcp-session-id").iter().count() != usize::from(sid.is_some()) {
                return Err(Status::FORBIDDEN);
            }
            if reviewing {
                let eligible = self.ontology.actions.values()
                    .any(|a| a.approval.as_ref().is_some_and(|r| r.purpose == identity.purpose));
                if sid.is_some() || !review_scope || !eligible {
                    return Err(Status::FORBIDDEN);
                }
            }
            if let Some(id) = &sid {
                let mut sessions = self.sessions.lock().unwrap();
                sessions.retain(|_, (_, ts)| ts.elapsed() < Duration::from_secs(3600));
                if !sessions.get(id).is_some_and(|(a, _)| a == &identity) {
                    return Err(Status::FORBIDDEN);
                }
                if req.method() == "DELETE" {
                    operation = "end session".into();
                    sessions.remove(id);
                    return Ok(reply(Status::NO_CONTENT, Value::Null));
                }
            }
            if req.method() != "POST" {
                return Err(Status::METHOD_NOT_ALLOWED);
            }
            if !h
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next() == Some("application/json"))
            {
                return Err(Status::UNSUPPORTED_MEDIA_TYPE);
            }
            let body = tokio::time::timeout(Duration::from_secs(10), Limited::new(req.into_body(), 1024 * 1024).collect())
                .await
                .map_err(|_| Status::REQUEST_TIMEOUT)?
                .map_err(|_| Status::PAYLOAD_TOO_LARGE)?
                .to_bytes();
            let Unique(rpc) = serde_json::from_slice(&body).map_err(|_| Status::BAD_REQUEST)?;
            let scope = Arc::new(Scope {
                snapshot: None,
                generation: self.generation.clone(),
                stripe: self.stripe.clone(),
                db: self.db.clone(),
                context: context.clone(),
                dataset: sec.dataset.clone(),
                filters: self.ontology.purposes[&identity.purpose].filters.clone(),
                identity: identity.clone(),
            });
            if reviewing {
                let body = rpc.as_object().ok_or(Status::BAD_REQUEST)?;
                let op = rpc["operation"].as_str().ok_or(Status::BAD_REQUEST)?;
                let id = match op {
                    "list" | "unsettled" if body.len() == 1 => "",
                    "show" | "approve" | "reject" | "reconcile" | "cancel" if body.len() == 2 => rpc["approval_id"].as_str().ok_or(Status::BAD_REQUEST)?,
                    _ => return Err(Status::BAD_REQUEST),
                };
                operation = op.to_owned();
                let data = scope.review(&self.ontology, op, id).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                recorded = true;
                return Ok(reply(Status::OK, data.ok_or(Status::NOT_FOUND)?));
            }
            let method = rpc["method"].as_str().ok_or(Status::BAD_REQUEST)?;
            let id = &rpc["id"];
            if rpc["jsonrpc"] != "2.0" || (!method.starts_with("notifications/") && !id.is_string() && !id.is_i64()) {
                return Err(Status::BAD_REQUEST);
            }
            let params = &rpc["params"];
            for obj in [&rpc, params, &params["arguments"], &params["_meta"]] {
                if ["tenant", "tenant_id", "purpose", "actor", "subject", "client_id", "issuer", "dataset", "identity", "user"]
                    .iter()
                    .any(|k| obj.get(*k).is_some())
                {
                    return Err(Status::FORBIDDEN);
                }
            }
            if method != "initialize" && sid.is_none() {
                return Err(Status::FORBIDDEN);
            }
            let server = mcp::OntoMcp::shared(self.ontology.clone(), scope.clone());
            let success = |result: Value| reply(Status::OK, json!({"jsonrpc":"2.0","id":id,"result":result}));
            match method {
                "initialize" => {
                    operation = "initialize".into();
                    if sid.is_some() {
                        return Err(Status::FORBIDDEN);
                    }
                    let version = params["protocolVersion"]
                        .as_str()
                        .filter(|v| matches!(*v, "2025-03-26" | "2025-06-18" | "2025-11-25"))
                        .unwrap_or("2025-11-25");
                    let mut res = success(json!({"protocolVersion":version,"capabilities":{"tools":{}},
                        "serverInfo":{"name":"onto","version":env!("CARGO_PKG_VERSION")}}));
                    let key = Uuid::new_v4().to_string();
                    res.headers_mut().insert("mcp-session-id", key.parse().unwrap());
                    let mut sessions = self.sessions.lock().unwrap();
                    sessions.retain(|_, (_, ts)| ts.elapsed() < Duration::from_secs(3600));
                    if sessions.len() >= 10000 {
                        return Err(Status::SERVICE_UNAVAILABLE);
                    }
                    sessions.insert(key, (identity, Instant::now()));
                    Ok(res)
                }
                "notifications/initialized" | "notifications/cancelled" => {
                    operation = "notification".into();
                    Ok(reply(Status::ACCEPTED, Value::Null))
                }
                "ping" => {
                    operation = "ping".into();
                    Ok(success(json!({})))
                }
                "tools/list" => {
                    operation = "tools/list".into();
                    Ok(success(json!({"tools":server.tools().await.map_err(|_|Status::SERVICE_UNAVAILABLE)?})))
                }
                "tools/call" => {
                    operation = "tools/call".into();
                    let name = params["name"].as_str().ok_or(Status::BAD_REQUEST)?;
                    let empty = Map::new();
                    let args = match params.get("arguments") {
                        None => &empty,
                        Some(a) => a.as_object().ok_or(Status::BAD_REQUEST)?,
                    };
                    let tools = server.tools().await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                    let tool = tools.iter().find(|t| t.name == name).ok_or(Status::FORBIDDEN)?;
                    if args.keys().any(|k| tool.input_schema["properties"].get(k).is_none()) {
                        return Err(Status::FORBIDDEN);
                    }
                    operation = name.to_owned();
                    if tool
                        .input_schema
                        .get("required")
                        .and_then(Value::as_array)
                        .is_some_and(|keys| keys.iter().any(|key| !args.contains_key(key.as_str().unwrap())))
                        || args.iter().any(|(k, v)| tool.input_schema["properties"][k]["type"] == "string" && !v.is_string())
                    {
                        return Err(Status::BAD_REQUEST);
                    }
                    let structured = |data: Value| {
                        let error = matches!(data["status"].as_str(), Some("unavailable" | "conflict" | "idempotency_mismatch"));
                        success(json!({"isError":error,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]}))
                    };
                    if name == "approval_status" {
                        let approval_id = args["approval_id"].as_str().ok_or(Status::BAD_REQUEST)?;
                        let data = scope.review(&self.ontology, name, approval_id).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                        recorded = true;
                        return Ok(structured(data.unwrap_or_else(|| json!({"status":"unavailable"}))));
                    }
                    let preview = name.starts_with("preview_");
                    if let Some(action) = name.strip_prefix("act_").or_else(|| name.strip_prefix("preview_")) {
                        for field in ["expected_version", "idempotency_key"] {
                            if preview && field == "idempotency_key" {
                                continue;
                            }
                            let value = args[field].as_str().ok_or(Status::BAD_REQUEST)?;
                            let uuid = Uuid::parse_str(value).map_err(|_| Status::BAD_REQUEST)?;
                            if uuid.to_string() != value {
                                return Err(Status::BAD_REQUEST);
                            }
                        }
                        if args["reason"].as_str().is_none_or(|s| s.trim().is_empty()) {
                            return Err(Status::BAD_REQUEST);
                        }
                        let data = scope.change(&self.ontology, action, args, preview).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                        recorded = true;
                        return Ok(structured(data));
                    }
                    let mut version = None;
                    let mut reader = server;
                    let object = args.get("object").and_then(Value::as_str).unwrap_or("");
                    let key = args.get("key").and_then(Value::as_str).unwrap_or("");
                    let editable = name == "get"
                        && self.ontology.actions.values().any(|a| a.on == object && a.purposes.contains(&scope.identity.purpose));
                    if editable {
                        let mut read = (*scope).clone();
                        version = read.snapshot(&self.ontology, object, key).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                        reader = mcp::OntoMcp::shared(self.ontology.clone(), Arc::new(read));
                    }
                    let result = reader.call(name, args).await;
                    if result.as_ref().is_err_and(|e| e.is::<sqlx::Error>()) {
                        return Err(Status::SERVICE_UNAVAILABLE);
                    }
                    recorded = result.is_ok() && name != "describe";
                    tool_error = result.is_err();
                    let text = result.unwrap_or_else(|_| "operation unavailable".to_owned());
                    let mut data = json!({"isError":tool_error,"content":[{"type":"text","text":text}]});
                    if editable && !tool_error {
                        let version = match version {
                            Some(v) => v,
                            None => scope.initial(object, key).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?,
                        };
                        data["_meta"] = json!({"onto/recordVersion":version});
                    }
                    Ok(success(data))
                }
                _ => {
                    operation = "unknown".into();
                    Err(Status::BAD_REQUEST)
                }
            }
        }
        .await;
        let identify = |mut response: Reply| {
            response.headers_mut().insert("onto-request-id", context["request_id"].as_str().unwrap().parse().unwrap());
            response
        };
        if !recorded {
            let outcome = if result.is_ok() && !tool_error { "allowed" } else { "denied" };
            let Ok(mut conn) = self.db.acquire().await else { return identify(reply(Status::SERVICE_UNAVAILABLE, Value::Null)) };
            if security::audit(&mut conn, &context, &operation, outcome, &[]).await.is_err() {
                return identify(reply(Status::SERVICE_UNAVAILABLE, Value::Null));
            }
        }
        identify(match result {
            Ok(r) => r,
            Err(code) => {
                let mut res = reply(code, Value::Null);
                if code == Status::UNAUTHORIZED {
                    let url = sec.resource.trim_end_matches("/mcp");
                    res.headers_mut().insert(
                        "www-authenticate",
                        format!("Bearer resource_metadata=\"{url}/.well-known/oauth-protected-resource/mcp\"").parse().unwrap(),
                    );
                }
                res
            }
        })
    }
}

pub fn listen_address() -> Result<std::net::SocketAddr> {
    let addr = std::env::var("ONTO_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into()).parse::<std::net::SocketAddr>()?;
    if !addr.ip().is_loopback() {
        return Err("serve requires a loopback address".into());
    }
    Ok(addr)
}

pub async fn run() -> Result<()> {
    let mut active = Some(Arc::new(
        Service::load_revision().await.map_err(|_| "shared service configuration, credentials or schema unavailable")?,
    ));
    let addr = listen_address()?;
    let listener = TcpListener::bind(addr).await?;
    let mut reload = signal(SignalKind::hangup())?;
    eprintln!("listening on {}", listener.local_addr()?);
    let mut jobs = JoinSet::new();
    let mut reloads = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = reload.recv(), if reloads.is_empty() => {
                active = None;
                let mut jobs = std::mem::take(&mut jobs);
                reloads.spawn(async move {
                    // Keep probes responsive while draining the previous revision.
                    while jobs.join_next().await.is_some() {}
                    Service::load_revision().await
                });
            }
            Some(result) = reloads.join_next() => {
                active = match result {
                    Ok(Ok(s)) => {
                        eprintln!("policy activated");
                        Some(Arc::new(s))
                    }
                    _ => {
                        eprintln!("reload failed; service blocked");
                        None
                    }
                };
            }
            Some(_) = jobs.join_next() => {}
            connection = listener.accept(), if jobs.len() < 128 => {
                let (stream, _) = connection?;
                let service = active.clone();
                jobs.spawn(async move {
                    let handler = service_fn(move |req: HttpRequest<Incoming>| {
                        let service = service.clone();
                        async move {
                            if req.method() == "GET" {
                                let ready = match req.uri().path() {
                                    "/livez" => Some(true),
                                    "/readyz" => Some(match &service {
                                        Some(s) => matches!(tokio::time::timeout(Duration::from_secs(2),
                                            sqlx::query("SELECT 1").execute(&s.db)).await, Ok(Ok(_))),
                                        None => false,
                                    }),
                                    _ => None,
                                };
                                if let Some(ok) = ready {
                                    return Ok::<_, Infallible>(reply(if ok { Status::OK } else { Status::SERVICE_UNAVAILABLE }, Value::Null));
                                }
                            }
                            Ok::<_, Infallible>(match service {
                                Some(s) => s.handle(req).await,
                                None => {
                                    let mut response = reply(Status::SERVICE_UNAVAILABLE, Value::Null);
                                    response.headers_mut().insert("onto-request-id", Uuid::new_v4().to_string().parse().unwrap());
                                    response
                                }
                            })
                        }
                    });
                    let _ = http1::Builder::new()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .keep_alive(false)
                        .half_close(true)
                        .serve_connection(TokioIo::new(stream), handler)
                        .await;
                });
            }
        }
    }
}
