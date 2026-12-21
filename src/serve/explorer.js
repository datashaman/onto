"use strict";
const el = id => document.getElementById(id);
const text = (id, value) => { el(id).textContent = value; };
const object = el("object"), mode = el("mode");
let token, session, catalog, sequence = 0, attempt = 0;

function add(parent, tag, value) {
  const node = document.createElement(tag);
  node.textContent = value;
  el(parent).append(node);
  return node;
}

async function rpc(method, params = {}) {
  const headers = {"Content-Type":"application/json", Authorization:"Bearer " + token};
  if (session) headers["Mcp-Session-Id"] = session;
  const request = {jsonrpc:"2.0", method, params};
  if (!method.startsWith("notifications/")) request.id = ++sequence;
  const response = await fetch("/mcp", {
    method:"POST", headers, body:JSON.stringify(request), redirect:"error", cache:"no-store"
  });
  if (response.status === 401 || response.status === 403) throw new Error("Access refused. Reconnect with the current token.");
  if (response.status === 429) throw new Error("Server busy. Try again in a moment.");
  if (!response.ok) throw new Error("Request failed. Check the local server.");
  if (method === "initialize") session = response.headers.get("Mcp-Session-Id");
  if (response.status === 202) return;
  const {result, error} = await response.json();
  if (error || result.isError) {
    const limit = error?.data?.["onto/limit"] || result?._meta?.["onto/limit"];
    throw new Error(limit ? "Limit reached (" + limit + "). Request fewer fields or rows." :
      "Read unavailable. Check the key, SQL and permissions.");
  }
  return result;
}

async function call(name, args) {
  const result = await rpc("tools/call", {name, arguments:args});
  return result.content[0].text;
}

function clearRecords() {
  el("records").hidden = true;
  text("rows", "");
  text("range", "");
  el("browse").disabled = false;
}

async function browse(offset) {
  clearRead();
  const current = attempt;
  const {key, table, fields} = catalog[object.value];
  const reason = el("reason").value.trim();
  if (key && fields[key] === "needs justification" && !reason) {
    text("status", "Enter a justification to browse these keys.");
    el("reason").focus();
    return;
  }
  const columns = Object.keys(fields).filter(name => name !== key && fields[name] === "readable").slice(0, 3);
  if (key) columns.unshift(key);
  if (!columns.length) {
    text("status", "Use SQL with a justification to read these fields.");
    return;
  }
  const quote = name => '"' + name.replaceAll('"', '""') + '"';
  const projection = columns.map((name, i) => 'CAST(' + quote(name) + ' AS VARCHAR) AS c' + i);
  const sql = 'SELECT ' + projection.join(", ") + ' FROM ' + quote(table) + ' ORDER BY ' +
    columns.map(name => quote(table) + "." + quote(name)).join(", ") + ' LIMIT 11 OFFSET ' + offset;
  el("browse").disabled = true;
  text("result", "Loading records…");
  try {
    const rows = JSON.parse(await call("query", {sql, format:"json", justification:reason}));
    if (current !== attempt) return;
    text("result", rows.length ? (key ? "Choose a key to open a record." : "No visible key for this object.") : "No rows returned.");
    if (!rows.length && !offset) return;
    const grid = add("rows", "table", "");
    const header = grid.createTHead().insertRow();
    for (const name of columns) {
      const th = document.createElement("th");
      th.textContent = name;
      header.append(th);
    }
    const body = grid.createTBody();
    for (const row of rows.slice(0, 10)) {
      const tr = body.insertRow();
      for (const [i, name] of columns.entries()) {
        const cell = tr.insertCell();
        const value = row["c" + i];
        if (name !== key || !value) { cell.textContent = value ?? "NULL"; continue; }
        const button = document.createElement("button");
        button.textContent = value;
        button.onclick = () => {
          el("key").value = value;
          el("read").requestSubmit();
          el("result").focus();
        };
        cell.append(button);
      }
    }
    el("records").hidden = false;
    text("range", rows.length ? (offset + 1) + "–" + (offset + Math.min(rows.length, 10)) : "No rows");
    el("prev").disabled = !offset;
    el("next").disabled = rows.length <= 10;
    el("prev").onclick = () => browse(offset - 10);
    el("next").onclick = () => browse(offset + 10);
    grid.querySelector("button")?.focus();
  } catch (error) {
    if (current === attempt) { clearRecords(); text("result", "No result."); failure(error); }
  } finally { if (current === attempt) el("browse").disabled = false; }
}

el("browse").onclick = () => browse(0);
el("reason").oninput = clearRead;

function clearRead() {
  clearRecords();
  attempt++;
  text("status", "");
  text("result", "Run a read to see the result.");
  el("run").disabled = false;
}

function chooseMode() {
  clearRead();
  const lookup = mode.value === "get";
  el("browse").hidden = !lookup && !!catalog[object.value].key;
  el("lookup").hidden = el("sql").required = !lookup;
  el("editor").hidden = el("key").required = lookup;
  text("run", lookup ? "Get record" : "Run query");
}

function selectObject() {
  const item = catalog[object.value];
  text("table", "Table · " + item.table);
  text("fields", "");
  text("links", "");
  for (const [field, access] of Object.entries(item.fields)) {
    add("fields", "dt", field);
    add("fields", "dd", field === item.key ? "Key · " + access : access);
  }
  for (const [link, target] of Object.entries(item.links || {})) {
    const button = add("links", "button", link + " → " + target.to);
    button.title = target.join;
    button.onclick = () => { object.value = target.to; selectObject(); object.focus(); };
  }
  if (!el("links").childElementCount) text("links", "No visible links");
  text("keylabel", "Record key" + (item.key ? " · " + item.key : ""));
  el("key").value = el("reason").value = "";
  el("key").placeholder = object.value === "Listing" ? "Try 1" : "Enter a key";
  const columns = Object.keys(item.fields).map(field => '"' + field + '"').join(", ");
  el("sql").value = 'SELECT ' + columns + '\nFROM "' + item.table + '"\nLIMIT 10';
  mode.options[0].disabled = !item.key;
  mode.value = item.key ? "get" : "query";
  chooseMode();
}

function show(description, tools) {
  catalog = description.objects;
  text("purpose", description.purpose);
  text("endpoint", location.origin + "/mcp");
  const names = Object.keys(catalog);
  for (const name of names) object.add(new Option(name, name));
  el("why").hidden = !Object.values(catalog).some(o => Object.values(o.fields).includes("needs justification"));
  const actions = tools.filter(t => t.name.startsWith("act_"));
  text("access", actions.length ? "This page is read-only. Agents using this token can run the actions below." :
    "Read-only access for this page and connected agents.");
  el("actions").hidden = !actions.length;
  if (actions.length) add("actions", "h2", "Agent actions");
  for (const tool of actions) add("actions", "p", tool.name + " · Required inputs: " + tool.inputSchema.required.join(", "));
  el("layout").hidden = !names.length;
  el("login").hidden = true;
  el("workspace").hidden = el("disconnect").hidden = false;
  if (names.length) {
    if (names.includes("Listing")) object.value = "Listing";
    selectObject();
    object.focus();
  } else {
    text("status", "No visible fields. Review grants and run onto test.");
    el("disconnect").focus();
  }
}

const tokenKey = "onto.local.token";

function reset(forget = true) {
  if (forget) {
    try { sessionStorage.removeItem(tokenKey); } catch { /* Storage blocked. */ }
  }
  clearRead();
  token = session = catalog = null;
  for (const id of ["fields","table","object","links","actions","purpose","access","keylabel","result"]) text(id, "");
  el("read").reset();
  el("login").reset();
  el("login").hidden = false;
  el("workspace").hidden = el("disconnect").hidden = true;
  el("token").focus();
}

function failure(error) {
  const message = error instanceof TypeError ? "Cannot reach Onto. Check the terminal and reconnect." : error.message;
  if (error instanceof TypeError || message.startsWith("Access refused")) reset();
  text("status", message);
}

async function connect(credential) {
  token = credential;
  el("token").value = "";
  const button = el("login").querySelector("button");
  button.disabled = true;
  try {
    await rpc("initialize", {protocolVersion:"2025-11-25", capabilities:{}, clientInfo:{name:"explorer",version:"1"}});
    await rpc("notifications/initialized");
    const description = JSON.parse(await call("describe", {}));
    show(description, (await rpc("tools/list")).tools);
    try { sessionStorage.setItem(tokenKey, token); }
    catch { text("status", "Tab storage unavailable. Refreshing will require your token again."); }
  } catch (error) { reset(); failure(error); }
  finally { button.disabled = false; }
}

el("login").onsubmit = event => {
  event.preventDefault();
  connect(el("token").value.trim());
};

window.addEventListener("pageshow", () => {
  let saved;
  try { saved = sessionStorage.getItem(tokenKey); } catch { return; }
  if (saved && !token) connect(saved);
});

object.onchange = selectObject;
mode.onchange = chooseMode;
el("read").onsubmit = async event => {
  event.preventDefault();
  el("browse").disabled = false;
  const current = ++attempt;
  const lookup = mode.value === "get";
  const args = lookup ? {object:object.value, key:el("key").value} : {sql:el("sql").value};
  if (el("reason").value.trim()) args.justification = el("reason").value.trim();
  text("status", "");
  text("result", "Reading…");
  el("run").disabled = true;
  try {
    const value = await call(lookup ? "get" : "query", args);
    if (current === attempt) text("result", value.trim() ? value : "No rows returned.");
  } catch (error) {
    if (current === attempt) { clearRecords(); text("result", "No result."); failure(error); }
  } finally { if (current === attempt) el("run").disabled = false; }
};

function disconnect(forget) {
  if (session) fetch("/mcp", {method:"DELETE", redirect:"error", keepalive:true,
    headers:{Authorization:"Bearer " + token, "Mcp-Session-Id":session}}).catch(() => {});
  reset(forget);
}
el("disconnect").onclick = () => disconnect(true);
window.addEventListener("pagehide", () => disconnect(false));
