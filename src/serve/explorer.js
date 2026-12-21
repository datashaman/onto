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

function clearRead() {
  attempt++;
  text("status", "");
  text("result", "Run a read to see the result.");
  el("run").disabled = false;
}

function chooseMode() {
  clearRead();
  const lookup = mode.value === "get";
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

function reset() {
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

el("login").onsubmit = async event => {
  event.preventDefault();
  token = el("token").value.trim();
  el("token").value = "";
  const button = el("login").querySelector("button");
  button.disabled = true;
  try {
    await rpc("initialize", {protocolVersion:"2025-11-25", capabilities:{}, clientInfo:{name:"explorer",version:"1"}});
    await rpc("notifications/initialized");
    const description = JSON.parse(await call("describe", {}));
    show(description, (await rpc("tools/list")).tools);
  } catch (error) { reset(); failure(error); }
  finally { button.disabled = false; }
};

object.onchange = selectObject;
mode.onchange = chooseMode;
el("read").onsubmit = async event => {
  event.preventDefault();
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
    if (current === attempt) { text("result", "No result."); failure(error); }
  } finally { if (current === attempt) el("run").disabled = false; }
};

el("disconnect").onclick = () => {
  fetch("/mcp", {method:"DELETE", redirect:"error",
    headers:{Authorization:"Bearer " + token, "Mcp-Session-Id":session}}).catch(() => {});
  reset();
};
window.addEventListener("pagehide", reset);
