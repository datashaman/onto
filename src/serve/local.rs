use super::*;
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
};

pub(super) struct Local {
    pub server: mcp::OntoMcp,
    authority: String,
    origin: String,
    bearer: String,
    _directory: tempfile::TempDir,
}

impl Local {
    pub async fn open(purpose: Option<&str>, addr: SocketAddr) -> Result<(Self, TcpListener)> {
        let yaml = fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml, check ONTO_DIR")?;
        let o = load(&yaml).map_err(|_| "invalid ontology.yaml, run onto doctor")?;
        if o.security.is_some() {
            return Err("shared projects require onto serve with OAuth and tenant assignments".into());
        }
        let purpose = match purpose {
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
            .map_err(|_| "cannot validate sources or rules, run onto doctor --connect")?;
        let listener =
            TcpListener::bind(addr).await.map_err(|_| "cannot bind ONTO_LISTEN, check address and port availability")?;
        let addr = listener.local_addr()?;
        let backend = if std::env::var_os("DATABASE_URL").is_some() { "PostgreSQL" } else { "local SQLite" };
        eprintln!("Opening {backend} edit store");
        let pool = storage::open().await.map_err(|_| "cannot open edit store, check DATABASE_URL or .onto permissions")?;
        let user = std::env::var("USER").unwrap_or_else(|_| "unknown".into());
        let mut server = mcp::OntoMcp::new(o, pool, &user, &purpose);
        server.local_http = true;
        let tools = server.tools().await.map_err(|_| "cannot load tool schemas, check sources")?;
        let names = tools.iter().map(|t| t.name.as_ref()).collect::<Vec<&str>>();
        let writes = if names.iter().any(|n| n.starts_with("act_")) { "enabled" } else { "disabled" };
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
        Ok((Self { server, authority: addr.to_string(), origin, bearer: token, _directory: directory }, listener))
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
        if req.uri().path() == "/mcp" {
            return None;
        }
        let (mime, body) = match (req.method().as_str(), req.uri().path()) {
            ("GET", "/") => ("text/html; charset=utf-8", include_str!("explorer.html")),
            ("GET", "/explorer.js") => ("text/javascript; charset=utf-8", include_str!("explorer.js")),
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
