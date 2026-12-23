use super::*;
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
};

pub(super) enum App {
    Preview(Bytes),
    Explorer(Box<mcp::OntoMcp>),
    Author(Arc<author::Editor>),
}

pub(super) struct Local {
    pub app: App,
    authority: String,
    origin: String,
    bearer: String,
    _directory: tempfile::TempDir,
}

impl Local {
    pub async fn open(mode: &Mode<'_>, addr: SocketAddr) -> Result<(Self, TcpListener)> {
        if let Mode::Preview(data) = mode {
            return Self::bind(App::Preview(data.clone()), TcpListener::bind(addr).await?, "", "").await;
        }
        if let Mode::Assist(new) = mode {
            let editor = author::Editor::assisted(*new)?;
            return Self::bind(App::Author(Arc::new(editor)), TcpListener::bind(addr).await?, "", "").await;
        }
        let yaml = fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml, check ONTO_DIR")?;
        let o = load(&yaml).map_err(|_| "invalid ontology.yaml, run onto doctor")?;
        if o.security.is_some() {
            return Err("shared projects require onto serve with OAuth and tenant assignments".into());
        }
        let backend = if std::env::var_os("DATABASE_URL").is_some() { "PostgreSQL" } else { "local SQLite" };
        let (app, listener, purpose) = match mode {
            Mode::Author(scan) => {
                if scan.is_some_and(|(opening, _)| opening != yaml) {
                    return Err("Project changed during discovery. Run discovery again.".into());
                }
                let editor = author::Editor::open(yaml, o, scan.map(|(_, report)| report.clone()))?;
                (App::Author(Arc::new(editor)), TcpListener::bind(addr).await?, String::new())
            }
            Mode::Local(purpose) => {
                let purpose = match *purpose {
                    Some(p) if o.purposes.contains_key(p) => p.to_owned(),
                    None if o.purposes.len() == 1 => o.purposes.keys().next().unwrap().clone(),
                    _ => {
                        return Err(format!(
                            "choose a declared purpose with onto serve --local <purpose>. Available: {}",
                            o.purposes.keys().cloned().collect::<Vec<_>>().join(", ")
                        )
                        .into());
                    }
                };
                build_objects(&o, None, &mut BTreeMap::new())
                    .await
                    .map_err(|_| "cannot validate sources or rules, run onto status --refresh and onto doctor --connect")?;

                let listener = TcpListener::bind(addr)
                    .await
                    .map_err(|_| "cannot bind ONTO_LISTEN, check address and port availability")?;
                eprintln!("Opening {backend} edit store");
                let pool =
                    storage::open().await.map_err(|_| "cannot open edit store, check DATABASE_URL or .onto permissions")?;
                let user = std::env::var("USER").unwrap_or_else(|_| "unknown".into());
                let mut server = mcp::OntoMcp::new(o, pool, &user, &purpose);
                server.local_http = true;
                (App::Explorer(Box::new(server)), listener, purpose)
            }
            Mode::Preview(_) | Mode::Assist(_) | Mode::Shared => unreachable!(),
        };
        Self::bind(app, listener, &purpose, backend).await
    }

    async fn bind(app: App, listener: TcpListener, purpose: &str, backend: &str) -> Result<(Self, TcpListener)> {
        let addr = listener.local_addr()?;
        let project = std::env::current_dir()?;
        let mut base = std::env::temp_dir().canonicalize()?;
        if base.starts_with(&project) {
            base = fs::canonicalize("/tmp")?;
        }
        if base.starts_with(&project) {
            return Err("choose a temporary directory outside the project".into());
        }
        let directory =
            tempfile::Builder::new().prefix("onto-").permissions(fs::Permissions::from_mode(0o700)).tempdir_in(base)?;
        let file = directory.path().join("token");
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        OpenOptions::new().create_new(true).write(true).mode(0o600).open(&file)?.write_all(token.as_bytes())?;
        let path =
            file.to_str().filter(|p| !p.contains(char::is_control)).ok_or("invalid temporary path")?.replace('\'', "'\\''");
        let origin = format!("http://{addr}");
        if let App::Explorer(server) = &app {
            let tools = server.tools().await.map_err(|_| "cannot load tool schemas, check sources")?;
            let names = tools.iter().map(|t| t.name.as_ref()).collect::<Vec<&str>>();
            let writes = if names.iter().any(|n| n.starts_with("act_")) { "enabled" } else { "disabled" };
            eprintln!(
                r#"Onto · local · purpose {purpose}
MCP       {origin}/mcp
Explorer  {origin}/
Tools     {}
Edits     {writes} · {backend}
Stop      Ctrl-C

In another terminal, load the token. For the explorer, open the file privately and paste its contents.
export ONTO_LOCAL_TOKEN="$(cat '{path}')"

Codex · add to ~/.codex/config.toml, then start codex and check /mcp. Remove the block to disconnect.
[mcp_servers.onto]
url = "{origin}/mcp"
bearer_token_env_var = "ONTO_LOCAL_TOKEN"

Claude Code · run in the client project, then start claude and check /mcp.
claude mcp add-json onto '{{"type":"http","url":"{origin}/mcp","headers":{{"Authorization":"Bearer ${{ONTO_LOCAL_TOKEN}}"}}}}'
claude mcp get onto

To disconnect Claude Code later, run
claude mcp remove onto

Restarting changes the token and may change the port. Set ONTO_LISTEN for a fixed port.
Use only on this machine. Inspect history before repeating an edit after a lost reply."#,
                names.join(", ")
            );
        } else if matches!(app, App::Preview(_)) {
            eprintln!("Temporary preview · Explorer  {origin}/\nPaste the output of (cat '{path}') into this tab. Stop with Ctrl-C.");
        } else {
            eprintln!(
                "Onto · Author  {origin}/\nPrivate operator token exposes full configuration including source locations, SQL and rules.\nPaste the output of (cat '{path}') into this tab. Stop with Ctrl-C."
            );
        }
        Ok((Self { app, authority: addr.to_string(), origin, bearer: token, _directory: directory }, listener))
    }

    pub fn authenticate(&self, headers: &hyper::HeaderMap) -> std::result::Result<(), Status> {
        if headers.get_all("authorization").iter().count() != 1
            || !headers["authorization"]
                .to_str()
                .ok()
                .and_then(|h| h.split_once(' '))
                .is_some_and(|(scheme, token)| scheme.eq_ignore_ascii_case("bearer") && token == self.bearer)
        {
            return Err(Status::UNAUTHORIZED);
        }
        Ok(())
    }

    pub fn route(&self, req: &HttpRequest<Incoming>) -> Option<Reply> {
        let h = req.headers();
        if h.get_all("host").iter().count() != 1
            || h["host"] != self.authority
            || req.uri().authority().is_some()
            || req.uri().query().is_some()
            || h.get_all("origin").iter().count() > 1
            || h.get("origin").is_some_and(|v| v != self.origin.as_str())
        {
            return Some(reply(Status::FORBIDDEN, Value::Null));
        }
        if let App::Preview(data) = &self.app {
            match (req.method().as_str(), req.uri().path()) {
                ("GET", "/preview") => {
                    if let Err(code) = self.authenticate(h) { return Some(reply(code, Value::Null)); }
                    return Some(Response::builder().header("Content-Type", "application/json")
                        .header("Cache-Control", "no-store").header("X-Content-Type-Options", "nosniff")
                        .body(Full::new(data.clone())).unwrap());
                }
                ("GET", "/" | "/explorer.js" | "/explorer.css") => (),
                _ => return Some(reply(Status::NOT_FOUND, Value::Null)),
            }
        }
        let author = matches!(self.app, App::Author(_));
        let api = if author { "/author" } else { "/mcp" };
        if req.uri().path() == api || (!author && req.uri().path()=="/reconcile") {
            return None;
        }
        let (mime, body) = match (req.method().as_str(), req.uri().path()) {
            ("GET", "/") if author => ("text/html; charset=utf-8", include_str!("author.html")),
            ("GET", "/author.js") if author => {
                ("text/javascript; charset=utf-8", concat!(include_str!("graph.js"), include_str!("author.js"), include_str!("assist.js")))
            }
            ("GET", "/") => ("text/html; charset=utf-8", include_str!("explorer.html")),
            ("GET", "/explorer.js") if matches!(self.app, App::Preview(_)) => {
                ("text/javascript; charset=utf-8", concat!("'use strict'; document.body.dataset.preview='true';\n", include_str!("graph.js"), include_str!("explorer.js")))
            }
            ("GET", "/explorer.js") if !author => {
                ("text/javascript; charset=utf-8", concat!(include_str!("graph.js"), include_str!("explorer.js"), include_str!("identities.js")))
            }
            ("GET", "/explorer.css") => ("text/css; charset=utf-8", include_str!("explorer.css")),
            _ => return Some(reply(Status::NOT_FOUND, Value::Null)),
        };
        Some(Response::builder()
            .header("Content-Type", mime)
            .header("Cache-Control", "no-store")
            .header("Referrer-Policy","no-referrer").header("X-Content-Type-Options","nosniff")
            .header("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
            .body(Full::new(Bytes::from_static(body.as_bytes()))).unwrap())
    }
}
