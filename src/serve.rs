//! HTTP MCP for one local user or a shared service behind a trusted HTTPS proxy.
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
pub mod limits;
mod metrics;
mod local;
mod author;
mod assist;
use metrics::{Metrics, Trace, log};

// serde_json::Value normally keeps the last occurrence of a duplicate key.
pub(crate) struct Unique(pub Value);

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
    let bytes = if data.is_null() { Bytes::new() } else { limits::encode(&data) };
    Response::builder()
        .status(code)
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(Full::new(bytes))
        .unwrap()
}

pub async fn validate_source(o: &Ontology, name: &str, ob: &Object) -> Result<DataFrame> {
    let mut columns = Vec::new();
    if o.security.is_some() {
        columns.push((ob.tenant_key.as_deref().ok_or("missing tenant key")?, ""));
        if let Some(key) = &ob.source_acl {
            columns.push((key, ""));
        }
    }
    for purpose in o.purposes.values() {
        if let Some(filters) = purpose.filters.get(name) {
            columns.extend(filters.keys().map(|k| (k.as_str(), "")));
        }
    }
    let ctx = new_ctx();
    ob.register(&ctx, true, &columns).await?;
    let df = ctx.table("src").await?;
    for field in ob.properties.keys() {
        df.schema().field_with_unqualified_name(field)?;
    }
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

struct SessionState {
    identity: Option<Assignment>,
    started: Instant,
    generation: Uuid,
    proposal: Option<mcp::Proposal>,
    identity_preview: Option<cross::Preview>,
}

impl SessionState {
    fn active(&mut self) -> bool {
        if self.proposal.as_ref().is_some_and(|p| !p.valid()) {
            self.proposal = None;
        }
        self.started.elapsed() < Duration::from_secs(3600)
    }
}

struct Service {
    backend: Backend,
    sessions: Mutex<BTreeMap<String, SessionState>>,
}

enum Backend {
    Shared(Shared),
    Local(local::Local),
}

struct Shared {
    ontology: Arc<Ontology>,
    db: sqlx::PgPool,
    client: reqwest::Client,
    client_id: String,
    secret: String,
    revision: String,
    generation: String,
    stripe: Option<Arc<refunds::Stripe>>,
}

type Credentials = (reqwest::Client, String, String, Option<Arc<refunds::Stripe>>);

pub fn credentials(o: &Ontology) -> Result<Credentials> {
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
    let client = builder.build()?;
    let stripe = o.actions.values().any(|a|a.execute.is_some()).then(refunds::Stripe::load).transpose()?.map(Arc::new);
    Ok((client, client_id, secret, stripe))
}

pub async fn candidate_plan(o: &Ontology) -> std::result::Result<(), String> {
    build_objects(o, None, &mut BTreeMap::new()).await.map(drop).map_err(|error| {
        error.downcast_ref::<PlanIssue>().map_or_else(|| "check object schemas and derived SQL".into(), ToString::to_string)
    })
}

impl Shared {
    async fn load_revision(project: Option<std::path::PathBuf>) -> std::result::Result<Self, String> {
        // Called only on startup or after draining. Pin policy and relative reads
        // to one directory even if the operator replaces the link before HUP.
        if let Some(dir) = project {
            std::env::set_current_dir(dir).map_err(|_| "cannot open ONTO_DIR")?;
        }
        let config = std::fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?;
        let o = load(&config).map_err(|_| "check ontology.yaml syntax, policies and references")?;
        o.security.as_ref().ok_or("serve requires security")?;
        let (client, client_id, secret, stripe) = credentials(&o).map_err(|_| "check OAuth credentials, CA and action credentials")?;
        candidate_plan(&o).await?;
        let revision = Uuid::new_v4().to_string();
        let (db, generation) = security::database(&config, &revision).await.map_err(|_| "check edit database connectivity and migration permissions")?;
        Ok(Self {
            ontology: Arc::new(o),
            db,
            generation,
            stripe,
            client,
            client_id,
            secret,
            revision,
        })
    }

    async fn authenticate(&self, req: &HttpRequest<Incoming>) -> std::result::Result<(Vec<&Assignment>, bool), Status> {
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
        let grants: Vec<_> = sec.assignments.iter()
            .filter(|a| claims["sub"] == a.subject && claims["client_id"] == a.client_id)
            .collect();
        if grants.is_empty() { return Err(Status::FORBIDDEN) }
        Ok((grants, scopes.split_ascii_whitespace().any(|s| s == "onto:review")))
    }

    fn metadata(&self, req: &HttpRequest<Incoming>) -> Reply {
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
        reply(Status::NOT_FOUND, Value::Null)
    }
}

impl Service {
    fn new(backend: Backend) -> Arc<Self> {
        Arc::new(Self { backend, sessions: Mutex::new(BTreeMap::new()) })
    }

    async fn handle(&self, req: HttpRequest<Incoming>, trace: &mut Trace, limits: &limits::Limits, peer: &tokio::net::TcpStream) -> Reply {
        let shared = match &self.backend {
            Backend::Shared(s) => Some(s),
            Backend::Local(_) => None,
        };
        let reconcile = req.uri().path()=="/reconcile";
        let reviewing = req.uri().path() == "/approvals";
        trace.operation = "authentication";
        let mut context = json!({"request_id":trace.id});
        let mut operation = String::from("authentication");
        let mut recorded = false;
        let mut tool_error = false;
        let mut execution = None;
        let result: std::result::Result<Reply, Status> = async {
            let start = Instant::now();
            let h = req.headers();
            let (identity, review_scope) = match &self.backend {
                Backend::Shared(s) => {
                    context["revision"] = json!(s.revision);
                    let auth = s.authenticate(&req).await;
                    trace.auth = Some(start.elapsed());
                    let (grants, review) = auth?;
                    let sec = s.ontology.security.as_ref().unwrap();
                    if req.uri().path() == "/workspaces" {
                        if req.method() != "GET" || req.uri().query().is_some() {
                            return Err(Status::BAD_REQUEST);
                        }
                        let workspaces: Vec<_> = grants.iter().filter_map(|a| a.workspace.as_ref()
                            .map(|name| json!({"name":name,"purpose":a.purpose}))).collect();
                        operation = "workspaces".into();
                        return Ok(reply(Status::OK, json!({"resource":sec.resource,"workspaces":workspaces})));
                    }
                    let mut values = h.get_all("onto-workspace").iter();
                    let workspace = values.next().map(|v| v.to_str()).transpose().map_err(|_| Status::FORBIDDEN)?;
                    if values.next().is_some() { return Err(Status::FORBIDDEN) }
                    let identity = grants.into_iter().find(|a| a.workspace.as_deref() == workspace)
                        .ok_or(Status::FORBIDDEN)?.clone();
                    context["issuer"] = json!(sec.issuer);
                    context["dataset"] = json!(sec.dataset);
                    context.as_object_mut().unwrap().extend(json!(identity).as_object().unwrap().clone());
                    if h.get_all("origin").iter().any(|v| v != sec.resource.trim_end_matches("/mcp")) {
                        return Err(Status::FORBIDDEN);
                    }
                    (Some(identity), review)
                }
                Backend::Local(local) => {
                    local.authenticate(h)?;
                    trace.auth = Some(start.elapsed());
                    (None, false)
                }
            };
            if req.uri().query().is_some()
                || ["x-tenant", "x-tenant-id", "x-subject", "x-user", "x-purpose"].iter().any(|k| h.contains_key(*k))
            {
                return Err(Status::FORBIDDEN);
            }
            let sid = h.get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
            if h.get_all("mcp-session-id").iter().count() != usize::from(sid.is_some()) {
                return Err(Status::FORBIDDEN);
            }
            if reviewing {
                let s = shared.ok_or(Status::NOT_FOUND)?;
                let identity = identity.as_ref().ok_or(Status::FORBIDDEN)?;
                let eligible = s.ontology.actions.values()
                    .any(|a| a.approval.as_ref().is_some_and(|r| r.purpose == identity.purpose));
                if sid.is_some() || !review_scope || !eligible {
                    return Err(Status::FORBIDDEN);
                }
            }
            if let Some(id) = &sid {
                let mut sessions = self.sessions.lock().unwrap();
                sessions.retain(|_, s| s.active());
                if !sessions.get(id).is_some_and(|s| s.identity == identity) {
                    return Err(Status::FORBIDDEN);
                }
                if req.method() == "DELETE" {
                    operation = "end session".into();
                    trace.operation = "session";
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
            if let Backend::Local(local) = &self.backend && let local::App::Author(editor) = &local.app {
                return editor.respond(rpc, limits).await;
            }
            if reconcile {
                let Backend::Local(local)=&self.backend else{return Err(Status::FORBIDDEN)};
                let local::App::Explorer(server)=&local.app else{return Err(Status::FORBIDDEN)};
                let session=sid.as_ref().ok_or(Status::FORBIDDEN)?;
                let prior=self.sessions.lock().unwrap().get_mut(session).ok_or(Status::FORBIDDEN)?.identity_preview.take();
                let reviewer=server.reviewer();
                limits::start(tokio::time::Instant::now()+limits.timeout);
                let (data,next)=tokio::time::timeout(limits.timeout,reviewer.request(&rpc,prior)).await
                    .map_err(|_|Status::REQUEST_TIMEOUT)?.map_err(|_|Status::CONFLICT)?;
                if limits::encode(&data).is_empty(){return Err(Status::PAYLOAD_TOO_LARGE)}
                self.sessions.lock().unwrap().get_mut(session).ok_or(Status::FORBIDDEN)?.identity_preview=next;
                return Ok(reply(Status::OK,data))
            }
            execution = Some(Instant::now());
            let scope = shared.zip(identity.as_ref()).map(|(s, identity)| Arc::new(Scope {
                snapshot: None,
                generation: s.generation.clone(),
                stripe: s.stripe.clone(),
                db: s.db.clone(),
                context: context.clone(),
                dataset: s.ontology.security.as_ref().unwrap().dataset.clone(),
                filters: s.ontology.purposes[&identity.purpose].filters.clone(),
                identity: identity.clone(),
            }));
            if reviewing {
                let (s, scope) = shared.zip(scope.as_ref()).ok_or(Status::NOT_FOUND)?;
                let body = rpc.as_object().ok_or(Status::BAD_REQUEST)?;
                let op = rpc["operation"].as_str().ok_or(Status::BAD_REQUEST)?;
                let id = match op {
                    "list" | "unsettled" if body.len() == 1 => "",
                    "show" | "approve" | "reject" | "reconcile" | "cancel" if body.len() == 2 => rpc["approval_id"].as_str().ok_or(Status::BAD_REQUEST)?,
                    _ => return Err(Status::BAD_REQUEST),
                };
                operation = op.to_owned();
                trace.operation = if matches!(op, "unsettled" | "reconcile" | "cancel") { "recovery" } else { "review" };
                let data = scope.review(&s.ontology, op, id).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                recorded = true;
                let data = data.ok_or(Status::NOT_FOUND)?;
                trace.business(&data);
                return Ok(reply(Status::OK, data));
            }
            let method = rpc["method"].as_str().ok_or(Status::BAD_REQUEST)?;
            let id = &rpc["id"];
            if rpc["jsonrpc"] != "2.0" || (!method.starts_with("notifications/") && !id.is_string() && !id.is_i64()) {
                return Err(Status::BAD_REQUEST);
            }
            let params = &rpc["params"];
            let mut generation = Uuid::nil();
            if shared.is_none() && method == "tools/call" && params["name"].as_str().is_some_and(|n| n.starts_with("preview_") || matches!(n, "undo_preview" | "reconcile_preview" | "cancel_preview")) {
                let mut sessions = self.sessions.lock().unwrap();
                let state = sessions.get_mut(sid.as_deref().ok_or(Status::FORBIDDEN)?).ok_or(Status::FORBIDDEN)?;
                state.proposal = None;
                generation = Uuid::new_v4();
                state.generation = generation;
            }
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
            let server = match &self.backend {
                Backend::Shared(s) => &mcp::OntoMcp::shared(s.ontology.clone(), scope.clone().ok_or(Status::FORBIDDEN)?),
                Backend::Local(local) => match &local.app {
                    local::App::Explorer(server) => server.as_ref(),
                    local::App::Author(_) | local::App::Preview(_) => return Err(Status::NOT_FOUND),
                },
            };
            let success = |result: Value| reply(Status::OK, json!({"jsonrpc":"2.0","id":id,"result":result}));
            let name = params["name"].as_str().unwrap_or_default();
            let read = method == "tools/list" || (method == "tools/call"
                && (matches!(name, "check_batch" | "list_runs" | "get_run" | "query" | "query_fresh" | "get" | "describe" | "reconcile_provenance" | "incoming" | "timeline" | "changes" | "impact" | "get_at" | "undo_preview" | "conflicts" | "reconcile_preview" | "cancel_preview") || name.starts_with("preview_")));
            let dispatch = async {
                match method {
                    "initialize" => {
                        operation = "initialize".into();
                        trace.operation = "session";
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
                        sessions.retain(|_, s| s.active());
                        if sessions.len() >= 10000 {
                            return Err(Status::SERVICE_UNAVAILABLE);
                        }
                        sessions.insert(key, SessionState {identity,started:Instant::now(),generation:Uuid::nil(),proposal:None,identity_preview:None});
                        Ok(res)
                    }
                    "notifications/initialized" | "notifications/cancelled" => {
                        operation = "notification".into();
                        trace.operation = "session";
                        Ok(reply(Status::ACCEPTED, Value::Null))
                    }
                    "ping" => {
                        operation = "ping".into();
                        trace.operation = "session";
                        Ok(success(json!({})))
                    }
                    "tools/list" => {
                        operation = "tools/list".into();
                        trace.operation = "discovery";
                        Ok(success(json!({"tools":server.tools().await.map_err(|_|Status::SERVICE_UNAVAILABLE)?})))
                    }
                    "tools/call" => {
                        operation = "tools/call".into();
                        trace.operation = "unknown";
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
                        trace.operation = match name {
                            "check_batch" => "preview",
                            "apply_batch" => "action",
                            "approval_status" => "status",
                            "query" | "query_fresh" => "query",
                            "get" | "reconcile_provenance" | "incoming" | "timeline" | "get_at" | "changes" | "impact" | "conflicts" => "get",
                            "undo_preview" | "reconcile_preview" | "cancel_preview" => "preview",
                            "reconcile_confirm" => "action",
                            "describe" => "describe",
                            _ if name.starts_with("preview_") => "preview",
                            _ if name.starts_with("act_") || name.starts_with("confirm_") => "action",
                            _ => "unknown",
                        };
                        if tool
                            .input_schema
                            .get("required")
                            .and_then(Value::as_array)
                            .is_some_and(|keys| keys.iter().any(|key| !args.contains_key(key.as_str().unwrap())))
                            || args.iter().any(|(k, v)| tool.input_schema["properties"][k]["type"] == "string" && !v.is_string())
                        {
                            return Err(Status::BAD_REQUEST);
                        }
                        let mut inputs=args.clone();
                        let attempt=server.observe(tool,&mut inputs).await.map_err(|_|Status::FORBIDDEN)?;
                        let args=&inputs;
                        let mut details=json!({});
                        let response=async {
                            if shared.is_none() && (generation != Uuid::nil() || name == "reconcile_confirm" || name.starts_with("confirm_")) {
                                let session = sid.as_deref().ok_or(Status::FORBIDDEN)?;
                                let data = if generation != Uuid::nil() {
                                    let (data, proposal) = if let Some(action) = name.strip_prefix("preview_") {
                                        server.propose(action, args, generation, None).await
                                    } else if name == "reconcile_preview" {
                                        server.reconcile(args, generation, None).await
                                    } else if name == "cancel_preview" {
                                        Ok((json!({"status":"cancelled"}),None))
                                    } else {
                                        server.undo(args, generation, &tools).await
                                    }.unwrap_or_else(|_| (json!({"status":"unavailable"}),None));
                                    let mut sessions = self.sessions.lock().unwrap();
                                    let state = sessions.get_mut(session).filter(|s| s.generation == generation).ok_or(Status::CONFLICT)?;
                                    if !state.active() { return Err(Status::FORBIDDEN); }
                                    state.proposal = proposal;
                                    data
                                } else {
                                    let proposal = {
                                        let mut sessions = self.sessions.lock().unwrap();
                                        let state = sessions.get_mut(session).ok_or(Status::FORBIDDEN)?;
                                        if !state.active() { return Err(Status::FORBIDDEN); }
                                        if state.proposal.as_ref().is_some_and(|p| p.accepts(name)
                                            && args["preview_id"] == p.id.to_string() && p.valid()) {
                                            state.proposal.take()
                                        } else { None }
                                    };
                                    match proposal {
                                        Some(p) => server.confirm(p).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?,
                                        None => json!({"status":"unavailable"}),
                                    }
                                };
                                details=activity::evidence(&data);
                                return Ok(success(json!({"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]})));
                            }
                            let mut version = None;
                            let snapshot;
                            let mut reader = server;
                            let object = args.get("object").and_then(Value::as_str).unwrap_or("");
                            let key = args.get("key").and_then(Value::as_str).unwrap_or("");
                            let mut editable = None;
                            if let Some((s, scope)) = shared.zip(scope) {
                                let mut structured = |data: Value| {
                                    details=activity::evidence(&data);
                                    trace.business(&data);
                                    let error = matches!(data["status"].as_str(), Some("unavailable" | "conflict" | "idempotency_mismatch"));
                                    success(json!({"isError":error,"structuredContent":data,"content":[{"type":"text","text":data.to_string()}]}))
                                };
                                if matches!(name,"check_batch"|"apply_batch") {
                                    let data=scope.batch(&s.ontology,args,name=="check_batch").await
                                        .map_err(|e|if e.is::<sqlx::Error>() {Status::SERVICE_UNAVAILABLE} else {Status::FORBIDDEN})?;
                                    recorded=true;
                                    return Ok(structured(data));
                                }
                                if name == "approval_status" {
                                    let approval_id = args["approval_id"].as_str().ok_or(Status::BAD_REQUEST)?;
                                    let data = scope.review(&s.ontology, name, approval_id).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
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
                                    let data = scope.change(&s.ontology, action, args, preview).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                                    recorded = true;
                                    return Ok(structured(data));
                                }
                                if name == "get" && s.ontology.actions.values()
                                    .any(|a| a.on == object && a.purposes.contains(&scope.identity.purpose))
                                {
                                    let mut read = (*scope).clone();
                                    version = read.snapshot(&s.ontology, object, key).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                                    snapshot = mcp::OntoMcp::shared(s.ontology.clone(), Arc::new(read));
                                    reader = &snapshot;
                                    editable = Some(scope);
                                }
                            }
                            let result = reader.execute(name,args,&mut details).await;
                            if let Err(e) = &result && let Some(df) = e.downcast_ref::<datafusion::error::DataFusionError>()
                                && matches!(df.find_root(), datafusion::error::DataFusionError::ResourcesExhausted(_)) {
                                limits::mark("memory");
                            }
                            if result.as_ref().is_err_and(|e| e.is::<sqlx::Error>()) {
                                return Err(Status::SERVICE_UNAVAILABLE);
                            }
                            recorded = result.is_ok() && !matches!(name,"describe"|"start_run"|"complete_run"|"list_runs"|"get_run");
                            tool_error = result.is_err();
                            let text = result.unwrap_or_else(|e| match e.downcast_ref::<materialize::CoverageError>() {
                                Some(problem) => problem.to_string(),
                                None => "operation unavailable".to_owned(),
                            });
                            let mut data = json!({"isError":tool_error,"content":[{"type":"text","text":text}]});
                            if let Some(scope) = editable && !tool_error {
                                let version = match version {
                                    Some(v) => v,
                                    None => scope.initial(object, key).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?,
                                };
                                data["_meta"] = json!({"onto/recordVersion":version});
                            }
                            Ok(success(data))
                        }.await;
                        if let Some(attempt)=attempt {
                            details["request_id"]=json!(trace.id);
                            server.runs().finish(attempt,response.is_ok() && !tool_error,details).await.map_err(|_| Status::SERVICE_UNAVAILABLE)?;
                        }
                        response
                    }
                    _ => {
                        operation = "unknown".into();
                        trace.operation = "unknown";
                        Err(Status::BAD_REQUEST)
                    }
                }
            };
            if !read {
                return dispatch.await;
            }
            let deadline = tokio::time::Instant::now() + limits.timeout;
            // Monitor EOF only after consuming the body. Writes must finish even on disconnect.
            limits::start(deadline);
            let mut byte = [0];
            let result = tokio::select! {
                result = tokio::time::timeout_at(deadline, dispatch) => result,
                closed = peer.peek(&mut byte) => {
                    limits::finish();
                    return Err(if matches!(closed, Ok(0) | Err(_)) { Status::REQUEST_TIMEOUT } else { Status::BAD_REQUEST });
                }
            };
            let limit = limits::finish();
            let reason = match result {
                Err(_) => "deadline",
                Ok(_) if tokio::time::Instant::now() >= deadline => "deadline",
                Ok(response) => match limit {
                    Some(reason) => reason,
                    None => return response,
                },
            };
            trace.reason = Some(reason);
            tool_error = true;
            let message = match reason {
                "deadline" => "Read deadline exceeded",
                "memory" => "Query memory limit exceeded",
                _ => "Result too large. Narrow the projection or use an explicit SQL LIMIT.",
            };
            let id = if id.to_string().len() > limits.bytes - 512 { &Value::Null } else { id };
            if method == "tools/list" || id.is_null() {
                Ok(reply(Status::OK, json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":message,"data":{"onto/limit":reason}}})))
            } else {
                Ok(success(json!({"isError":true,"_meta":{"onto/limit":reason},"content":[{"type":"text","text":message}]})))
            }
        }
        .await;
        trace.execution = execution.map(|start| start.elapsed());
        if tool_error {
            trace.outcome = "error";
        }
        if let Some(s) = shared && !recorded {
            let outcome = if result.is_ok() && !tool_error { "allowed" } else { "denied" };
            let start = Instant::now();
            let audit = async {
                let mut conn = s.db.acquire().await?;
                security::audit(&mut conn, &context, &operation, outcome, &[]).await
            };
            let failed = if matches!(trace.operation, "query" | "get" | "describe" | "preview" | "discovery") {
                !matches!(tokio::time::timeout(limits.timeout, audit).await, Ok(Ok(())))
            } else {
                audit.await.is_err()
            };
            if failed {
                return reply(Status::SERVICE_UNAVAILABLE, Value::Null);
            }
            trace.audit = Some(start.elapsed());
        }
        match result {
            Ok(r) => r,
            Err(code) => {
                let mut res = reply(code, Value::Null);
                if code == Status::UNAUTHORIZED {
                    let Some(s) = shared else {
                        res.headers_mut().insert("www-authenticate", "Bearer".parse().unwrap());
                        return res;
                    };
                    let url = s.ontology.security.as_ref().unwrap().resource.trim_end_matches("/mcp");
                    res.headers_mut().insert(
                        "www-authenticate",
                        format!("Bearer resource_metadata=\"{url}/.well-known/oauth-protected-resource/mcp\"").parse().unwrap(),
                    );
                }
                res
            }
        }
    }
}

pub fn listen_address() -> Result<std::net::SocketAddr> {
    address("127.0.0.1:8080")
}

fn address(default: &str) -> Result<std::net::SocketAddr> {
    let addr = std::env::var_os("ONTO_LISTEN").unwrap_or_else(|| default.into());
    let addr = addr.to_str().ok_or("invalid ONTO_LISTEN")?.parse::<std::net::SocketAddr>()
        .map_err(|_| "ONTO_LISTEN needs a numeric loopback address and port")?;
    if !addr.ip().is_loopback() {
        return Err("serve requires a loopback address".into());
    }
    Ok(addr)
}

pub enum Mode<'a> {
    Shared,
    Assist(bool),
    Author(Option<(&'a str, &'a Value)>),
    Preview(Bytes),
    Local(Option<&'a str>),
}

pub async fn run(mode: Mode<'_>) -> Result<()> {
    start(mode, false).await
}

pub async fn launch(mode: Mode<'_>) -> Result<()> {
    start(mode, true).await
}

async fn start(mode: Mode<'_>, open: bool) -> Result<()> {
    let limits = Arc::new(limits::load()?);
    if !matches!(mode, Mode::Author(Some(_))) {
        limits::init(&limits)?;
    }
    let mut project = None;
    let (backend, listener) = match mode {
        Mode::Local(_) | Mode::Assist(_) | Mode::Author(_) | Mode::Preview(_) => {
            let (service, listener) = local::Local::open(&mode, address("127.0.0.1:0")?).await?;
            if open {
                let url = format!("http://{}/", listener.local_addr()?);
                tokio::spawn(async move {
                    let opener = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "/usr/bin/xdg-open" };
                    if !tokio::process::Command::new(opener).arg(&url).status().await.is_ok_and(|s| s.success()) {
                        eprintln!("Open {url} manually and paste the private token.");
                    }
                });
            }
            (Backend::Local(service), listener)
        }
        Mode::Shared => {
            // Preserve the link, including when ONTO_DIR is relative to the launch directory.
            project = std::env::var_os("ONTO_DIR").map(std::path::absolute).transpose()?;
            let service = Shared::load_revision(project.clone()).await.map_err(|_|
                "shared service configuration, credentials or schema unavailable. For local projects use onto serve --local <purpose>")?;
            (Backend::Shared(service), TcpListener::bind(listen_address()?).await?)
        }
    };
    let shared = matches!(mode, Mode::Shared);
    let mut active = Some(Service::new(backend));
    let mut reload = signal(SignalKind::hangup())?;
    let metrics = Arc::new(Mutex::new(Metrics::default()));
    metrics.lock().unwrap().accepting = true;
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    log(json!({"event":"startup","message":format!("listening on {}", listener.local_addr()?)}));
    let mut draining = false;
    let mut reloading = false;
    let mut generation = 0u64;
    let mut deadline = std::pin::pin!(tokio::time::sleep(Duration::ZERO));
    let mut jobs = JoinSet::new();
    let mut reloads = JoinSet::new();
    loop {
        if metrics.lock().unwrap().in_flight == 0 {
            if draining && reloads.is_empty() {
                log(json!({"event":"shutdown","message":"shutdown complete"}));
                return Ok(());
            }
            if reloading && !draining {
                reloading = false;
                reloads.spawn(Shared::load_revision(project.clone()));
            }
        }
        tokio::select! {
            biased;
            _ = &mut deadline, if draining => {
                log(json!({"event":"shutdown","message":"forced shutdown"}));
                std::process::exit(1);
            }
            _ = async { tokio::select! { _ = term.recv() => (), _ = interrupt.recv() => () } }, if !draining => {
                metrics.lock().unwrap().accepting = false;
                active = None;
                draining = true;
                deadline.as_mut().reset(tokio::time::Instant::now() + limits.shutdown);
                log(json!({"event":"drain","message":"draining"}));
            }
            _ = reload.recv(), if shared && !draining && !reloading && reloads.is_empty() => {
                active = None;
                generation += 1;
                let mut state = metrics.lock().unwrap();
                state.accepting = false;
                state.generation = generation;
                reloading = true;
            }
            Some(result) = reloads.join_next() => {
                if draining { continue; }
                active = match result {
                    Ok(Ok(s)) => {
                        metrics.lock().unwrap().accepting = true;
                        metrics.lock().unwrap().reloads[1] += 1;
                        log(json!({"event":"activation","message":"policy activated"}));
                        Some(Service::new(Backend::Shared(s)))
                    }
                    failure => {
                        let reason = match failure {
                            Ok(Err(reason)) => reason,
                            _ => "activation task failed".into(),
                        };
                        metrics.lock().unwrap().reloads[0] += 1;
                        log(json!({"event":"reload_failure","message":"reload failed; service blocked","reason":reason}));
                        None
                    }
                };
            }
            Some(_) = jobs.join_next() => {}
            connection = listener.accept(), if jobs.len() < 128 => {
                let (stream, _) = connection?;
                use std::os::fd::AsFd;
                let Ok(fd) = stream.as_fd().try_clone_to_owned() else { continue };
                let Ok(socket) = tokio::net::TcpStream::from_std(fd.into()) else { continue };
                let service = active.clone();
                let limits = limits.clone();
                let metrics = metrics.clone();
                jobs.spawn(async move {
                    // One response per connection. Hyper finishes writing after the handler returns.
                    let completed = Mutex::new(None);
                    let handler = service_fn(|req: HttpRequest<Incoming>| {
                        let completed = &completed;
                        let socket = &socket;
                        let limits = limits.clone();
                        let metrics = metrics.clone();
                        let service = service.clone();
                        async move {
                            let service = service.filter(|_| {
                                let m = metrics.lock().unwrap();
                                m.accepting && generation == m.generation
                            });
                            if let Some(s) = &service && let Backend::Local(local) = &s.backend {
                                if let Some(response) = local.route(&req) {
                                    return Ok::<_, Infallible>(response);
                                }
                            } else if shared && req.method() == "GET" {
                                let ready = match req.uri().path() {
                                    "/metrics" => return Ok(metrics.lock().unwrap().render(service.is_some())),
                                    "/livez" => Some(true),
                                    "/readyz" => Some(match service.as_deref() {
                                        Some(Service { backend: Backend::Shared(s), .. }) => matches!(tokio::time::timeout(Duration::from_secs(2),
                                            sqlx::query("SELECT 1").execute(&s.db)).await, Ok(Ok(_))),
                                        _ => false,
                                    }),
                                    _ => None,
                                };
                                if let Some(ok) = ready {
                                    return Ok::<_, Infallible>(reply(if ok { Status::OK } else { Status::SERVICE_UNAVAILABLE }, Value::Null));
                                }
                            }
                            let business = matches!(req.uri().path(), "/mcp" | "/approvals") || (shared && req.uri().path() == "/workspaces") || (!shared && matches!(req.uri().path(),"/author"|"/reconcile"));
                            if !business {
                                return Ok(match service.as_deref() {
                                    Some(Service { backend: Backend::Shared(s), .. }) => s.metadata(&req),
                                    Some(_) => reply(Status::NOT_FOUND, Value::Null),
                                    None => reply(Status::SERVICE_UNAVAILABLE, Value::Null),
                                });
                            }
                            let mut trace = Trace::new(metrics, service.is_some(), limits.concurrency, generation);
                            let mut response = if let Some(s) = service && trace.admitted {
                                limits::scoped(&limits, s.handle(req, &mut trace, &limits, socket)).await
                            } else if trace.reason.is_some() {
                                let mut res = reply(Status::TOO_MANY_REQUESTS, Value::Null);
                                res.headers_mut().insert("retry-after", "1".parse().unwrap());
                                res
                            } else {
                                reply(Status::SERVICE_UNAVAILABLE, Value::Null)
                            };
                            trace.response(&mut response);
                            *completed.lock().unwrap() = Some(trace);
                            Ok(response)
                        }
                    });
                    let result = http1::Builder::new()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .keep_alive(false)
                        .half_close(true)
                        .serve_connection(TokioIo::new(stream), handler)
                        .await;
                    if let Some(mut trace) = completed.into_inner().unwrap() {
                        trace.sent = result.is_ok();
                    }
                });
            }
        }
    }
}
