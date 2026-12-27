"use strict";
const el = id => document.getElementById(id);
const text = (id, value) => { el(id).textContent = value; };
const object = el("object");
const temporary = document.body.dataset.preview === "true";
if (temporary) {
  for (const id of ["get","query","graph"]) el(id).hidden = true;
  document.querySelector("#login h1").textContent = "Temporary preview";
  document.querySelector("#login p").textContent = "Paste the private token listed by onto init.";
}
const hosted = document.body.dataset.hosted === "true";
const mcpPath = hosted ? "/explore/mcp" : "/mcp";
const credentials = () => hosted ? {"Onto-Workspace":token} : {Authorization:"Bearer " + token};
let token, session, catalog, sequence = 0, attempt = 0;


async function rpc(method, params = {}) {
  const headers = {"Content-Type":"application/json", ...credentials()};
  if (session) headers["Mcp-Session-Id"] = session;
  const request = {jsonrpc:"2.0", method, params};
  if (!method.startsWith("notifications/")) request.id = ++sequence;
  const response = await fetch(mcpPath, {
    method:"POST", headers, body:JSON.stringify(request), redirect:"error", cache:"no-store"
  });
  if (hosted && response.status === 401) { location.replace("/explore"); throw Error("Session expired."); }
  if (response.status === 401 || response.status === 403) throw new Error(hosted ? "Access refused. Check your workspace assignment." : "Access refused. Reconnect with the current token.");
  if (response.status === 429) throw new Error("Server busy. Try again in a moment.");
  if (!response.ok) throw new Error("Request failed. Check the server.");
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

function privateProject() {
  return hosted && token?.startsWith("project:");
}

async function call(name, args, meta) {
  if (privateProject()) {
    const {result}=await projectRequest({operation:"read",id:token.slice(8),tool:name,args});
    if (result.isError) throw Error("Read unavailable. Check the fields, key, SQL and justification.");
    return result.content[0].text;
  }
  const result = await rpc("tools/call", {name, arguments:args});
  if (meta) meta.version=result._meta?.["onto/recordVersion"];
  return result.content[0].text;
}

const trail = [];
let view;
const quote = name => '"' + name.replaceAll('"', '""') + '"';
// Keep user text outside the SQL grammar, including quotes and backslashes.
function literal(value) {
  const hex = Array.from(new TextEncoder().encode(value), b => b.toString(16).padStart(2, "0")).join("");
  return hex ? "arrow_cast(decode('" + hex + "','hex'),'Utf8')" : "''";
}


function clearRead() {
  cancelReview?.();
  clearTimeout(expiry);
  attempt++;
  for (const id of ["result","status","notice","range"]) text(id, "");
  el("pager").hidden = el("retry").hidden = true;
  el("run").disabled = false;
}

async function read(tool, args, display) {
  clearRead();
  const current = attempt;
  text("notice", "Loading…");
  try {
    const meta={};
    const data = await call(tool, args, meta);
    if (current !== attempt) return;
    text("notice", "");
    display(data,meta.version);
    restoreFocus();
  } catch (error) {
    if (current !== attempt) return;
    clearRead();
    if (el("receipt").textContent) {
      text("notice","Could not refresh. Check the server and retry the read.");
      el("retry").hidden = false;
      return;
    }
    if (error.message.startsWith("Access refused")) return failure(error);
    text("notice", error instanceof TypeError ? "Cannot reach Onto. Check the server." : error.message);
    el("retry").hidden = !["records","detail","conflicts","incoming"].includes(view.mode);
  }
}

function restoreFocus() {
  if (view.scroll !== undefined) {
    window.scrollTo(0,view.scroll);
    el("result").scrollLeft = view.horizontal;
    delete view.scroll;
  }
  if (view.focusKey !== undefined) {
    const row = [...el("result").querySelectorAll("tbody button")].find(b => b.textContent === view.focusKey);
    (row || el("title")).focus();
    delete view.focusKey;
  } else if (view.focus) el(view.focus)?.focus();
  delete view.focus;
}

function filters() {
  el("op").parentElement.hidden = !el("field").value;
  el("value").parentElement.hidden = !el("field").value || el("op").value !== "eq";
}
el("field").onchange = el("op").onchange = filters;
el("criteria").onsubmit = event => {
  event.preventDefault();
  for (const id of ["search","field","op","value"]) view[id] = el(id).value;
  view.offset = 0;
  browse();
};
el("clear").onclick = () => {
  view = {name:view.name, mode:"records", sort:view.sort, desc:view.desc, focus:"search"};
  render();
};

function browse() {
  const {name, search, field, op, value, offset = 0, desc} = view;
  const {key, table, fields} = catalog[name];
  const readable = key && fields[key] === "readable";
  const columns = Object.keys(fields).filter(f => f !== key && fields[f] === "readable").slice(0, temporary ? undefined : 3);
  if (readable) columns.unshift(key);
  el("criteria").hidden = !columns.length;
  if (!columns.length) {
    text("notice", "These fields require justification. Use By key or SQL query and provide a reason.");
    return;
  }
  const sort = view.sort || columns[0];
  text("scope", "Search in " + columns.join(", "));
  el("field").replaceChildren(new Option("All records", ""));
  for (const col of columns) el("field").add(new Option(col, col));
  for (const id of ["search","field","op","value"]) el(id).value = view[id] ?? (id === "op" ? "eq" : "");
  filters();
  if (temporary) {
    clearRead();
    const data = catalog[name].values;
    const compare = catalog[name].numeric.includes(sort) ? (x,y) => Number(x)-Number(y) : new Intl.Collator().compare;
    const indices = data[sort].map((_,i) => i).filter(i =>
      (!search || columns.some(c => data[c][i]?.toLowerCase().includes(search.toLowerCase()))) &&
      (!field || data[field][i] === (op === "null" ? null : op === "empty" ? "" : value)));
    indices.sort((a,b) => {
      const x = data[sort][a], y = data[sort][b];
      if (x === null || y === null) return Number(x === null) - Number(y === null);
      return compare(x,y) * (desc ? -1 : 1);
    });
    display(indices.slice(offset,offset+11).map(i => Object.fromEntries(columns.map((c,j) => ["c"+j,data[c][i]]))));
    restoreFocus();
    return;
  }
  const ref = col => quote(table) + "." + quote(col);
  const cast = col => "CAST(" + ref(col) + " AS VARCHAR)";
  const projection = columns.map((col,i) => cast(col) + " AS c" + i);
  const where = [];
  if (search) {
    const term = "lower(" + literal(search) + ")";
    where.push("(" + columns.map(col => "strpos(lower(" + cast(col) + "), " + term + ") > 0").join(" OR ") + ")");
  }
  if (columns.includes(field)) {
    where.push(op === "null" ? ref(field) + " IS NULL" : cast(field) + " = " + literal(op === "empty" ? "" : value));
  }
  const order = [ref(sort) + (desc ? " DESC" : " ASC") + " NULLS LAST"];
  for (const col of readable ? [key] : columns) if (col !== sort) order.push(ref(col) + " NULLS LAST");
  const sql = "SELECT " + projection.join(", ") + " FROM " + quote(table) +
    (where.length ? " WHERE " + where.join(" AND ") : "") +
    " ORDER BY " + order.join(", ") + " LIMIT 11 OFFSET " + offset;
  read("query", {sql, format:"json"}, data => display(JSON.parse(data)));
  function display(rows) {
    if (!rows.length) {
      if (offset) {
        text("notice", "No records on this page. ");
        button("notice", "First page", () => { view.offset = 0; render(); });
      } else if (search || field) {
        text("notice", "No matches. ");
        button("notice", "Clear filters", el("clear").onclick);
      } else {
        text("notice", "No records to display for " + name + ". ");
        if (!temporary) button("notice", "Reload", render);
      }
    } else if (!readable && !temporary) {
      text("notice", "Preview only. The key is hidden or protected, so individual records cannot open here.");
    }
    const grid = add("result", "table", "");
    grid.setAttribute("aria-label", name + " records");
    const header = grid.createTHead().insertRow();
    for (const [i,col] of columns.entries()) {
      const th = add(header, "th", "");
      if (sort === col) th.setAttribute("aria-sort", desc ? "descending" : "ascending");
      const b = button(th, col + (sort === col ? (desc ? " ↓" : " ↑") : ""), () => {
        Object.assign(view, {sort:col, desc:sort === col && !desc, offset:0, focus:b.id});
        browse();
      });
      b.id = "sort-" + i;
    }
    recordRows(grid,columns,rows.slice(0,10),rows.length > 10);
  }
}

function recordRows(grid,columns,rows,more) {
  const {name,mode,at,offset = 0} = view;
  const related = mode === "incoming";
  const body = grid.createTBody();
  for (const [index,row] of rows.entries()) {
    const tr = body.insertRow();
    for (const [i,col] of columns.entries()) {
      const cell = tr.insertCell(), v = row[related ? col : "c" + i];
      if (col === catalog[name].key && v) {
        button(cell,v,() => go(name,"detail",v,{at})).id = "row-" + index;
      } else cell.textContent = v === "" ? "(empty)" : v ?? "NULL";
    }
  }
  el("pager").hidden = !offset && !rows.length;
  text("range",rows.length ? (offset+1) + "–" + (offset+rows.length) : "No rows");
  for (const id of ["prev","next"]) {
    el(id).disabled = id === "prev" ? !offset : !more;
    el(id).onclick = () => {
      view.offset = offset + (id === "prev" ? -10 : 10);
      view.focus = related ? "title" : "sort-0";
      if (related) render(); else browse();
    };
  }
}

function relationships() {
  const edges = [];
  for (const [from,source] of Object.entries(catalog)) {
    for (const [label,{to,via}] of Object.entries(source.links || {})) {
      const target = catalog[to];
      const forward = source.fields[via] === "readable" && target.fields[target.key] === "readable";
      const incoming = forward && source.key && source.fields[source.key] === "readable";
      edges.push({from,to,label,forward,incoming});
    }
  }
  return edges;
}

function incoming() {
  const {name,key,link,at,offset = 0} = view;
  const target = catalog[name].links[link].to;
  text("title",target + " " + key + " · Incoming");
  return read("incoming",{source:name,link,key,offset,version:at?.version},data => {
    const {rows,next} = JSON.parse(data);
    add("result","h2",name + " → " + link);
    if (at) add("result","p","Recorded version " + at.version);
    if (!rows.length) text("notice",offset ? "No records on this page." : "No related records.");
    const grid = add("result","table","");
    grid.setAttribute("aria-label",name + " records linking to " + target);
    const columns = Object.keys(rows[0] || {});
    const header = grid.createTHead().insertRow();
    for (const col of columns) add(header,"th",col);
    recordRows(grid,columns,rows,next !== null);
  });
}

let editable = [], expiry, tracked;

function changesTable(parent, changes) {
  const table = add(parent,"table","");
  const header = table.createTHead().insertRow();
  for (const label of ["Field","Before","After"]) add(header,"th",label);
  for (const [field,change] of Object.entries(changes)) {
    const tr = table.insertRow();
    for (const v of [field,change.before,change.after]) tr.insertCell().textContent = v === "" ? "(empty)" : v ?? "NULL";
  }
}

function timeline(data) {
  const {entries,covered,next,undo} = JSON.parse(data);
  const {name,key} = view;
  const panel = add("result","section","");
  panel.id = "timeline";
  button(panel,"Current",() => { view = {mode:"detail",name,key}; render(); });
  add(panel,"p",covered ? "Recorded versions · newest first" : "Coverage gap · ask the operator for a new snapshot");
  const list = add(panel,"ul","");
  for (const e of entries) {
    const li = add(list,"li","");
    const label = e.decision ? e.decision + " · " + e.field : e.snapshot ? "Snapshot" : "Correction";
    const b = button(li,label + " · " + e.version.slice(0,8),() => go(name,"detail",key,{at:e}));
    b.id = "version-" + e.version;
    b.disabled = !e.present;
    add(li,"span",new Date(e.time).toISOString() + (e.present ? "" : " · Removed"));
    if (e.changes && Object.keys(e.changes).length) changesTable(li,e.changes);
  }
  if (next) button(panel,"Older versions",() => go(name,"timeline",key,{before:next,end:view.end || entries[0]})).id = "older";
  const options = [...entries].reverse();
  if (view.end) options.push(view.end);
  if (options.length > 1) {
    add(panel,"h2","Compare versions");
    const bar = add(panel,"div","");
    bar.className = "bar";
    const [from,to] = ["From","To"].map(label => {
      const select = add(add(bar,"label",label),"select","");
      for (const e of options) select.add(new Option(e.version.slice(0,8),e.version));
      return select;
    });
    to.selectedIndex = options.length - 1;
    const compare = impact => go(name,"comparison",key,{from:from.value,to:to.value,impact});
    button(bar,"Compare",() => compare(false)).id = "compare";
    button(bar,"Trace impact",() => compare(true)).id = "impact";
  }
  if (undo) playground({},undo);
  else if (!view.before) add(panel,"p","Undo requires the latest covered edit, unchanged sources and an action that can restore all values.");
}

function comparison(data) {
  const d = JSON.parse(data);
  add("result","p",d.from + " → " + d.to);
  if (!d.complete) add("result","strong","Incomplete history between these versions.");
  if (d.status !== "present") add("result","p","Record " + d.status);
  for (const [label,fields] of [["Effective values",d.effective],["Source values",d.source]]) {
    add("result","h2",label);
    if (Object.keys(fields).length) changesTable("result",fields);
    else add("result","p","No visible changes.");
  }
  if (d.impact) {
    add("result","h2","Downstream impact");
    add("result","p","These results compare both endpoints. Other changes may contribute.");
    if (!Object.keys(d.impact).length) add("result","p","No visible dependent objects.");
    for (const [name,item] of Object.entries(d.impact)) {
      add("result","h3",name + " depends on " + item.depends_on);
      if (!Object.keys(item.observed_changes).length) add("result","p","No visible changes.");
      for (const [key,fields] of Object.entries(item.observed_changes)) {
        add("result","p",name + " " + key);
        changesTable("result",fields);
      }
    }
  }
  button("result","Current",() => { view = {name:view.name,mode:"detail",key:view.key}; render(); });
}


function playground(row,undo,version,original) {
  const {name, key} = view;
  const actions = editable.filter(a => a.on === name && (!a.shared || version) && (!undo || a.name === undo.action));
  if (!actions.length) return;
  const panel = add("result","section","");
  panel.id = "playground";
  add(panel,"h2","Actions");
  const choices = add(panel,"div","");
  for (const action of actions) {
    const open = button(choices,undo ? "Undo" : action.name,() => {
      choices.hidden = true;
      text("receipt","");
      const form = add(panel,"form","");
      form.autocomplete = "off";
      add(form,"h3",action.name + " · " + name + " " + key);
      if (undo) add(form,"p","Undo " + undo.version + ". This new override may mask future source changes.");
      const inputs = (undo ? [] : action.set).map(field => {
        const type = action.shared ? (["boolean","number"].includes(typeof original[field]) ? typeof original[field] : "string")
          : action.live ? "string" : action.properties[field].type;
        const label = add(form,"label","New " + field + " (" + type + ")");
        const input = add(label,type === "boolean" ? "select" : "input","");
        if (type === "boolean") {
          for (const v of ["","true","false"]) input.add(new Option(v,v));
        }
        if (Object.hasOwn(row,field)) input.value = String(row[field]);
        input.required = true;
        return {field,type,input};
      });
      const reason = add(add(form,"label","Reason for this change"),"input","");
      reason.required = true;
      const submit = add(form,"button",action.live ? "Review correction" : "Preview");
      submit.className = "primary";
      const cancel = button(form,"Cancel",() => {
        invalidate();
        panel.removeChild(form);
        review.remove();
        choices.hidden = false;
        open.focus();
      });
      const review = add(panel,"div","");
      review.id = "review";
      review.setAttribute("role","status");
      function invalidate() {
        clearTimeout(expiry);
        attempt++;
        review.replaceChildren();
        submit.disabled = false;
      }
      form.oninput = invalidate;
      (inputs[0]?.input || reason).focus();
      form.onsubmit = async event => {
        event.preventDefault();
        invalidate();
        const current = attempt;
        if (!reason.value.trim()) {
          review.textContent = "Enter a reason for this change.";
          return;
        }
        const args = Object.create(null);
        args.key = key;
        args.reason = reason.value;
        for (const {field,type,input} of inputs) {
          const value = input.value;
          if (type === "string") args[field] = value;
          else if (type === "boolean") args[field] = value === "true";
          else {
            const n = Number(value);
            if (!Number.isFinite(n) || String(n) !== value ||
                (type === "integer" || Number.isInteger(n)) && !Number.isSafeInteger(n)) {
              review.textContent = "Enter an exact " + type + " for " + field + " without extra zeros or rounding.";
              return;
            }
            args[field] = n;
          }
        }
        submit.disabled = true;
        if (action.shared) {
          await sharedCorrection(action.name,{...args,expected_version:version},review,form,current);
          return;
        }
        if (action.live) {
          const changes = action.set.map(field => field + " → " + args[field]).join("\n");
          if (!window.confirm(name + " " + key + "\n" + changes + "\nRecord this correction for all project users?")) {
            submit.disabled = false;
            return;
          }
          form.inert = true;
          try {
            const reply = await projectRequest({operation:"correct",id:token.slice(8),tool:"act_"+action.name,args});
            if (current !== attempt) return;
            text("receipt",reply.result.content[0].text + ". Source unchanged.");
            render();
          } catch (error) {
            review.textContent = error.message + " Check the record before retrying.";
            form.inert = false;
            submit.disabled = false;
          }
          return;
        }
        review.textContent = "Checking proposal…";
        const started = Date.now();
        let preview;
        try {
          preview = JSON.parse(undo ? await call("undo_preview",{...args,object:name,version:undo.version}) :
            await call("preview_" + action.name,args));
        } catch (error) {
          if (current === attempt) { invalidate(); failure(error); }
          return;
        }
        if (current !== attempt) return;
        submit.disabled = false;
        review.replaceChildren();
        for (const [i,state] of (preview.checks || []).entries()) {
          add(review,"span","Rule " + (i+1) + " · " + state).className = state === "failed" ? "failed" : "";
        }
        if (preview.status !== "ready") {
          add(review,"p",preview.status === "unchanged" ? "These values are already saved." :
            preview.status === "rejected" ? "Check the proposed values. Nothing was saved." : "Action unavailable.");
          return;
        }
        add(review,"h3",name + " " + preview.key);
        changesTable(review,preview.changes);
        add(review,"p","Reason · " + preview.reason);
        add(review,"p","This saves an Onto edit. The original source stays unchanged.");
        const expire = () => { invalidate(); review.textContent = "Preview expired. Preview again."; };
        const deadline = started + 300000;
        expiry = setTimeout(expire,Math.max(0,deadline-Date.now()));
        const confirm = button(review,"Confirm " + action.set.join(", ") + " change", async () => {
          if (current !== attempt || confirm.disabled) return;
          if (Date.now() >= deadline) return expire();
          clearTimeout(expiry);
          confirm.disabled = submit.disabled = cancel.disabled = reason.disabled = true;
          for (const {input} of inputs) input.disabled = true;
          review.textContent = "Saving…";
          el("layout").inert = true;
          let receipt;
          try {
            receipt = JSON.parse(await call("confirm_" + action.name,{preview_id:preview.preview_id}));
          } catch (error) {
            if (current !== attempt) return;
            if (error.message.startsWith("Access refused")) {
              reset();
              text("status","Access refused. Check history before repeating the change.");
              return;
            }
          }
          finally { el("layout").inert = false; }
          if (current !== attempt) return;
          if (receipt?.status === "recorded") {
            text("receipt","Edit " + receipt.edit_id + " recorded in Onto. The source is unchanged." +
              (receipt.version ? " Version " + receipt.version : receipt.covered === false ? " Uncovered. Run onto snapshot create." : ""));
            if (undo) view = {name,key,mode:"detail"};
            render();
          } else if (receipt?.status === "conflict") {
            render();
            text("receipt","Record changed. Review the latest values and preview again.");
          } else {
            const message = "Outcome unknown. Check onto history " + name + " " + key + " before trying again.";
            review.textContent = message;
          }
        });
        confirm.className = "primary";
      };
    });
  }
}

let cancelReview, cancelling;
const shown = value => value === null ? "NULL" : value === "" ? "(empty)" : value;

function conflicts(data) {
  const {items,status,purpose,total,next} = JSON.parse(data);
  const {name,key,offset = 0} = view;
  if (status === "unavailable") {
    text("notice","Comparison unavailable. Check source keys, definitions and snapshot integrity.");
    el("retry").hidden = false;
    return;
  }
  const fresh = status === "current";
  if (!fresh) {
    text("notice","Out of date. Run onto snapshot create and retry before deciding.");
    el("retry").hidden = false;
  }
  add("result","p",purpose + " · " + total + " pending" + (key ? " for " + name + " " + key : ""));
  const list = add("result","section","");
  list.className = "conflicts";
  for (const item of items) {
    const panel = add(list,"section","");
    add(panel,"h2",item.object + " " + item.key + " · " + item.field);
    if (item.matches) add(panel,"strong","Values match");
    const dl = add(panel,"dl","");
    const pair = (k,v) => { add(dl,"dt",k); add(dl,"dd",shown(v)); };
    if (item.baseline) pair("Previous source",item.previous);
    else pair("Coverage","Baseline unknown · incomplete history");
    pair("Captured source",item.source);
    pair("Correction",item.correction);
    const versions = add(panel,"details","");
    add(versions,"summary","Captured versions");
    if (item.baseline) add(versions,"p","Baseline · " + item.baseline);
    add(versions,"p","Reviewed · " + item.snapshot);
    if (!item.actions.length) add(panel,"p","Read only · No eligible single-field action.");
    else if (fresh) button(panel,"Review decision",() => reviewDecision(panel,item));
  }
  if (offset || next !== null) {
    const page = offset => go(name,"conflicts",key,{offset});
    if (offset) button("result","Previous reviews",() => page(offset-10));
    if (next !== null) button("result","Next reviews",() => page(next));
  }
}

function reviewDecision(panel,item) {
  cancelReview?.();
  const current = attempt;
  const form = add(panel,"form","");
  form.autocomplete = "off";
  const input = (title,tag="input") => add(add(form,"label",title),tag,"");
  const action = input("Action","select");
  if (item.actions.length > 1) action.add(new Option("Choose an action",""));
  for (const name of item.actions) action.add(new Option(name,name));
  const choice = input("Decision","select");
  choice.add(new Option("Choose a decision",""));
  choice.add(new Option("Keep correction","keep"));
  choice.add(new Option("Accept source","accept"));
  choice.add(new Option("Replace correction","replace"));
  const effect = add(form,"p","");
  const value = input("New correction (exact text)");
  value.parentElement.hidden = true;
  const reason = input("Reason");
  choice.required = action.required = reason.required = true;
  const submit = add(form,"button","Preview decision");
  submit.className = "primary";
  const review = add(form,"div","");
  review.setAttribute("role","status");
  let generation = 0, pending = false;
  function invalidate() {
    generation++;
    clearTimeout(expiry);
    review.textContent = "";
    submit.disabled = false;
    if (pending) cancelling = call("cancel_preview",{}).catch(() => {});
    pending = false;
  }
  const cancel = button(form,"Cancel",() => { cancelReview(); panel.querySelector("button").focus(); });
  cancelReview = () => { invalidate(); form.remove(); cancelReview = null; };
  form.oninput = () => {
    invalidate();
    value.parentElement.hidden = choice.value !== "replace";
    effect.textContent = {
      keep:"Keep this correction. Review again when the source changes.",
      accept:"Release this override. Future reads follow the source.",
      replace:"Save a new correction. Review again when the source changes."
    }[choice.value] || "";
  };
  form.onsubmit = async event => {
    event.preventDefault();
    if (submit.disabled) return;
    if (!reason.value.trim()) {
      review.textContent = "Enter a reason.";
      return reason.focus();
    }
    invalidate();
    const draft = generation;
    const {object,key,field,snapshot} = item;
    const args = {object,key,field,snapshot,action:action.value,decision:choice.value,reason:reason.value};
    if (choice.value === "replace") args.value = value.value;
    const deadline = Date.now() + 300000;
    pending = submit.disabled = true;
    let preview;
    await cancelling;
    if (current !== attempt || draft !== generation) return;
    try { preview = JSON.parse(await call("reconcile_preview",args)); }
    catch { preview = {status:"unavailable"}; }
    if (current !== attempt || draft !== generation) return;
    if (preview.status !== "ready") {
      invalidate();
      review.textContent = {use_keep:"Choose Keep correction.",use_accept:"Choose Accept source.",
        rejected:"Decision rejected. Check the proposed value and action rules."}[preview.status] ||
        "Comparison unavailable or changed. Refresh and review again.";
      el("retry").hidden = false;
      return;
    }
    add(review,"p",choice.selectedOptions[0].text + " · " + shown(item.correction) + " → " + shown(preview.result));
    add(review,"p","The source file stays unchanged.");
    expiry = setTimeout(() => { invalidate(); review.textContent = "Preview expired. Preview again."; },Math.max(0,deadline-Date.now()));
    const confirm = button(review,"Confirm decision",async () => {
      if (draft !== generation || current !== attempt || confirm.disabled) return;
      if (Date.now() >= deadline) return invalidate();
      pending = false;
      clearTimeout(expiry);
      confirm.disabled = cancel.disabled = true;
      el("layout").inert = true;
      let receipt;
      try { receipt = JSON.parse(await call("reconcile_confirm",{preview_id:preview.preview_id})); }
      catch { /* A disconnected response can follow a successful commit. */ }
      finally { el("layout").inert = false; }
      if (current !== attempt) return;
      cancelReview();
      if (receipt?.status === "recorded") {
        text("receipt",receipt.decision + " recorded · Version " + receipt.version);
        view.offset = 0;
        render();
      } else if (receipt?.status === "conflict") {
        render();
        text("receipt","Review changed. Check the latest values before deciding.");
      } else {
        text("receipt","Outcome unknown. Check onto history " + object + " " + key + " before trying again.");
      }
    });
    confirm.className = "primary";
    confirm.focus();
  };
  action.focus();
}

function detail(data,version) {
  // Preserve numeric IDs verbatim. Older browsers cannot recover an unsafe integer.
  const row = JSON.parse(data, (_, v, context) => typeof v === "number" ? context?.source ?? v : v);
  const item = catalog[view.name];
  if (view.mode === "get") add("result","h2",view.name + " " + el("key").value);
  const dl = add("result","dl","");
  for (const [field, access] of Object.entries(item.fields)) {
    const v = Object.hasOwn(row, field) ? row[field] : null;
    add(dl,"dt",field + (access === "readable" ? "" : " · " + access));
    add(dl,"dd",v == null ? "Unavailable" : v === "" ? "(empty)" : typeof v === "object" ? JSON.stringify(v) : String(v));
  }
  for (const [link, {to}] of Object.entries(item.links || {})) {
    const target = catalog[to], key = target.key;
    const linked = Object.hasOwn(row,link) ? row[link] : null;
    const id = linked && Object.hasOwn(linked,key) ? linked[key] : null;
    if (!(typeof id === "string" && id.length || Number.isSafeInteger(id))) {
      add("result","p",link + " · Unavailable");
      continue;
    }
    const label = target.fields.name === "readable" && linked.name ? " · " + linked.name : "";
    const protectedKey = target.fields[key] !== "readable";
    button("result", link + " → " + to + " " + id + label, () => {
      if (!protectedKey) return go(to,"detail",String(id),{at:view.at});
      go(to,"get");
      el("key").value = String(id);
      el("reason").focus();
    }).id = "link-" + link;
  }
  if (view.mode === "detail") {
    const groups = relationships().filter(edge => edge.to === view.name && edge.incoming);
    if (groups.length) add("result","h2","Incoming");
    for (const {from,label} of groups) {
      button("result",from + " → " + label,() => go(from,"incoming",view.key,{link:label,at:view.at})).id =
        "incoming-" + from + "-" + label;
    }
  }
  if (item.unified) {
    for (const field of Object.keys(item.fields)) if (field!=="id") {
      const panel=add("result","div","");
      button(panel,"Sources for "+field,async()=>{
        try {
          const info=JSON.parse(await call("reconcile_provenance",{view:view.name,id:row.id,field}));
          panel.replaceChildren();
          add(panel,"strong",field+" · "+info.state);
          for (const c of info.contributors)
            button(panel,c.source+" "+c.key+(c.corrected?" · corrected":""),()=>go(c.source,"detail",c.key));
        } catch {add(panel,"p","Source details unavailable.");}
      });
    }
  }
  if (view.mode === "detail" && privateProject() && savedProjects.find(p=>p.id===token.slice(8))?.history)
    recordReview(token.slice(8),view.name,view.key,item.unified);
  if (view.mode === "detail" && !view.at && !item.unified) {
    if (tracked) button("result","Timeline",() => go(view.name,"timeline",view.key)).id = "timeline-open";
    if (tracked) button("result","Review source changes for this record",() => go(view.name,"conflicts",view.key)).id = "review-record";
    playground(row,null,version,version ? JSON.parse(data) : null);
  }
  const raw = add("result","details","");
  add(raw,"summary","View JSON");
  add(raw,"pre",data);
}

function go(name, mode = "records", key, options) {
  text("receipt","");
  if (view) {
    view.focus = document.activeElement.id;
    if (view.focus.startsWith("row-")) view.focusKey = document.activeElement.textContent;
    view.scroll = window.scrollY;
    view.horizontal = el("result").scrollLeft;
    trail.push(view);
  }
  view = {name, mode, key,...options};
  render();
}

function render() {
  clearRead();
  const {name, mode, key} = view;
  object.value = name;
  showStatus();
  const item = catalog[name];
  el("back").hidden = !trail.length;
  for (const id of ["records","get","query","graph","conflicts"]) {
    el(id).setAttribute("aria-pressed", id === (mode === "detail" ? "records" : mode));
  }
  el("identities").hidden = !item.review;
  el("identities").onclick = () => go(name,"identities");
  el("get").disabled = !item.key;
  text("table", "Table · " + item.table);
  text("fields", "");
  text("links", "");
  for (const [field, access] of Object.entries(item.fields)) {
    add("fields","dt",field);
    add("fields","dd",field === item.key ? "Key · " + access : access);
    const metric = item.metrics?.[field];
    if (metric && Object.hasOwn(item.metrics,field)) {
      const t = metric.time;
      const period = t.kind === "window" ? t.period + " by " + t.field + " (" + t.timezone + ")" : "All time";
      add("fields","dd",metric.unit + " · Owner " + metric.owner + " · Rollup " + metric.rollup);
      add("fields","dd",period + " · " + (metric.grain.length ? "One row per " + metric.grain.join(", ") : "Single total"));
      add("fields","dd",metric.inclusion);
    }
  }
  for (const [link, target] of Object.entries(item.links || {})) {
    button("links", link + " → " + target.to, () => go(target.to)).id = "target-" + link;
  }
  if (!el("links").childElementCount) text("links","No visible links");
  el("criteria").hidden = true;
  el("criteria").reset();
  el("read").hidden = mode !== "get" && mode !== "query";
  el("read").reset();
  el("lookup").hidden = el("sql").required = mode !== "get";
  el("editor").hidden = el("key").required = mode === "get";
  el("reason").required = mode === "get" && item.fields[item.key] === "needs justification";
  text("reason-label", el("reason").required ? "Justification required for this key" : "Justification for identifier access (optional)");
  text("keylabel", "Record key · " + (item.key || ""));
  text("run", mode === "get" ? "Get record" : "Run query");
  text("title", mode === "graph" ? "Ontology graph" : mode === "detail" ? name + " " + key : name);
  el("title").focus();
  if (mode === "identities") return identities();
  if (mode === "incoming") return incoming();
  if (mode === "records") return browse();
  if (mode === "conflicts") {
    text("title","Review source changes");
    return read("conflicts",{object:key ? name : undefined,key,offset:String(view.offset || 0)},conflicts);
  }
  if (mode === "timeline") {
    text("title",name + " " + key + " · Timeline");
    return read("timeline",{object:name,key,before:view.before},timeline);
  }
  if (mode === "comparison") {
    text("title",name + " " + key + " · Compare");
    return read(view.impact ? "impact" : "changes",{object:name,key,from:view.from,to:view.to},comparison);
  }
  if (view.at) return read("get_at",{object:name,key,version:view.at.version},data => {
    add("result","p","Recorded version " + view.at.version + " · " + new Date(view.at.time).toISOString());
    button("result","Current",() => {view = {mode,name,key};render();}).id = "current";
    detail(data);
  });
  if (mode === "detail") return read("get",{object:name,key},detail);
  if (mode === "graph") graph();
  if (mode === "get") el("key").focus();
  if (mode === "query") el("sql").value = "SELECT " + Object.keys(item.fields).map(quote).join(", ") +
    "\nFROM " + quote(item.table) + "\nLIMIT 10";
  restoreFocus();
}

el("back").onclick = () => { text("receipt",""); view = trail.pop(); render(); };
el("retry").onclick = render;
object.onchange = () => go(object.value);
for (const mode of ["records","get","query","graph","conflicts"]) el(mode).onclick = () => go(object.value,mode);
el("read").oninput = clearRead;
el("read").onsubmit = event => {
  event.preventDefault();
  const reason = el("reason").value.trim();
  if (el("reason").required && !reason) {
    text("notice","Enter a justification.");
    return;
  }
  const lookup = view.mode === "get";
  if (lookup && !reason) return go(object.value,"detail",el("key").value);
  const args = lookup ? {object:object.value,key:el("key").value} : {sql:el("sql").value};
  if (reason) args.justification = reason;
  el("reason").value = "";
  read(view.mode,args,lookup ? detail : data => add("result","pre",data));
};

function graph() {
  text("title","Ontology graph · " + view.name);
  drawGraph(catalog,view,relationships(),name => go(name),
    (from,label,to,reverse) => go(reverse ? from : to,"graph",undefined,{edge:from+"."+label}),"Browse records");
}

let statusTimer, statusRequest = 0;
function statusLabel(s) {
  if (s.monitor === "overdue") return "Overdue · last check "+s.source;
  if (s.monitor === "never_checked") return "Never checked";
  if (s.source === "unavailable") return "Source unavailable";
  return s.data === "fresh" ? "Fresh" : s.data === "stale" ? "Stale" : "Freshness unknown";
}

function statusSummary(item) {
  const {status:s,quality:q} = item || {};
  const parts = [];
  if (s) parts.push(statusLabel(s));
  if (q) parts.push("Quality "+q.state);
  const time = s?.checked_at || q?.checked_at;
  if (time) parts.push("Checked "+new Date(time).toLocaleString());
  return parts.join(" · ");
}

function showStatus() {
  for (const option of object.options) {
    const label = statusSummary(catalog[option.value]);
    option.text = option.value + (label ? " · "+label : "");
  }
  const item = catalog[object.value];
  const {status:s,quality:q} = item || {};
  el("freshness").hidden = !s && !q;
  el("refreshStatus").hidden = !Object.values(catalog).some(o => o.status || o.quality);
  text("observation",statusSummary(item));
  el("freshnessNote").hidden = !s;
  el("freshness").classList.toggle("warning",!!((s && s.data !== "fresh") || (q && q.state !== "pass")));
}

async function refreshStatus() {
  clearTimeout(statusTimer);
  const id = ++statusRequest;
  const current = catalog;
  const expire = () => {
    if (id !== statusRequest || current !== catalog) return;
    for (const item of Object.values(catalog)) {
      if (item.status) item.status = {};
      if (item.quality) item.quality = {state:"unknown"};
    }
    showStatus();
    text("observation",statusSummary(catalog[object.value]) ? "Status unavailable. Try again." : "");
  };
  statusTimer = setTimeout(expire,10000);
  try {
    const next = JSON.parse(await call("describe", {})).objects;
    if (id !== statusRequest || current !== catalog) return;
    for (const [name,item] of Object.entries(catalog)) {
      item.status = next[name]?.status;
      item.quality = next[name]?.quality;
    }
    showStatus();
  } catch { expire(); }
  finally {
    if (id === statusRequest && current === catalog) scheduleStatus();
  }
}
function scheduleStatus() {
  clearTimeout(statusTimer);
  if (!el("refreshStatus").hidden) statusTimer = setTimeout(refreshStatus,30000);
}
el("refreshStatus").onclick = refreshStatus;

// Run text is caller-supplied. Render it as text and discard stale responses
// on navigation, disconnect or a new session.
let journalRequest = 0;
async function loadJournal(id) {
  const current = ++journalRequest;
  const panel = el("journal");
  panel.replaceChildren();
  text("journalNotice", "Loading activity…");
  try {
    const data = JSON.parse(await call(id ? "get_run" : "list_runs", id ? {run_id:id} : {}));
    if (current !== journalRequest) return;
    text("journalNotice", "");
    if (!id) {
      if (!data.length) text("journalNotice", "No runs for this purpose yet. Start one with the start_run MCP tool.");
      for (const run of data) {
        const row = add(panel, "div", "");
        row.className = "bar";
        button(row, run.objective, () => loadJournal(run.run_id));
        add(row, "small", run.status + " · " + new Date(run.started).toLocaleString());
      }
      return;
    }
    button(panel, "All runs", () => loadJournal());
    add(panel, "h2", data.objective);
    add(panel, "p", [data.owner.actor, data.owner.purpose, data.status, data.run_id].join(" · "));
    if (data.reported_conclusion) {
      add(panel, "strong", "Caller-reported conclusion");
      add(panel, "p", data.reported_conclusion);
    }
    if (!data.events.length) add(panel, "p", "No operations recorded.");
    const results = new Map(data.events.filter(e => e.outcome !== "started").map(e => [e.attempt,e]));
    const list = add(panel, "ol", "");
    for (const start of data.events.filter(e => e.outcome === "started")) {
      const end = results.get(start.attempt);
      const metadata = end?.details || {};
      const row = add(list, "li", "");
      const detail = add(row, "details", "");
      const label = [new Date(start.time).toLocaleTimeString(), start.operation, metadata.status || end?.outcome || "Outcome unknown"];
      if (metadata.objects?.length) label.push(metadata.objects.join(", "));
      if (metadata.rows !== undefined) label.push(metadata.rows === 1 ? "1 row" : metadata.rows + " rows");
      add(detail, "summary", label.join(" · "));
      const fields = add(detail, "dl", "");
      for (const [key,value] of Object.entries({attempt:start.attempt, started:start.time, ended:end?.time, outcome:end?.outcome, ...metadata})) {
        if (value == null || value.length === 0) continue;
        add(fields, "dt", key.replaceAll("_"," "));
        add(fields, "dd", Array.isArray(value) ? value.join(", ") : String(value));
      }
    }
  } catch (error) {
    if (current === journalRequest) text("journalNotice", error.message);
  }
}
el("activity").ontoggle = () => {
  if (el("activity").open) loadJournal();
};
el("reloadRuns").onclick = () => loadJournal();

function show(description, tools) {
  catalog = description.objects;
  text("purpose", hosted ? token + " · " + description.purpose : description.purpose);
  text("endpoint", location.origin + "/mcp");
  const names = Object.keys(catalog).sort();
  for (const name of names) object.add(new Option(name, name));
  el("why").hidden = !Object.values(catalog).some(o => Object.values(o.fields).includes("needs justification"));
  const actions = tools.filter(t => t.name.startsWith("act_"));
  const toolsByName = new Map(tools.map(tool => [tool.name,tool]));
  if (hosted) setupReviews(toolsByName);
  el("activity").hidden = !toolsByName.has("list_runs");
  tracked = toolsByName.has("timeline");
  el("conflicts").hidden = !toolsByName.has("conflicts");
  editable = actions.flatMap(tool => {
    const name = tool.name.slice(4);
    const preview = toolsByName.get("preview_" + name);
    if (hosted && preview && browserActions.has(name) && !description.actions[tool.name]?.execute)
      return [{name,...description.actions[tool.name],shared:true}];
    if (!preview || !toolsByName.has("confirm_" + name)) return [];
    return [{name, ...description.actions[tool.name], properties:preview.inputSchema.properties}];
  });
  text("access", (description.edit_store || "Shared PostgreSQL") + " · " + (editable.length ? "Preview and confirm edits on eligible records." :
    "Read-only browser.") + (actions.length ? " Agents can run the actions below directly." : " Agents have read-only access."));
  if (privateProject()) {
    const project=savedProjects.find(p=>p.id===token.slice(8));
    if (project) text("purpose",project.name+" · "+freshnessLabel(project));
    if (project?.engine && project.match) {
      for (const item of Object.values(catalog)) if (item.unified) item.review=true;
    }
    if (project?.engine && project.correct) {
      editable = Object.entries(description.actions || {}).filter(([,a]) => !a.execute && !a.may_return_pending)
        .map(([tool,a]) => ({...a,name:tool.slice(4),live:true}));
    }
    const shared=token.startsWith("project:shared-");
    text("endpoint",project?.engine?"Live project":shared?"Shared workspace":"Private project");
    text("access",project?.engine?(editable.length?"Open a record to correct it. Changes apply to all project users." :project.match?"Open a unified view to review matches.":"Read-only live data."):shared?"Read-only published view.":"Private owner view. Published workspaces have separate permissions.");
  }
  el("actions").hidden = !actions.length;
  if (actions.length) add("actions", "h2", "Agent actions");
  for (const tool of actions) add("actions", "p", tool.name + " · Required inputs: " + tool.inputSchema.required.join(", "));
  el("layout").hidden = !names.length;
  el("login").hidden = true;
  el("workspace").hidden = el("disconnect").hidden = false;
  if (names.length) {
    if (names.includes("Listing")) object.value = "Listing";
    el("schema").open = !matchMedia("(max-width: 760px)").matches;
    go(object.value);
    scheduleStatus();
    object.focus();
  } else {
    text("status", "No visible fields. Review grants for this purpose in onto author and run onto test.");
    el("disconnect").focus();
  }
}

const tokenKey = "onto.local.token";

function reset(forget = true) {
  clearTimeout(statusTimer);
  statusRequest++;
  el("freshness").hidden = el("refreshStatus").hidden = true;
  text("observation","");
  if (hosted) {
    el("connection").hidden = true;
    el("reviews").replaceChildren();
  }
  if (forget && !hosted) {
    try { sessionStorage.removeItem(tokenKey); } catch { /* Storage blocked. */ }
  }
  clearRead();
  ++journalRequest;
  el("activity").open = false;
  text("journal","");
  text("journalNotice","");
  token = session = catalog = view = null;
  editable = [];
  el("layout").inert = false;
  text("receipt","");
  trail.length = 0;
  el("criteria").reset();
  el("field").length = 1;
  text("scope","");
  text("title","");
  for (const id of ["fields","table","object","links","actions","purpose","access","keylabel","result"]) text(id, "");
  el("read").reset();
  el("login").reset();
  el("login").hidden = hosted && !el("token").options.length;
  el("workspace").hidden = el("disconnect").hidden = true;
  el("token").focus();
}

function failure(error) {
  const message = error instanceof TypeError ? "Cannot reach Onto. Check the connection and reconnect." : error.message;
  if (error instanceof TypeError || message.startsWith("Access refused")) reset();
  text("status", message);
}

async function connect(credential) {
  token = credential;
  if (!hosted) el("token").value = "";
  const button = el("login").querySelector("button");
  button.disabled = true;
  if (hosted) el("projects").inert = true;
  try {
    if (privateProject()) {
      show(JSON.parse(await call("describe",{})),[]);
    } else if (temporary) {
      const response = await fetch("/preview", {headers:{Authorization:"Bearer "+token},redirect:"error"});
      if (!response.ok) throw new Error("Access refused. Reconnect with the current token.");
      show({objects:await response.json(),purpose:"Temporary preview"}, []);
      text("endpoint",location.origin);
      text("access","Read-only snapshot. Rerun onto init to refresh. No project saved.");
    } else {
      await rpc("initialize", {protocolVersion:"2025-11-25", capabilities:{}, clientInfo:{name:"explorer",version:"1"}});
      await rpc("notifications/initialized");
      const description = JSON.parse(await call("describe", {}));
      show(description, (await rpc("tools/list")).tools);
      if (hosted) showConnection(token);
    }
    if (hosted) return;
    try { sessionStorage.setItem(tokenKey, token); }
    catch { text("status", "Tab storage unavailable. Refreshing will require your token again."); }
  } catch (error) { reset(); failure(error); }
  finally { button.disabled = false; if (hosted) el("projects").inert = false; }
}

el("login").onsubmit = event => {
  event.preventDefault();
  connect(el("token").value.trim());
};

window.addEventListener("pageshow", () => {
  if (hosted) return;
  let saved;
  try { saved = sessionStorage.getItem(tokenKey); } catch { return; }
  if (saved && !token) connect(saved);
});

function disconnect(forget) {
  if (session) fetch(mcpPath, {method:"DELETE", redirect:"error", keepalive:true,
    headers:{...credentials(), "Mcp-Session-Id":session}}).catch(() => {});
  reset(forget);
}
el("disconnect").onclick = () => disconnect(true);
window.addEventListener("pagehide", () => disconnect(false));
