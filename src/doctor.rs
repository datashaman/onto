//! Static diagnostics by default. Connected checks never initialize a store.
use super::*;
use sqlx::{Connection, PgConnection};
use std::{env, path::Path, time::Duration};

const LIMIT: Duration = Duration::from_secs(5);

async fn edits(options: sqlx::postgres::PgConnectOptions, shared: bool, active: Option<&str>) -> Result<Option<String>> {
    let mut db = PgConnection::connect_with(&options).await?;
    let mut tx = db.begin_with("BEGIN READ ONLY").await?;
    let tables = if shared {
        vec!["onto_policy", "onto_audit", "onto_approvals", "onto_versions", "onto_edits", "onto_current_edits"]
    } else {
        vec!["edits", "current_edits"]
    };
    let (present, owned, create): (i64, bool, bool) = sqlx::query_as(
        "SELECT count(c.oid), coalesce(bool_and(pg_catalog.pg_has_role(c.relowner,'USAGE')), false),
                coalesce(pg_catalog.has_schema_privilege(pg_catalog.current_schema(), 'CREATE'), false)
         FROM pg_catalog.unnest($1::text[]) AS t
         LEFT JOIN pg_catalog.pg_class c ON c.oid=pg_catalog.to_regclass(t) AND c.relkind IN ('r','p')",
    ).bind(&tables)
    .fetch_one(&mut *tx)
    .await?;
    let hint = if shared && !create {
        Some("Check the edit role search path and CREATE privilege on its private schema")
    } else if shared && present == 0 {
        Some("No shared edit tables found. Verify DATABASE_URL and search path. For a new store start onto serve once")
    } else if present != tables.len() as i64 {
        Some("Incomplete edit schema. Check the search path and migration history before starting a writer")
    } else if shared && !owned {
        Some("Use the edit table owner role for startup migrations")
    } else if shared && let Some(column) = incompatible_column(&mut tx).await? {
        return Ok(Some(format!("Missing or incompatible {column}. Check edit store migrations")));
    } else if let Some(revision) = active && !security::active_policy(&mut tx, revision).await? {
        Some("Configured ontology.yaml differs from the active policy. Check ONTO_DIR and reload status")
    } else {
        None
    };
    tx.commit().await?;
    Ok(hint.map(str::to_owned))
}

// Check the shared startup schema without reading rows or attempting DDL.
async fn incompatible_column(db: &mut PgConnection) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "WITH required(tbl, ty, fields) AS (VALUES
            ('onto_policy','bool','singleton'), ('onto_policy','bytea','digest'), ('onto_policy','text','generation'),
            ('onto_versions','text','dataset tenant object key initial version'),
            ('onto_audit','timestamptz','ts'), ('onto_audit','jsonb','context'),
            ('onto_audit','text','operation outcome'), ('onto_audit','text[]','identifiers'),
            ('onto_edits','int8','id'), ('onto_edits','timestamptz','ts'), ('onto_edits','int4','writer_version'),
            ('onto_edits','text','dataset tenant object key action reason retry payload'),
            ('onto_edits','jsonb','context before after'),
            ('onto_current_edits','text','dataset tenant object key field'),
            ('onto_current_edits','jsonb','value'), ('onto_current_edits','int8','edit_id'),
            ('onto_approvals','text','id dataset tenant generation retry status receipt cause provider_key provider_ref'),
            ('onto_approvals','jsonb','proposal reviewer'), ('onto_approvals','bool','requires_review'),
            ('onto_approvals','timestamptz','created_at expires_at decided_at'))
         SELECT tbl || '.' || field FROM required
         CROSS JOIN pg_catalog.unnest(pg_catalog.string_to_array(fields,' ')) AS f(field)
         WHERE NOT EXISTS (SELECT FROM pg_catalog.pg_attribute
             WHERE attrelid=pg_catalog.to_regclass(tbl) AND attname=field AND NOT attisdropped
               AND atttypid=pg_catalog.to_regtype('pg_catalog.' || ty))
         ORDER BY tbl, field LIMIT 1"
    ).fetch_optional(db).await?)
}

async fn probe(addr: std::net::SocketAddr, path: &str) -> Result<&'static str> {
    let status = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LIMIT)
        .build()?
        .get(format!("http://{addr}/{path}"))
        .send()
        .await?
        .status();
    Ok(match status.as_u16() {
        200 => "ready",
        404 => "probe missing, check server version",
        503 => "service unavailable, check reload and edit database",
        _ => "unexpected response, check listener",
    })
}

async fn invalid_acls(o: &Ontology, name: &str, ob: &Object, key: &str) -> Result<usize> {
    let path = ob.source.as_deref().ok_or("missing source")?;
    if Connector::of(path) == Connector::Postgres {
        // Check the shared reader privileges and exact column type before reading values.
        serve::validate_source(o, name, ob).await?;
        return postgres::invalid_acls(path, key).await;
    }
    let ctx = new_ctx();
    register_source(&ctx, "src", path, ob.json()).await?;
    let df = ctx.table("src").await?;
    if !df.schema().field_with_unqualified_name(key)?.data_type().is_string() {
        return Err("expected text ACL".into());
    }
    let mut stream = df.select([cast(col(Column::from_name(key)), DataType::Utf8)])?.execute_stream().await?;
    let mut invalid = 0;
    while let Some(batch) = stream.try_next().await? {
        invalid += batch.column(0).as_string::<i32>().iter().flatten()
            .filter(|s| security::readers(s).is_none()).count();
    }
    Ok(invalid)
}

pub async fn run(args: &[&str]) -> Result<bool> {
    let preflight = args == ["--preflight"];
    let connect = match args {
        [] => false,
        ["--connect" | "--preflight" | "--data"] => true,
        _ => return Err("usage: onto doctor [--connect|--preflight|--data]".into()),
    };
    let dir = env::var_os("ONTO_DIR").unwrap_or_else(|| ".".into());
    let dir = Path::new(&dir);
    if !dir.join("onto.tests.yaml").is_file() {
        println!("WARN policy tests missing. Add onto.tests.yaml")
    }
    let Ok(o) = std::fs::read_to_string(dir.join("ontology.yaml")).map_err(Into::into).and_then(|s| load_with(&s, |p| read_sql(dir,p))) else {
        println!("FAIL ontology.yaml. Check ONTO_DIR, YAML and policy references.\nSKIP dependent checks");
        return Ok(true);
    };
    if args == ["--data"] {
        if o.security.is_none() { return Err("--data requires a shared project".into()); }
        std::env::set_current_dir(dir)?;
        let mut checked = false;
        let mut failed = false;
        for (name, ob) in &o.objects {
            let Some(key) = &ob.source_acl else { continue };
            checked = true;
            match invalid_acls(&o, name, ob, key).await {
                Ok(0) => println!("PASS {name} source_acl"),
                Ok(n) => {
                    println!("FAIL {name} source_acl invalid_rows={n}");
                    failed = true;
                }
                Err(_) => {
                    println!("FAIL {name} source_acl scan unavailable");
                    failed = true;
                }
            }
        }
        if !checked { println!("SKIP no source_acl columns configured"); }
        return Ok(failed);
    }
    if preflight && o.security.is_none() {
        return Err("--preflight requires a shared project".into());
    }
    println!("PASS ontology.yaml and Cedar policies");
    let mut failed = false;
    let mut check = |ok: bool, label: &str, hint: &str| {
        if ok {
            println!("PASS {label}")
        } else {
            failed = true;
            println!("FAIL {label}. {hint}")
        }
    };
    if !connect {
        println!("SKIP connectivity. Use --connect only for a trusted project")
    }
    if connect && o.objects.values().any(|ob| ob.source.as_deref().is_some_and(|p| Connector::of(p) == Connector::Sheet)) {
        let objects = o.objects.iter().map(|(n, ob)| (n.as_str(), ob));
        match tokio::time::timeout(LIMIT, sheet::batches(dir, objects)).await {
            Ok(Ok(_)) => check(true, "spreadsheet columns and keys", ""),
            Ok(Err(e)) => check(false, "spreadsheet sources", &e.to_string()),
            Err(_) => check(false, "spreadsheet sources", "Check connection and workbook size"),
        }
    }
    if connect && let Err(e) = rest::selected(&o, true,None,false).await {
        check(false, "HTTP sources", &e.to_string());
    }
    let skip_s3 = !preflight && o.objects.values().any(|ob| ob.source.as_deref().is_some_and(|p| Connector::of(p) == Connector::S3));
    for (name, ob) in &o.objects {
        let Some(path) = &ob.source else { continue };
        let connector = Connector::of(path);
        if connector.typed() { continue; }
        if connector == Connector::S3 {
            if skip_s3 { println!("SKIP {name} S3 connectivity"); }
            continue;
        }
        if connector == Connector::Relational {
            if connect {
                let result = tokio::time::timeout(LIMIT, relational::table(dir, path, ob)).await;
                check(matches!(result, Ok(Ok(_))), &format!("{name} schema"),
                      "Check source path, alias, TLS, read-only grants, primary key and columns");
            }
        } else if let Ok((alias, _, _)) = postgres::source(path) {
            let shared = o.security.is_some();
            let label = format!("{name} {}_DATABASE_URL", alias.to_ascii_uppercase());
            let valid = postgres::source_options(alias, shared).is_ok();
            check(valid, &label, "Check URL, TLS settings and separate shared database names");
            if connect && valid && (!shared || skip_s3) {
                let result = tokio::time::timeout(LIMIT, async {
                    if shared {
                        serve::validate_source(&o, name, ob).await?;
                    } else {
                        postgres::table(path, ob, true, &[], &[], None).await?;
                    }
                    Result::Ok(())
                }).await;
                check(
                    matches!(result, Ok(Ok(_))),
                    &format!("{name} schema"),
                    "Check connection, columns, rules and read-only privileges",
                );
            } else if connect && !valid {
                println!("SKIP {name} schema")
            }
        } else {
            let local = dir.join(path);
            let ok = if path.ends_with('/') {
                local.read_dir().is_ok()
            } else {
                local.is_file() && std::fs::File::open(local).is_ok()
            };
            check(ok, &format!("{name} local source"), "Check path and read permissions");
        }
    }
    if let Some(s) = &o.security {
        for var in ["ONTO_OAUTH_CLIENT_ID", "ONTO_OAUTH_CLIENT_SECRET"] {
            check(env::var(var).is_ok_and(|v| !v.trim().is_empty()), var, "Set the introspection credential");
        }
        if let Some(path) = env::var_os("ONTO_OAUTH_CA") {
            check(
                std::fs::read(dir.join(path))
                    .is_ok_and(|pem| reqwest::Certificate::from_pem_bundle(&pem).is_ok_and(|v| !v.is_empty())),
                "ONTO_OAUTH_CA",
                "Check the PEM bundle",
            );
        }
        println!("SKIP OAuth introspection");
        if s.assignments.is_empty() {
            println!("WARN no shared assignments. Assign a subject and client")
        }
        for (name, a) in &o.actions {
            if let Some(policy) = &a.approval {
                let requesters: Vec<_> = s.assignments.iter().filter(|r| a.purposes.contains(&r.purpose)).collect();
                if requesters.is_empty() {
                    println!("WARN {name} has no assigned requester")
                }
                if requesters.iter().any(|r| {
                    !s.assignments
                        .iter()
                        .any(|v| v.tenant == r.tenant && v.subject != r.subject && v.purpose == policy.purpose)
                }) {
                    println!("WARN {name} needs a distinct reviewer in each requester tenant")
                }
            }
        }
        if o.actions.values().any(|a| a.execute.is_some()) {
            check(refunds::Stripe::load().is_ok(), "ONTO_STRIPE_TEST_KEY", "Configure a Stripe test credential");
            println!("SKIP Stripe connectivity")
        }
        if let Err(key) = serve::limits::load() {
            check(false, key, "Use a decimal integer in the documented service range");
        }
        let addr = serve::listen_address();
        check(addr.is_ok(), "ONTO_LISTEN", "Use a loopback socket address");
        if connect && addr.is_err() {
            println!("SKIP private health probes")
        }
        if connect && !preflight && let Ok(addr) = addr {
            for path in ["livez", "readyz"] {
                let result = probe(addr, path).await.unwrap_or("unreachable, check ONTO_LISTEN and service process");
                check(result == "ready", path, result);
            }
        }
    }
    let shared = o.security.is_some();
    if shared || env::var_os("DATABASE_URL").is_some() {
        let options = if shared {
            security::edit_options()
        } else {
            env::var("DATABASE_URL").map_err(Into::into).and_then(|v| Ok(v.parse()?))
        };
        check(options.is_ok(), "DATABASE_URL", "Check the PostgreSQL URL and shared TLS or socket settings");
        if connect {
            match options {
                Ok(opts) => {
                    let active = (shared && !preflight).then_some(o.revision.as_str());
                    let hint = match tokio::time::timeout(LIMIT, edits(opts, shared, active)).await {
                        Ok(Ok(result)) => result,
                        Ok(Err(_)) => Some("Check connectivity, authentication, TLS and catalog access".into()),
                        Err(_) => Some("Connection or catalog check exceeded five seconds".into()),
                    };
                    check(hint.is_none(), "edit database", hint.as_deref().unwrap_or_default());
                }
                Err(_) => println!("SKIP edit database"),
            }
        }
    }
    if shared && connect {
        // Match the service's working directory for relative credential and source paths.
        std::env::set_current_dir(dir)?;
        check(serve::credentials(&o).is_ok(), "activation credentials", "Check OAuth, CA and action credentials");
        if skip_s3 {
            println!("SKIP candidate plan with S3 sources. Use --preflight on a trusted project");
        } else {
            match tokio::time::timeout(LIMIT, serve::candidate_plan(&o)).await {
                Ok(Ok(())) => check(true, "candidate plan", ""),
                Ok(Err(reason)) => check(false, &reason, "Candidate cannot activate"),
                Err(_) => check(false, "candidate plan", "Planning exceeded five seconds"),
            }
        }
    }
    Ok(failed)
}
