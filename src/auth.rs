//! Operator-only Google Sheets login. No OAuth endpoint comes from the project or client JSON.
use super::*;
use keyring::Entry;
use std::{
    fs::File,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
mod browser;
pub mod headless;
#[cfg(test)]
mod tests;

const SERVICE: &str = "org.datashaman.onto.google";
#[cfg(target_os = "linux")]
static UNATTENDED: AtomicBool = AtomicBool::new(false);

// A refresh runs in its own CLI process. Never ask a desktop user to unlock a scheduled job.
pub fn unattended() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "Security", kind = "framework")]
        unsafe extern "C" { fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> i32; }
        // SAFETY: Security.framework takes a Boolean by value. Disable UI for this process only.
        if unsafe { SecKeychainSetUserInteractionAllowed(0) } != 0 { return Err(STORE.into()); }
    }
    #[cfg(target_os = "linux")]
    UNATTENDED.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(target_os = "linux")]
fn unlocked(next: Option<&Grant>) -> Result<Option<Grant>> {
    use dbus_secret_service::{EncryptionType, SecretService};
    let service = SecretService::connect(EncryptionType::Dh).map_err(|_| STORE)?;
    let items = service.search_items([("service", SERVICE), ("username", "sheets"), ("target", "default")].into())
        .map_err(|_| STORE)?;
    if !items.locked.is_empty() { return Err(STORE.into()); }
    let [item] = items.unlocked.as_slice() else { return Err(LOGIN.into()) };
    if let Some(grant) = next {
        item.set_secret(&serde_json::to_vec(grant)?, "text/plain").map_err(|_| STORE)?;
    }
    Ok(Some(serde_json::from_slice(&item.get_secret().map_err(|_| STORE)?).map_err(|_| LOGIN)?))
}

const SCOPE: &str = "https://www.googleapis.com/auth/spreadsheets.readonly";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const CLIENT: &str = "Install a Google Desktop app client at ~/.config/onto/google-client.json with chmod 600";
const STORE: &str = "Google secure storage unavailable. Unlock Keychain or Linux Secret Service";
const LOGIN: &str =
    "Google sign-in required. Run onto auth login google. External apps in Testing can expire after seven days";
const CHANGED: &str = "Google login changed. Restart Onto before reading Sheets";
const INVALID: &str = "Invalid Google token response";

struct Desktop {
    id: String,
    secret: String,
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())
}

fn desktop(path: &Path) -> Result<Desktop> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| CLIENT)?;
    let m = file.metadata().map_err(|_| CLIENT)?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 || m.len() > 65536 {
        return Err(CLIENT.into());
    }
    let serve::Unique(doc) = serde_json::from_reader(file.take(65537)).map_err(|_| CLIENT)?;
    let field = |key: &str| {
        doc["installed"][key]
            .as_str()
            .filter(|s| valid(s))
            .map(String::from)
            .ok_or(CLIENT)
    };
    if doc.get("web").is_some() || doc.get("type").is_some() {
        return Err(CLIENT.into());
    }
    Ok(Desktop {
        id: field("client_id")?,
        secret: field("client_secret")?,
    })
}

#[derive(Clone, serde::Serialize, Deserialize, PartialEq)]
struct Grant {
    client: String,
    generation: String,
    refresh: String,
}

#[derive(Clone)]
struct Vault {
    home: PathBuf,
    entry: Arc<Entry>,
}
impl Vault {
    fn open() -> Result<Self> {
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err(STORE.into());
        }
        let home = std::env::home_dir().filter(|p| p.is_absolute()).ok_or(CLIENT)?;
        let entry = Entry::new(SERVICE, "sheets").map_err(|_| STORE)?;
        Ok(Self {
            home,
            entry: Arc::new(entry),
        })
    }
    fn client(&self) -> Result<Desktop> {
        desktop(&self.home.join(".config/onto/google-client.json"))
    }
    fn read(&self) -> Result<Option<Grant>> {
        #[cfg(target_os = "linux")]
        if UNATTENDED.load(Ordering::Relaxed) { return unlocked(None); }
        match self.entry.get_password() {
            Ok(s) => Ok(Some(serde_json::from_str(&s).map_err(|_| LOGIN)?)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(STORE.into()),
        }
    }
    // Serialize mutations across processes, including the compare before saving a rotated token.
    fn update(&self, expected: Option<&Grant>, next: Option<&Grant>) -> Result<()> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.home.join(".onto-google.lock"))
            .map_err(|_| STORE)?;
        lock.lock().map_err(|_| STORE)?;
        if expected.is_some() && self.read()?.as_ref() != expected {
            return Err(CHANGED.into());
        }
        #[cfg(target_os = "linux")]
        if UNATTENDED.load(Ordering::Relaxed) {
            return if unlocked(next)?.as_ref() == next { Ok(()) } else { Err(STORE.into()) };
        }
        if let Some(grant) = next {
            self.entry
                .set_password(&serde_json::to_string(grant)?)
                .map_err(|_| STORE)?;
        } else if let Err(e) = self.entry.delete_credential()
            && !matches!(e, keyring::Error::NoEntry)
        {
            return Err(STORE.into());
        }
        if self.read()?.as_ref() != next {
            return Err(STORE.into());
        }
        Ok(())
    }
}

struct Access {
    token: String,
    expires: Instant,
}
struct Reply {
    access: Access,
    refresh: Option<String>,
}

impl Desktop {
    async fn exchange(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Option<Reply>> {
        let mut form = vec![("client_id", self.id.as_str()), ("client_secret", self.secret.as_str())];
        form.extend_from_slice(params);
        let failed = "Google token request failed. Check connectivity and client setup";
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| failed)?;
        let mut res = client.post(endpoint).form(&form).send().await.map_err(|_| failed)?;
        let mut buf = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| failed)? {
            if buf.len() + chunk.len() > 65536 {
                return Err(INVALID.into());
            }
            buf.extend_from_slice(&chunk);
        }
        let serve::Unique(v) = serde_json::from_slice(&buf).map_err(|_| INVALID)?;
        if res.status() == 400 && v["error"] == "invalid_grant" {
            return Ok(None);
        }
        if res.status() != 200 {
            return Err(failed.into());
        }
        let login = params.contains(&("grant_type", "authorization_code"));
        if !v["token_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            || ((login || v.get("scope").is_some()) && v["scope"] != SCOPE)
        {
            return Err(INVALID.into());
        }
        let token = |k: &str| v[k].as_str().filter(|s| valid(s)).map(String::from).ok_or(INVALID);
        let refresh = if login || v.get("refresh_token").is_some() {
            Some(token("refresh_token")?)
        } else {
            None
        };
        let ttl = v["expires_in"].as_u64().filter(|n| *n > 0).ok_or(INVALID)?;
        let expires = Instant::now().checked_add(Duration::from_secs(ttl)).ok_or(INVALID)?;
        Ok(Some(Reply {
            access: Access {
                token: token("access_token")?,
                expires,
            },
            refresh,
        }))
    }
}

pub async fn run(cmd: &str) -> Result<()> {
    let vault = Vault::open()?;
    match cmd {
        "logout" => {
            vault.update(None, None)?;
            println!(
                "Signed out locally. External tokens and Google consent remain. Revoke at https://myaccount.google.com/connections"
            );
        }
        "status" => {
            println!(
                "Local status only. Google and spreadsheet permissions unchecked. Use onto doctor --connect for access."
            );
            let client = vault.client()?;
            let grant = vault.read()?.ok_or("Signed out. Run onto auth login google")?;
            if grant.client != client.id {
                return Err("Google client changed. Run onto auth login google".into());
            }
            if !valid(&grant.refresh) {
                return Err(LOGIN.into());
            }
            println!("Google Sheets login ready");
        }
        "login" => {
            let client = vault.client()?;
            vault.read()?;
            eprintln!(
                "Google Sheets read-only access covers every spreadsheet this account can read. Choose a dedicated viewer in your browser."
            );
            let flow = browser::authorize(&client.id).await?;
            let reply = client
                .exchange(
                    TOKEN,
                    &[
                        ("grant_type", "authorization_code"),
                        ("code", &flow.code),
                        ("redirect_uri", &flow.redirect),
                        ("code_verifier", &flow.verifier),
                    ],
                )
                .await?
                .ok_or("Google authorization expired. Retry login")?;
            vault.update(
                None,
                Some(&Grant {
                    client: client.id,
                    generation: uuid::Uuid::new_v4().to_string(),
                    refresh: reply.refresh.ok_or(INVALID)?,
                }),
            )?;
            println!("Google Sheets login saved. Restart any running Onto servers.");
        }
        _ => return Err("usage: onto auth <login|status|logout> google".into()),
    }
    Ok(())
}

#[derive(Default)]
struct Session {
    generation: Option<String>,
    access: Option<Access>,
}
static SESSION: Mutex<Session> = Mutex::const_new(Session {
    generation: None,
    access: None,
});

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|_| STORE)?
}

impl Session {
    async fn token(&mut self, vault: Vault, endpoint: &str, rejected: Option<&str>) -> Result<String> {
        let store = vault.clone();
        let loaded = blocking(move || Ok((store.client()?, store.read()?.ok_or(LOGIN)?))).await;
        if loaded.is_err() {
            self.access = None;
        }
        let (client, grant) = loaded?;
        if client.id != grant.client || !valid(&grant.refresh) {
            self.access = None;
            return Err(LOGIN.into());
        }
        if self.generation.get_or_insert_with(|| grant.generation.clone()) != &grant.generation {
            self.access = None;
            return Err(CHANGED.into());
        }
        if let Some(access) = &self.access
            && Some(access.token.as_str()) != rejected
            && access.expires > Instant::now() + Duration::from_secs(60)
        {
            return Ok(access.token.clone());
        }
        self.access = None;
        let reply = client
            .exchange(
                endpoint,
                &[("grant_type", "refresh_token"), ("refresh_token", &grant.refresh)],
            )
            .await?;
        let reply = blocking(move || {
            let mut next = grant.clone();
            match &reply {
                None => next.refresh.clear(),
                Some(r) => {
                    if let Some(t) = &r.refresh {
                        next.refresh.clone_from(t)
                    }
                }
            }
            if next != grant {
                vault.update(Some(&grant), Some(&next))?
            } else if vault.read()?.as_ref() != Some(&grant) {
                return Err(CHANGED.into());
            }
            reply.ok_or_else(|| LOGIN.into())
        })
        .await?;
        let token = reply.access.token.clone();
        self.access = Some(reply.access);
        Ok(token)
    }
}

pub async fn saved(rejected: Option<&str>) -> Result<String> {
    let mut session = SESSION.lock().await;
    session.token(Vault::open()?, TOKEN, rejected).await
}

// Only invalidate the login whose freshly issued token failed.
pub async fn reject<T>(token: &str) -> Result<T> {
    let mut session = SESSION.lock().await;
    if session.access.as_ref().is_some_and(|a| a.token == token) {
        session.access = None;
        let generation = session.generation.clone();
        blocking(move || {
            let vault = Vault::open()?;
            if let Some(grant) = vault.read()?
                && Some(&grant.generation) == generation.as_ref()
            {
                let mut invalid = grant.clone();
                invalid.refresh.clear();
                vault.update(Some(&grant), Some(&invalid))?;
            }
            Ok(())
        })
        .await?;
    }
    Err(LOGIN.into())
}

pub async fn external(var: &str) -> Result<Option<String>> {
    let name = format!("{var}_ACCESS_TOKEN");
    match std::env::var(&name) {
        Ok(s) if valid(&s) => Ok(Some(s)),
        Err(std::env::VarError::NotPresent) => match headless::resolve(&format!("{var}_SHEETS_ACCESS_TOKEN")).await? {
            Some(s) if !valid(&s) => Err(format!("check {name} provider").into()),
            token => Ok(token),
        },
        _ => Err(format!("set {name} to a valid read-only token or unset it for Google login").into()),
    }
}
