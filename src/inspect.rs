//! Offline walkthrough and a read-only, tenant-scoped operator report.
use super::*;
use chrono::Utc;
use sha2::{Digest, Sha256};
use std::{io::IsTerminal, path::Path};

const SIM: &str = "Simulation · synthetic data · no money moves";
type Rows = Vec<(i64, Vec<String>)>;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn table(html: &mut String, title: &str, headers: &[&str], rows: &Rows, events: &Rows) {
    let total = rows.first().map_or(0, |r| r.0);
    html.push_str(&format!("<h2>{title}</h2>"));
    if rows.is_empty() {
        html.push_str("<p>No entries.</p>");
        return;
    }
    if total > rows.len() as i64 {
        html.push_str("<strong>Truncated to newest 100.</strong>");
    }
    html.push_str(&format!("<div tabindex=0><table><caption>{} of {total}</caption><thead><tr>", rows.len()));
    for h in headers {
        html.push_str(&format!("<th scope=col>{h}</th>"));
    }
    html.push_str("</tr></thead><tbody>");
    for (i, (_, row)) in rows.iter().enumerate() {
        if title == "Activity" {
            html.push_str(&format!("<tr id=e{i}>"));
        } else {
            html.push_str("<tr>");
        }
        for (h, v) in headers.iter().zip(row) {
            let mut text = escape(v);
            if *h == "Approval" && title != "Activity" {
                text = match events.iter().position(|(_, e)| e[4] == *v) {
                    Some(j) => format!("<a href='#e{j}'>{text}</a>"),
                    None => format!("{text} (trace outside view)"),
                };
            }
            html.push_str(&format!("<td>{text}</td>"));
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div>");
    if title != "Activity" {
        html.push_str("<p>Review with <code>onto approvals show &lt;approval-id&gt;</code></p>");
    }
}

fn report(path: &str, cfg: &str, o: &Ontology, tenant: &str, queues: [Rows; 2], events: Rows, demo: bool) -> Result<()> {
    let sec = o.security.as_ref().unwrap();
    let dataset = escape(&sec.dataset);
    let label = if demo { SIM } else { "Sensitive operator snapshot" };
    let mut html = format!(
        r#"<!doctype html><html lang=en><meta charset=utf-8>
<meta name=viewport content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>Onto · {dataset}</title><style>
body{{margin:auto;padding:4vw;max-width:72rem;background:#f5f7fa;color:#152942;font:1rem/1.55 system-ui;overflow-wrap:anywhere}}
div{{overflow:auto}}table{{width:100%;border-collapse:collapse;background:white}}th,td,summary{{text-align:left;padding:.7rem;border-bottom:1px solid #cad5df;min-width:8rem}}
th,summary{{background:#133653;color:white}}summary{{cursor:pointer}}details{{margin:.5rem 0}}tr:target{{background:#fff0be}}a{{color:#005789}}caption{{text-align:left}}
</style><main><strong>{label}</strong><h1>{dataset} / {}</h1><p>{} UTC · Local policy SHA-256 <code>{}</code></p>
<h2>Permissions</h2><p>Local grants only. Active service revision and individual row access may differ.</p>"#,
        escape(tenant),
        Utc::now().format("%F %T"),
        Sha256::digest(cfg).iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    for (purpose, p) in &o.purposes {
        if !sec.assignments.iter().any(|a| a.tenant == tenant && a.purpose == *purpose) {
            continue;
        }
        html.push_str(&format!("<details><summary>{}</summary>", escape(purpose)));
        for (obj, ob) in &o.objects {
            let filter = if p.filters.contains_key(obj) { "subject filter" } else { "no subject filter" };
            let acl = if ob.source_acl.is_some() { " · source ACL" } else { "" };
            html.push_str(&format!("<h3>{} · {filter}{acl}</h3><ul>", escape(obj)));
            for name in ob.properties.keys() {
                let field = format!("{obj}.{name}");
                let grant = operator::grant(o, purpose, &field).map_or("no matching grant", String::as_str);
                html.push_str(&format!(
                    "<li>{} · {} · {}</li>",
                    escape(&field),
                    operator::decision(o, purpose, &field)?.replace('_', " "),
                    escape(grant)
                ));
            }
            for (name, a) in &o.actions {
                if a.on != *obj || !a.purposes.contains(purpose) {
                    continue;
                }
                html.push_str(&format!("<li>Action {}", escape(name)));
                if let Some(r) = &a.approval {
                    html.push_str(&format!(" · conditional review by {}", escape(&r.purpose)));
                }
                if a.execute.is_some() {
                    html.push_str(" · mandatory above 50,000 USD cents");
                }
                html.push_str("</li>");
            }
            html.push_str("</ul>");
        }
        html.push_str("</details>");
    }
    for (name, rows) in ["Pending reviews", "Unsettled executions"].iter().zip(&queues) {
        table(&mut html, name, &["Approval", "Action", "State", "Created UTC", "Deadline UTC"], rows, &events);
    }
    table(&mut html, "Activity", &["UTC", "Operation", "Outcome", "Request", "Approval", "Receipt"], &events, &events);
    let quoted = tenant.replace('\'', "'\\''");
    html.push_str(&format!("<p>Missing events do not prove nothing happened. Trace with <code>onto audit {dataset} '{}' &lt;approval-id&gt;</code></p></main></html>",escape(&quoted)));
    let dest = Path::new(path);
    let mut tmp =
        tempfile::NamedTempFile::new_in(dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    tmp.write_all(html.as_bytes())?;
    tmp.persist_noclobber(dest)?;
    println!("Report saved to {path}");
    Ok(())
}

pub async fn run(dataset: &str, tenant: &str, path: &str) -> Result<()> {
    let dir = std::env::var_os("ONTO_DIR").unwrap_or_else(|| ".".into());
    let cfg = std::fs::read_to_string(Path::new(&dir).join("ontology.yaml"))?;
    let o = load(&cfg)?;
    let sec = o.security.as_ref().ok_or("inspect requires a shared project")?;
    if !sec.assignments.iter().any(|a| a.tenant == tenant) {
        return Err("unknown tenant".into());
    }
    let pool = security::operator_db(sec, dataset, tenant).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    sqlx::query("SET LOCAL TIME ZONE 'UTC'").execute(&mut *tx).await?;
    let mut queues = [Rows::new(), Rows::new()];
    for (i, rows) in queues.iter_mut().enumerate() {
        *rows = sqlx::query_as(
            "SELECT count(*) OVER(), ARRAY[id,proposal->>'action',status,created_at::text,
            expires_at::text || CASE WHEN expires_at<=now() THEN ' (elapsed)' ELSE '' END]
            FROM onto_approvals WHERE dataset=$1 AND tenant=$2 AND
            CASE WHEN $3 THEN status='pending' ELSE status IN ('pending_reconciliation','requires_action') END
            ORDER BY created_at DESC,id LIMIT 100",
        )
        .bind(dataset)
        .bind(tenant)
        .bind(i == 0)
        .fetch_all(&mut *tx)
        .await?;
    }
    let mut events: Rows = sqlx::query_as(
        "SELECT count(*) OVER(), ARRAY[ts::text,operation,outcome,
        coalesce(context->>'request_id',''),coalesce(context->>'approval_id',''),coalesce(context->>'receipt','')]
        FROM onto_audit WHERE context->>'dataset'=$1 AND context->>'tenant'=$2 ORDER BY ts DESC,context->>'request_id' LIMIT 100",
    )
        .bind(dataset).bind(tenant).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    events.reverse();
    report(path, &cfg, &o, tenant, queues, events, false)
}

fn ask(prompt: &str, options: &[&str]) -> Result<String> {
    loop {
        print!("{prompt} [{}] ", options.join("/"));
        std::io::stdout().flush()?;
        let mut input = String::new();
        if std::io::stdin().read_line(&mut input)? == 0 {
            return Ok("quit".into());
        }
        if options.contains(&input.trim()) {
            return Ok(input.trim().into());
        }
        println!("Choose one of the listed answers.");
    }
}

pub async fn demo(output: Option<&str>) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        return Err("interactive terminal required. Try onto demo".into());
    }
    println!("{SIM}\nYou play two roles. Shared deployments authenticate separate people.");
    let cfg = include_str!("../examples/refunds/ontology.yaml");
    let o = load(cfg)?;
    if operator::decision(&o, "support", "Charge.customer")? != "denied" {
        return Err("unexpected customer access".into());
    }
    let df = new_ctx().sql("SELECT 'ch_demo' AS id, 80000 AS amount, 0 AS refunded, 'usd' AS currency").await?;
    let args = json!({"amount":60000,"currency":"usd"});
    let reason = "Duplicate charge";
    let decision =
        validate(&o, Input::Fixture(df), "alice", "support", "Refund", "ch_demo", args.as_object().unwrap(), reason).await?;
    if !matches!(decision, Validation::Accepted(_, _, true)) {
        return Err("expected finance approval".into());
    }
    println!(
        "Support agent Alice · ch_demo · $800.00 captured · $0.00 refunded\nCharge.customer denied · no matching grant"
    );
    println!(
        "preview_Refund ch_demo {args} · {reason}\nAvailable $800.00 → $200.00 after refund. Above 50,000 USD cents requires finance."
    );
    if ask("Support · submit?", &["submit", "quit"])? == "quit" {
        println!("No request submitted.");
        return Ok(());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let created = Utc::now();
    let mut events = Rows::new();
    let mut record = |operation: &str, status: &str, receipt: &str| {
        events.push((
            0,
            vec![
                Utc::now().to_rfc3339(),
                operation.into(),
                status.into(),
                uuid::Uuid::new_v4().to_string(),
                id.clone(),
                receipt.into(),
            ],
        ));
        println!("{operation} · {status} · {id} {receipt}");
    };
    record("act_Refund", "pending", "");
    println!(
        "Support cannot self-approve. No refund yet.\nFinance reviewer Priya · Alice requests $600.00 on ch_demo · {reason}"
    );
    let mut provider = Vec::new();
    match ask("Finance · decide", &["approve", "reject", "quit"])?.as_str() {
        "approve" => {
            record("finance", "approved", "");
            provider.push((id.clone(), "receipt_demo"));
            println!("Provider response lost. A fresh retry key could duplicate the refund.");
            record("dispatch", "pending_reconciliation", "");
            if ask("Finance · look up the original ID?", &["reconcile", "quit"])? == "reconcile" {
                let [(marker, receipt)] = provider.as_slice() else { return Err("ambiguous refund".into()) };
                if marker != &id {
                    return Err("wrong refund".into());
                }
                record("reconcile", "refunded", receipt);
            }
        }
        "reject" => record("finance", "rejected", ""),
        _ => (),
    }
    let count = events.len() as i64;
    println!("\n{SIM} · {id}");
    for (n, row) in &mut events {
        *n = count;
        println!("{} · {} · {} {}", row[0], row[1], row[2], row[5]);
    }
    let state = &events.last().unwrap().1[2];
    println!(
        "Final status {state} · provider writes: {}\nShared project: onto inspect refunds north --output review.html",
        provider.len()
    );
    let mut queues = [Rows::new(), Rows::new()];
    if matches!(state.as_str(), "pending" | "pending_reconciliation") {
        println!("Unresolved simulation. No state retained.");
        queues[usize::from(state != "pending")].push((
            1,
            vec![
                id,
                "Refund".into(),
                state.clone(),
                created.to_rfc3339(),
                (created + chrono::Duration::days(1)).to_rfc3339(),
            ],
        ));
    }
    if let Some(path) = output {
        report(path, cfg, &o, "north", queues, events, true)?
    }
    Ok(())
}
