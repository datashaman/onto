use super::*;
use reqwest::{Client, StatusCode};
use std::time::Duration;

#[derive(Debug)]
struct Unauthorized;
impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refresh the Google access token and restart Onto")
    }
}
impl std::error::Error for Unauthorized {}

const META: &str = "spreadsheetId,sheets(properties(sheetId,title,hidden,sheetType))";
const DATA: &str = "spreadsheetId,sheets(properties(sheetId,title,hidden,sheetType),merges(startRowIndex,startColumnIndex),data(startRow,startColumn,rowData(values(userEnteredValue,effectiveValue,effectiveFormat(numberFormat(type))))))";

async fn fetch(client: &Client, mut url: reqwest::Url, token: &str, ranges: &[String]) -> Result<Value> {
    url.query_pairs_mut().append_pair("fields", if ranges.is_empty() { META } else { DATA });
    for r in ranges {
        url.query_pairs_mut().append_pair("ranges", r);
    }
    let mut res = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| "Google Sheets unavailable, check connection and timeout")?;
    match res.status() {
        StatusCode::OK => (),
        StatusCode::UNAUTHORIZED => {
            return Err(Unauthorized.into());
        }
        StatusCode::FORBIDDEN => return Err("Google Sheets viewer access forbidden".into()),
        StatusCode::NOT_FOUND => {
            return Err("check spreadsheet ID and viewer permissions".into());
        }
        StatusCode::TOO_MANY_REQUESTS => {
            return Err("Google Sheets quota exceeded, retry later".into());
        }
        _ => return Err("Google Sheets request failed".into()),
    }
    let mut bytes = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|_| "incomplete Google response")? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err("Google response too large".into());
        }
        serve::limits::reserve(chunk.len() * 12)?;
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid Google response".into())
}

fn sheets<'a>(doc: &'a Value, id: &str) -> Result<&'a Vec<Value>> {
    if doc["spreadsheetId"] != id {
        return Err("spreadsheet identity changed".into());
    }
    doc["sheets"].as_array().ok_or_else(|| "missing sheets".into())
}

fn properties(s: &Value) -> Result<(&str, String, bool)> {
    let p = &s["properties"];
    let title = p["title"].as_str().ok_or("missing title")?;
    let id = p["sheetId"].as_u64().filter(|i| *i <= i32::MAX as u64).ok_or("missing tab ID")?;
    Ok((title, id.to_string(), p["sheetType"] == "GRID" && (p.get("hidden").is_none() || p["hidden"] == false)))
}

fn select(meta: &Value, id: &str, selection: &Selection) -> Result<BTreeMap<String, String>> {
    let mut wanted = BTreeMap::new();
    for sheet in sheets(meta, id)? {
        let (name, key, visible) = properties(sheet)?;
        if !selection.wants(name, &key) {
            continue;
        }
        if !visible || ((selection.discovery || selection.guided) && !plain(name)) {
            if selection.discovery {
                eprintln!("Skipped hidden or unsupported tab. Use a visible grid with a plain name.");
            }
            continue;
        }
        if wanted.insert(key, name.into()).is_some() {
            return Err("ambiguous tab ID".into());
        }
    }
    if selection.guided && selection.discovery {
        let names = guide::sources("Worksheets", wanted.values().cloned().collect())?;
        wanted.retain(|_,name| names.contains(name));
    }
    Ok(wanted)
}

fn cell(v: &Value) -> Cell {
    let x = &v["userEnteredValue"];
    if x.is_null() {
        return if v["effectiveValue"].is_null() { Cell::Blank } else { Cell::Invalid("calculated cell") };
    }
    if x.get("formulaValue").is_some() {
        return Cell::Invalid("formula");
    }
    if let Some(s) = x["stringValue"].as_str() {
        return Cell::Literal(DataType::Utf8, s.into());
    }
    if let Some(b) = x["boolValue"].as_bool() {
        return Cell::Literal(DataType::Boolean, b.to_string());
    }
    if let Some(n) = x["numberValue"].as_f64() {
        if matches!(v["effectiveFormat"]["numberFormat"]["type"].as_str(), Some("DATE" | "TIME" | "DATE_TIME")) {
            return Cell::Invalid("date or time");
        }
        return Cell::number(n);
    }
    Cell::Invalid("unsupported cell")
}

fn grid(s: &Value) -> Result<Vec<Vec<Cell>>> {
    let [block] = s["data"].as_array().ok_or("missing grid")?.as_slice() else {
        return Err("unexpected grid count".into());
    };
    if ["startRow", "startColumn"].iter().any(|k| block.get(k).is_some_and(|v| v != 0)) {
        return Err("incomplete grid".into());
    }
    let mut count = 0;
    let mut rows = vec![];
    let mut width = 0;
    let mut height = 0;
    for row in block["rowData"].as_array().ok_or("missing rows")? {
        let cells = match row.get("values") {
            None => &[][..],
            Some(v) => v.as_array().ok_or("invalid row")?.as_slice(),
        };
        count += cells.len().max(1);
        if count > MAX_CELLS {
            return Err("worksheet too large".into());
        }
        serve::limits::reserve(cells.len().max(1) * 64)?;
        let cells: Vec<_> = cells.iter().map(cell).collect();
        if let Some(i) = cells.iter().rposition(|v| !matches!(v, Cell::Blank)) {
            width = width.max(i + 1);
            height = rows.len() + 1;
        }
        rows.push(cells);
    }
    if let Some(merges) = s.get("merges") {
        for m in merges.as_array().ok_or("invalid merges")? {
            if m["startRowIndex"].as_u64().unwrap_or(0) < height as u64
                && m["startColumnIndex"].as_u64().unwrap_or(0) < width as u64
            {
                return Err("merged cells intersect the table".into());
            }
        }
    }
    Ok(rows)
}

fn decode(doc: &Value, id: &str, alias: &str, mut wanted: BTreeMap<String, String>) -> Result<Vec<Tab>> {
    let mut tabs = vec![];
    for s in sheets(doc, id)? {
        let (name, key, visible) = properties(s)?;
        if !visible || wanted.remove(&key).as_deref() != Some(name) {
            return Err("worksheet identity or visibility changed".into());
        }
        tabs.push(Tab { name: name.into(), source: format!("sheets://{alias}/{key}"), rows: grid(s) });
    }
    if !wanted.is_empty() {
        return Err("incomplete Google response".into());
    }
    Ok(tabs)
}

pub(super) async fn read(alias: &str, selection: &Selection<'_>) -> Result<Vec<Tab>> {
    let var = alias.to_ascii_uppercase();
    let id = guide::document(alias).or_else(|| std::env::var(format!("{var}_SPREADSHEET_ID")).ok())
        .filter(|s| valid_id(s))
        .ok_or_else(|| format!("set {var}_SPREADSHEET_ID to a document ID"))?;
    let url = reqwest::Url::parse(&format!("https://sheets.googleapis.com/v4/spreadsheets/{id}"))?;
    if let Some(token) = auth::external(&var).await? {
        return document(alias, selection, &id, &token, url).await;
    }
    let token = auth::saved(None).await.map_err(|e| format!("{e}. Alternatively set {var}_ACCESS_TOKEN"))?;
    saved_document(alias, selection, &id, &token, url, auth::saved(Some(&token))).await
}

async fn saved_document(
    alias: &str, selection: &Selection<'_>, id: &str, token: &str, url: reqwest::Url,
    refresh: impl Future<Output = Result<String>>,
) -> Result<Vec<Tab>> {
    // Retry the entire document so a grid never uses metadata from a failed attempt.
    match document(alias, selection, id, token, url.clone()).await {
        Err(e) if e.is::<Unauthorized>() => (),
        result => return result,
    }
    let fresh = refresh.await?;
    match document(alias, selection, id, &fresh, url).await {
        Err(e) if e.is::<Unauthorized>() => auth::reject(&fresh).await,
        result => result,
    }
}

async fn document(alias: &str, selection: &Selection<'_>, id: &str, token: &str, url: reqwest::Url) -> Result<Vec<Tab>> {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "cannot initialize Google Sheets client")?;
    let meta = fetch(&client, url.clone(), token, &[]).await?;
    let wanted = select(&meta, id, selection)?;
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    let ranges: Vec<_> = wanted.values().map(|n| format!("'{}'", n.replace('\'', "''"))).collect();
    decode(&fetch(&client, url, token, &ranges).await?, id, alias, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unauthorized_restarts_at_metadata_only_once() -> Result<()> {
        use std::io::{BufRead, BufReader};
        let selection = Selection { tabs: vec!["0"], discovery: false, guided: false };
        for failed in [0, 1, 2] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let url = reqwest::Url::parse(&format!("http://{}/", listener.local_addr()?))?;
            let server = std::thread::spawn(move || {
                let mut grid = false;
                let mut refreshed = false;
                for i in 0..4 {
                    let (mut socket, _) = listener.accept().unwrap();
                    let lines: Vec<_> = BufReader::new(&socket).lines().map_while(std::result::Result::ok)
                        .take_while(|l| !l.is_empty()).collect();
                    assert_eq!(lines[0].contains("ranges="), grid);
                    let auth = if refreshed { "fresh" } else { "old" };
                    assert!(lines.iter().any(|l| l.eq_ignore_ascii_case(&format!("authorization: Bearer {auth}"))));
                    let fail = i == failed || failed == 2;
                    let status = if fail { 401 } else { 200 };
                    let body = r#"{"spreadsheetId":"doc","sheets":[{"properties":{"sheetId":0,"title":"Orders","sheetType":"GRID"},"data":[{"rowData":[]}]}]}"#;
                    write!(socket,"HTTP/1.1 {status} response\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                    if fail && refreshed || !fail && grid { break; }
                    refreshed |= fail;
                    grid = !fail;
                }
            });
            let result = saved_document("sales", &selection, "doc", "old", url, async { Ok("fresh".into()) }).await;
            if failed == 2 {
                assert!(result.err().unwrap().to_string().contains("login google"));
            } else {
                assert_eq!(result?.len(), 1);
            }
            server.join().unwrap();
        }
        Ok(())
    }

    #[test]
    fn sheet_identity_and_literal_cells() -> Result<()> {
        let mut doc = json!({"spreadsheetId":"doc","sheets":[{
            "properties":{"sheetId":0,"title":"Orders","sheetType":"GRID"},
            "data":[{"rowData":[
                {"values":[{"userEnteredValue":{"stringValue":"id"}},{"userEnteredValue":{"stringValue":"amount"}}]},
                {"values":[{"userEnteredValue":{"stringValue":"001"}},{"userEnteredValue":{"numberValue":120}}]},
                {},
                {"values":[{"userEnteredValue":{"stringValue":"002"}},{"userEnteredValue":{"numberValue":150}}]}
            ]}]
        }]});
        let selection = Selection { tabs: vec!["0"], discovery: false, guided: false };
        let guided = Selection { tabs: vec!["0"], discovery: false, guided: true };
        let mut multi = doc.clone();
        multi["sheets"].as_array_mut().unwrap().push(json!({"properties":{"title":"Other","sheetId":1,"sheetType":"GRID"}}));
        assert_eq!(select(&multi, "doc", &guided)?, BTreeMap::from([("0".into(), "Orders".into())]));
        multi["sheets"][0]["properties"]["hidden"] = json!(true);
        assert!(select(&multi, "doc", &guided)?.is_empty());
        let wanted = select(&doc, "doc", &selection)?;
        let tab = decode(&doc, "doc", "sales", wanted.clone())?.remove(0);
        assert_eq!(tab.source, "sheets://sales/0");
        let t = Table::parse(tab.rows?, None)?;
        let ob: Object = serde_norway::from_str("key: id\nproperties: {id: {type: text}, amount: {type: integer}}")?;
        let b = t.batch(&ob)?;
        assert_eq!(b.num_rows(), 2);
        assert_eq!(b.column_by_name("id").unwrap().as_string::<i32>().value(0), "001");
        assert_eq!(b.column_by_name("amount").unwrap().data_type(), &DataType::Int64);
        let mut feed = doc.clone();
        for (row, text) in [(0, "updated"), (1, "2026-12-23T10:00:00Z"), (3, "2026-12-23T13:00:00+02:00")] {
            feed["sheets"][0]["data"][0]["rowData"][row]["values"][1] = json!({"userEnteredValue":{"stringValue":text}});
        }
        let tab = decode(&feed, "doc", "sales", wanted.clone())?.remove(0);
        let inventory: Object = serde_norway::from_str("key: id\nproperties: {id: {type: text}, updated: {type: text}}")?;
        let batch = Table::parse(tab.rows?, None)?.batch(&inventory)?;
        let mut latest = status::Latest::default();
        latest.observe(batch.column_by_name("updated").unwrap())?;
        assert_eq!(latest.newest(), Some("2026-12-23T11:00:00Z".parse()?));
        assert!(decode(&doc, "other", "sales", wanted.clone()).is_err());
        doc["sheets"][0]["properties"]["title"] = json!("Renamed");
        assert!(decode(&doc, "doc", "sales", wanted.clone()).is_err());
        assert!(decode(&doc, "doc", "sales", select(&doc, "doc", &selection)?).is_ok());
        doc["sheets"][0]["properties"]["hidden"] = json!(true);
        assert!(select(&doc, "doc", &selection)?.is_empty());
        doc["sheets"][0]["properties"] = json!({"sheetId":42,"title":"Orders","sheetType":"GRID"});
        assert!(decode(&doc, "doc", "sales", wanted).is_err());
        for v in [
            json!({"userEnteredValue":{"formulaValue":"=42"},"effectiveValue":{"numberValue":42}}),
            json!({"effectiveValue":{"errorValue":{}}}),
            json!({"userEnteredValue":{"numberValue":45000},"effectiveFormat":{"numberFormat":{"type":"DATE"}}}),
        ] {
            assert!(matches!(cell(&v), Cell::Invalid(_)));
        }
        Ok(())
    }

    #[tokio::test]
    async fn redact_provider_errors_and_reject_partial_responses() -> Result<()> {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = reqwest::Url::parse(&format!("http://{}/", listener.local_addr()?))?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?;
        let server = std::thread::spawn(move || {
            for code in [401, 403, 429, 302, 200] {
                let (mut conn, _) = listener.accept().unwrap();
                let lines: Vec<_> = BufReader::new(&conn)
                    .lines()
                    .map_while(std::result::Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect();
                assert!(
                    lines[0].starts_with("GET /?fields=")
                        && lines[0].contains("ranges=%27Orders%27")
                        && !lines[0].contains("secret")
                );
                assert!(lines.iter().any(|l| l.eq_ignore_ascii_case("authorization: Bearer secret")));
                write!(conn,"HTTP/1.1 {code} response\r\nConnection: close\r\nLocation: /other\r\nContent-Length: 100\r\n\r\nprivate").unwrap();
            }
        });
        for expected in ["refresh", "viewer", "quota", "failed", "incomplete"] {
            let e = fetch(&client, url.clone(), "secret", &["'Orders'".into()]).await.unwrap_err().to_string();
            assert!(e.contains(expected) && !e.contains("secret") && !e.contains("private"), "{e}");
        }
        server.join().unwrap();
        Ok(())
    }
}
