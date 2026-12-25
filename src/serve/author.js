"use strict";
const el = id => document.getElementById(id);
const keys = obj => Object.keys(obj || {}).sort();
const has = (obj,key) => Object.hasOwn(obj || {},key);
const panel = el("form");
let approvals = [], drift = false;
let token, opening, model, page, name, selected, dirty, timer, revision = 0, preview;
async function request(operation,extra={},signal) {
  const response = await fetch("/author", {
    method:"POST", cache:"no-store", redirect:"error",
    headers:{"Content-Type":"application/json",Authorization:"Bearer "+token},
    signal,body:JSON.stringify({operation,model,approvals,tab:opening?.assist?.tab,...extra})
  });
  if (!response.ok) throw Error(response.status === 401 ? "Check the private operator token." :
    response.status === 413 ? "Configuration exceeds the server limit." : "Request failed. Check the author server.");
  const data = await response.json();
  if (data.error) throw Error(data.error);
  return data;
}
function message(value,error=false) {
  el("message").textContent = value;
  el("message").classList.toggle("error",error);
  el("retry").hidden = !error;
}
let importSequence = 0;
function clearIncoming() {
  ++importSequence;
  el("incomingDraft").replaceChildren();
  el("proposalFile").value = "";
  el("proposalMessage").textContent = "";
}
function transferMessage(value) { el("proposalMessage").textContent = value; }
el("saveProposal").onclick = async () => {
  const current = revision;
  const note = el("proposalNote").value.trim();
  if (!preview || !note) return transferMessage("Check the draft and describe your change first.");
  try {
    const file = await request("proposal",{note});
    if (current !== revision) return;
    const a = document.createElement("a");
    a.download = "ontology.proposal.json";
    a.href = URL.createObjectURL(new Blob([JSON.stringify(file)],{type:"application/json"}));
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href),1000);
    transferMessage("Proposal downloaded. Your project is unchanged.");
  } catch (error) {
    if (current === revision) transferMessage(error.message);
  }
};
el("proposalFile").onchange = async event => {
  const file = event.target.files[0];
  clearIncoming();
  if (!file) return;
  if (file.size > 1024*1024) return transferMessage("Choose a proposal under 1 MiB.");
  const ticket = importSequence;
  transferMessage("Checking proposal against the opening version…");
  try {
    const document = await file.text();
    if (ticket !== importSequence) return;
    const incoming = await request("inspect_proposal",{document,model:undefined});
    if (ticket !== importSequence) return;
    transferMessage("Compared with the opening version. Your own draft is unchanged.");
    const panel = el("incomingDraft");
    add(panel,"h2","Incoming proposal");
    add(panel,"p",incoming.note);
    const report = add(panel,"div","");
    const access = add(panel,"div","");
    renderReview(incoming.review,incoming.model,report,access);
    const controls = add(panel,"div","");
    controls.className = "bar";
    button(controls,"Use as draft",() => {
      if (ticket !== importSequence || (dirty && !confirm("Replace your current draft with this proposal?"))) return;
      model = structuredClone(incoming.model);
      el("proposalNote").value = incoming.note;
      changed();
      show("review");
    });
    button(controls,"Dismiss proposal",clearIncoming);
  } catch (error) {
    if (ticket === importSequence) transferMessage(error.message);
  }
};

function invalidate() {
  clearIncoming();
  el("saveProposal").disabled = true;
  clearTimeout(timer);
  revision++;
  preview = undefined;
  el("download").disabled = true;
  el("access").replaceChildren();
  el("changes").replaceChildren();
}
function changed() {
  if (opening?.assist) resetProposal();
  invalidate();
  dirty = JSON.stringify(model) !== JSON.stringify(opening.model);
  el("state").textContent = dirty ? "Unsaved draft" : "Opening version";
  message("Checking configuration…");
  if (drift && !dirty) { message("Choose a repair to review."); return; }
  timer = setTimeout(() => validate(revision),180);
}
async function validate(id) {
  try {
    const result = await request("validate");
    if (id !== revision) return;
    preview = result;
    el("saveProposal").disabled = !dirty;
    renderReview();
    message(drift ? "Configuration valid · Sources rechecked at download" : "Configuration valid · Offline checks only");
    el("download").disabled = !!opening.assist && (!preview.review || !!pending);
  } catch (e) {
    if (id === revision) message(e.message,true);
  }
}
el("retry").onclick = changed;
el("login").onsubmit = async e => {
  e.preventDefault();
  const id = ++revision;
  token = el("token").value.trim();
  el("token").value = "";
  el("status").textContent = "Opening…";
  try {
    const data = await request("open");
    if (id !== revision) return;
    opening = data;
    el("login").hidden = true;
    el("workspace").hidden = el("disconnect").hidden = false;
    reset();
  } catch (e) {
    if (id === revision) { token = undefined; el("status").textContent = e.message; }
  }
};
const dismissed = new Set();
function reset() {
  el("proposalNote").value = "";
  dismissed.clear();
  approvals = [];
  drift = opening.scan?.basis === "baseline";
  el("suggest").textContent = drift ? "Schema drift" : "Suggested relationships";
  el("preview").querySelector("p").hidden = drift;
  el("suggest").hidden = !opening.scan;
  model = structuredClone(opening.model);
  el("exchange").hidden = el("currentDraft").hidden = !!(opening.scan || opening.assist);
  setupAssist();
  changed();
  show(opening.scan ? "suggestions" : "objects",keys(model.objects)[0]);
}
window.onbeforeunload = e => {
  if (dirty) { e.preventDefault(); e.returnValue = true; }
};
el("disconnect").onclick = () => {
  if (dirty && !confirm("Disconnect and lose this draft?")) return;
  invalidate();
  if (opening.assist) { request("close").catch(()=>{}); clearAssist(); }
  token = model = opening = name = selected = undefined;
  el("proposalNote").value = "";
  dismissed.clear();
  dirty = false;
  for (const id of ["form","result","sidebar","state","status","message"]) el(id).replaceChildren();
  el("workspace").hidden = el("disconnect").hidden = true;
  el("login").hidden = false;
  el("token").focus();
};
el("download").onclick = async () => {
  const id = revision;
  el("download").disabled = true;
  try {
    if (opening.assist) {
      if (!confirm("Approve this exact draft including all listed grants, physical columns, removals, identity, execution, SQL and rule changes?")) {
        el("download").disabled=false; return;
      }
      await request("accept",{review:preview.review,acknowledge:true});
      if (id !== revision) return;
    }
    const data = await request("export");
    if (id !== revision) return;
    if (data.yaml !== preview.yaml) throw Error("Preview changed. Validate again.");
    const a = document.createElement("a");
    a.download = "ontology.yaml";
    a.href = URL.createObjectURL(new Blob([data.yaml],{type:"application/yaml"}));
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href),1000);
    dirty = false;
    el("state").textContent = "Downloaded · Project unchanged";
    if (opening.assist) { invalidate(); await validate(revision); return; }
    el("download").disabled = !!opening.assist && (!preview.review || !!pending);
  } catch (e) {
    if (id === revision) message(e.message,true);
  }
};
function field(parent,label,value,options,update) {
  const input = add(add(parent,"label",label),options ? "select" : "input","");
  if (options) for (const option of new Set(["",...options,value])) input.add(new Option(option || "Choose…",option));
  input.value = value;
  input.setAttribute("aria-describedby","message");
  input.oninput = () => { update(input.value); changed(); };
  return input;
}
function check(parent,label,values,value,save) {
  const row = add(parent,"label",label);
  const box = add(row,"input","");
  row.prepend(box);
  box.type = "checkbox";
  box.checked = values.includes(value);
  box.onchange = () => {
    save(box.checked ? [...values,value] : values.filter(v => v !== value));
    changed();
    show(page,name,selected,label);
  };
}
function create(parent,kind,exists,save) {
  const form = add(parent,"form","");
  form.className = "bar";
  const input = add(add(form,"label",kind+" name"),"input","");
  input.required = true;
  input.autocomplete = "off";
  input.oninput = () => input.setCustomValidity("");
  add(form,"button","Add "+kind.toLowerCase());
  form.onsubmit = e => {
    e.preventDefault();
    const key = input.value.trim();
    if (!/^[A-Za-z0-9_-]+$/.test(key) || exists(key)) {
      input.setCustomValidity("Use a unique name with letters, digits, underscores or hyphens.");
      input.reportValidity();
      return;
    }
    save(key);
    changed();
    show(page,name,selected);
  };
}
function remove(parent,label,items,key) {
  button(parent,"Remove "+label,() => {
    delete items[key];
    changed();
    show(page,items === model[page] ? keys(items)[0] : name);
  });
}
function scanInputs(draft) {
  const objects = Object.entries(draft.objects).map(([key,{links,...rest}]) => [key,rest]);
  return JSON.stringify([objects,draft.purposes]);
}

function driftReview() {
  const heading = add(panel,"h1","Schema drift");
  heading.tabIndex = -1;
  heading.focus();
  add(panel,"p","Confirm the meaning with the source owner. Renaming breaks external queries using the old name. Download rechecks live sources.");
  for (const f of opening.scan.findings) {
    add(panel,"strong",[f.severity,f.object,f.column,f.kind,f.before,"→",f.after].filter(Boolean).join(" "));
    if (f.kind === "nullability") add(panel,"p","Nullable "+f.before_nullable+" → "+f.after_nullable);
    if (f.inferred) add(panel,"p","Type inferred from observed values");
    for (const r of f.affected) add(panel,"p",r.certainty+" · "+r.reference);
  }
  for (const item of opening.scan.suggestions) {
    const {object,old,new:next,grants,blocker,evidence} = item;
    const title = object+"."+old+" → "+next;
    const card = add(panel,"section","");
    add(card,"h2",title);
    if (blocker) { add(card,"p",blocker); continue; }
    if (dismissed.has(item)) {
      button(card,"Undo dismissal",() => { dismissed.delete(item); show("suggestions"); });
      continue;
    }
    add(card,"p",evidence);
    const obj = model.objects[object];
    const accepted = !has(obj.properties,old);
    const boxes = grants.map(grant => {
      const box = add(add(card,"label","Approve "+grant),"input","");
      box.type = "checkbox";
      box.disabled = box.checked = accepted;
      return box;
    });
    const apply = button(card,accepted ? "Undo rename" : "Accept rename",() => {
      const [from,to] = accepted ? [next,old] : [old,next];
      obj.properties = {...obj.properties,[to]:obj.properties[from]};
      delete obj.properties[from];
      for (const link of Object.values(obj.links || {})) if (link.via === from) link.via = to;
      for (const p of Object.values(model.purposes))
        p.reads = p.reads.map(r => r === object+"."+from ? object+"."+to : r);
      approvals = opening.scan.suggestions.flatMap(s => has(model.objects[s.object].properties,s.old)
        ? [] : [s.object+"."+s.old+" → "+s.new,...s.grants]);
      changed();
      show("suggestions");
    });
    apply.disabled = !accepted && boxes.length > 0;
    for (const box of boxes) box.onchange = () => { apply.disabled = boxes.some(b => !b.checked); };
    if (!accepted) button(card,"Dismiss",() => { dismissed.add(item); show("suggestions"); });
  }
}

function suggestions(focus) {
  if (drift) return driftReview();
  const heading = add(panel,"h1","Suggested relationships");
  heading.tabIndex = -1;
  heading.focus();
  if (scanInputs(model) !== scanInputs(opening.model)) {
    add(panel,"p","Evidence expired. Save your changes and rerun onto discover --links.").className = "warning";
    return;
  }
  const {purpose,observed,items,notes} = opening.scan;
  add(panel,"p",purpose+" · "+new Date(observed).toLocaleString());
  add(panel,"p","Unmatched references have no visible target in this scan. Check the business meaning before accepting.");
  for (const note of notes) add(panel,"p",note);
  let group;
  for (const item of items) {
    const {from,via,to,title,evidence,reason} = item;
    const obj = model.objects[from];
    const links = Object.entries(obj.links || {});
    const id = from+"."+via;
    if (group !== id) {
      group = id;
      add(panel,"h2",id);
    }
    const card = add(panel,"section","");
    add(card,"strong",title);
    const applied = links.find(([k,l]) => l.via === via && items.some(s => s.from === from && s.via === via && s.to === l.to));
    if (applied) {
      if (applied[1].to === to) button(card,"View "+applied[0],() => show("objects",from,applied[0]));
      else add(card,"p","Another destination is selected for this field.");
      continue;
    }
    const redraw = () => show("suggestions",undefined,undefined,item);
    if (dismissed.has(item)) {
      const undo = button(card,"Undo dismissal",() => { dismissed.delete(item); redraw(); });
      if (item === focus) undo.focus();
      continue;
    }
    add(card,"p",evidence);
    add(card,"p",reason);
    const form = add(card,"form","");
    form.className = "bar";
    const input = add(add(form,"label","Link name"),"input","");
    input.required = true;
    input.pattern = "[A-Za-z0-9_\\-]+";
    input.value = via.match(/^(.+)_id$/i)?.[1] || to;
    input.oninput = () => input.setCustomValidity("");
    if (item === focus) input.focus();
    add(form,"button","Accept").className = "primary";
    button(form,"Dismiss",() => { dismissed.add(item); redraw(); });
    form.onsubmit = event => {
      event.preventDefault();
      const key = input.value;
      if (has(obj.links,key) || has(obj.properties,key)) {
        input.setCustomValidity("Choose a name distinct from fields and existing links.");
        input.reportValidity();
        return;
      }
      obj.links = {...obj.links,[key]:{via,to}};
      changed();
      show("objects",from,key);
    };
  }
}

el("suggest").onclick = () => show("suggestions");
function show(section,key,edge,restore) {
  page = section; name = key; selected = edge;
  const review = page === "review";
  el("suggest").setAttribute("aria-pressed",page === "suggestions");
  const side = el("sidebar");
  for (const node of [side,panel,el("result")]) node.replaceChildren();
  el("preview").hidden = !review;
  for (const [id,group,title] of [["edit","objects","Objects"],["policies","purposes","Purposes"],["reviewBtn","review","Review"]]) {
    el(id).hidden = drift && group !== "review";
    if (el(id).hidden) continue;
    el(id).onclick = () => show(group,keys(model[group])[0]);
    el(id).setAttribute("aria-pressed",page === group);
    if (group === "review") continue;
    add(side,"h2",title);
    for (const item of keys(model[group])) {
      const b = button(side,item,() => show(group,item));
      if (page === group && item === name) b.setAttribute("aria-current","true");
    }
  }
  button(side,"Discard changes",() => { if (confirm("Restore the opening document?")) reset(); });
  if (page === "suggestions") return suggestions(restore);
  if (review) { el("preview").querySelector("h1").focus(); return; }
  const objects = page === "objects", items = model[page];
  const heading = add(panel,"h1",name || (objects ? "Objects" : "Purposes"));
  heading.tabIndex = -1;
  create(panel,objects ? "Object" : "Purpose",k => has(items,k),k => {
    model[page] = {...items,[k]:objects ? {source:"",properties:{},key:""} : {reads:[]}};
    name = k; selected = undefined;
  });
  if (name) {
    if (!has(opening.model[page],name)) remove(panel,name,items,name);
    if (objects) objectForm(items[name]);
    else purposeForm(items[name]);
  }
  const target = restore && [...panel.querySelectorAll("label")].find(l => l.textContent === restore)?.querySelector("input");
  (target || (edge && el("relationship")) || heading).focus();
}
function httpForm(panel,options) {
  const section = add(panel,"section","");
  add(section,"h2","HTTP collection");
  add(section,"p","Use rest://alias with a fixed HTTPS endpoint in ALIAS_HTTP_URL. Keep credentials outside the project.");
  field(section,"Authentication",options.auth,["bearer","api_key","none"],v => options.auth=v);
  field(section,"Array field",options.items || "",null,v => {
    if (v) options.items=v; else delete options.items;
  });
  const number = (parent,label,obj,key,max,min) => {
    const input = field(parent,label,String(obj[key] ?? ""),null,v => {
      if (v === "" && !min) delete obj[key]; else obj[key]=v === "" ? "" : Number(v);
    });
    input.type = "number"; input.min = min; input.max = max;
  };
  number(section,"Cache seconds",options,"cache_seconds",300,0);
  const modes = ["cursor","offset","next"];
  const mode = modes.find(k => options[k]) || "";
  const details = add(section,"div","");
  function display(k) {
    details.replaceChildren();
    if (!k) return;
    const page = options[k];
    field(details,"Query parameter",page.param,null,v => page.param=v);
    if (k === "offset") {
      field(details,"Limit parameter",page.limit,null,v => page.limit=v);
      number(details,"Page size",page,"size",1000,1);
    } else {
      const key = k === "cursor" ? "next" : "field";
      field(details,"Continuation field",page[key],null,v => page[key]=v);
    }
  }
  const pagination = field(section,"Pagination",mode,modes,k => {
    for (const m of modes) delete options[m];
    if (k) options[k] = {cursor:{param:"after",next:"next_cursor"},offset:{param:"offset",limit:"limit",size:100},next:{param:"after",field:"next"}}[k];
    display(k);
  });
  pagination.options[0].text="Single response";
  section.append(details);
  display(mode);
  return section;
}
function objectForm(obj) {
  const original = has(opening.model.objects,name) ? opening.model.objects[name] : undefined;
  const columns = keys(obj.properties);
  if (obj.sql !== undefined) {
    add(panel,"h2","Derived object · Read only");
    add(panel,"pre",obj.sql);
    add(panel,"p","Key "+obj.key+" · "+columns.join(", "));
    for (const [label,link] of Object.entries(obj.links || {})) {
      const line = add(panel,"p",label+" · "+link.via+" → "+link.to+"."+model.objects[link.to].key);
      if (selected === label) { line.id="relationship"; line.tabIndex=-1; }
    }
  } else {
    const sources = add(panel,"datalist","");
    sources.id = "sources";
    for (const o of Object.values(model.objects)) if (o.source) add(sources,"option",o.source);
    const source = field(panel,"Source · file, spreadsheet, REST, folder, S3 or database",obj.source,null,v => obj.source=v);
    source.setAttribute("list","sources");
    const row = add(panel,"div",""); row.className = "bar";
    const format = field(row,"Format",obj.format || "",["json","parquet"],v => {
      if (v) obj.format=v; else delete obj.format;
    });
    const typed = () => /^(xlsx|sheets|rest):/.test(obj.source);
    const options = obj.http || {auth:"bearer"};
    let http;

    const types = new Map();
    const inferred = () => {
      const remote = obj.source.startsWith("rest:");
      if (remote) {
        obj.http = options;
        if (!http) { http = httpForm(panel,options); row.after(http); }
      } else delete obj.http;
      if (http) http.hidden = !remote;
      format.disabled = typed();
      format.options[0].text = remote ? "HTTP JSON" : typed() ? "Spreadsheet" : obj.source.endsWith(".csv") ? "CSV (.csv)" : "Infer from path";
      for (const [property,select] of types) {
        select.parentElement.hidden = !typed();
        if (typed() && select.value) property.type = select.value;
        else delete property.type;
      }
    };
    inferred();
    source.addEventListener("input",() => {
      if (typed()) { delete obj.format; format.value = ""; }
      inferred();
    });
    field(row,"Key",obj.key,columns,v => obj.key=v);
    add(panel,"p","Use exact column names. For databases use sqlite://./file.db#table or mysql://alias/schema/table. MariaDB and PostgreSQL use mariadb:// and postgres://.");
    add(panel,"p","For HTTP use rest://alias. For spreadsheets use xlsx://./file.xlsx#Tab or sheets://alias/tab_id. Choose a permanent text or integer key. Review existing edits before changing the source, key or types.");
    if (obj.quality) {
      add(panel,"h2","Source quality · check every "+obj.quality.check_every);
      for (const group of [obj.quality.rules,obj.quality.anomalies])
        for (const [name,check] of Object.entries(group || {}))
          add(panel,"p",name+" · "+JSON.stringify(check));
    }
    add(panel,"h2","Properties");
    for (const column of columns) {
      const property = obj.properties[column];
      const line = add(panel,"section",""); line.className = "bar";
      add(line,"strong",column);
      if (obj.freshness?.field === column)
        add(line,"span","Freshness · maximum age "+obj.freshness.max_age+" · check every "+obj.freshness.check_every);
      const type = field(line,column+" · type",property.type || "",["text","integer","real","boolean"],v => {
        if (v) property.type=v; else delete property.type;
      });
      types.set(property,type);
      type.parentElement.hidden = !typed();
      for (const tag of new Set(["identifier","personal",...(property.tags || [])])) {
        check(line,column+" · "+tag,property.tags || [],tag,v => property.tags=v);
      }
      if (!has(original?.properties,column)) remove(line,column,obj.properties,column);
    }
    create(panel,"Property",k => has(obj.properties,k)||has(obj.links,k),k => obj.properties = {...obj.properties,[k]:{}});
    add(panel,"h2","Relationships");
    for (const key of keys(obj.links)) {
      const link = obj.links[key];
      const line = add(panel,"section","");
      const title = add(line,"strong",key);
      if (key === selected) { title.id = "relationship"; title.tabIndex = -1; }
      const row = add(line,"div",""); row.className = "bar";
      field(row,key+" · via",link.via,columns,v => link.via=v);
      const target = field(row,key+" · to",link.to,keys(model.objects),v => link.to=v);
      target.onchange = () => show(page,name,key);
      if (has(model.objects,link.to)) button(line,"Open "+link.to+" · key "+model.objects[link.to].key,() => show(page,link.to));
      remove(line,"relationship "+key,obj.links,key);
    }
    create(panel,"Relationship",k => has(obj.links,k)||has(obj.properties,k),k => {
      obj.links = {...obj.links,[k]:{via:"",to:""}}; selected=k;
    });
  }
  for (const [action,a] of Object.entries(model.actions || {})) {
    if (a.on === name) add(panel,"p",action+" sets "+a.set.join(", ")+" · read-only action");
  }
  const edges = Object.entries(model.objects).flatMap(([from,o]) => Object.entries(o.links || {}).map(([label,l]) =>
    ({from,label,to:l.to,forward:true,incoming:true})));
  drawGraph(model.objects,{name,edge:selected && name+"."+selected},edges,k => show(page,k),
    (from,label) => show(page,from,label),"Object map",true);
}
function purposeForm(p) {
  const grant = (parent,value) => check(parent,value,p.reads,value,v => p.reads=v);
  add(panel,"h2","Read grants");
  add(panel,"p","Any matching grant allows a read. Wildcards include future fields. Identifier protection still applies.");
  grant(panel,"*");
  const known = new Set(["*"]);
  for (const obj of keys(model.objects)) {
    const group = add(panel,"section","");
    for (const column of ["*",...keys(model.objects[obj].properties)]) {
      const value = obj+"."+column;
      known.add(value);
      grant(group,value);
      if (column !== "*") add(group,"small","Covered by "+(p.reads.filter(v => [value,obj+".*","*"].includes(v)).join(", ") || "no grant"));
    }
  }
  for (const value of p.reads) if (!known.has(value)) grant(panel,value);
}
function decisions(access,purpose) {
  const rows = new Map();
  if (has(access,purpose)) for (const row of access[purpose]) {
    const value = row.decision;
    rows.set(row.kind.replaceAll("_"," ")+" "+row.object+"."+row.name,
      typeof value === "boolean" ? (value ? "allowed" : "denied") : value.replaceAll("_"," "));
  }
  return rows;
}
function renderReview(previewData=preview,draft=model,report=el("changes"),accessPanel=el("access")) {
  const {yaml,access,changes,notices} = previewData;

  if (previewData.impact) {
    const impact = previewData.impact;
    const block = add(report,"section","");
    block.className = "impactReview";
    add(block,"h2","Change impact");
    const summary = add(block,"div","");
    summary.className = "bar";
    for (const [key,label] of [["expand","expansions"],["reduce","reductions"],["uncertain","to review"]]) {
      const badge = add(summary,"strong",impact[key]+" "+label);
      if (impact[key] && key !== "reduce") badge.className = "warning";
    }
    const list = add(block,"dl","");
    for (const [key,label] of [["objects","Edited objects"],["purposes","Affected purposes"],["links","Related links"],
        ["derived","Dependent SQL objects"],["metrics","Metrics to check"],["outputs","Publication targets"],
        ["actions","Actions to check"],["unresolved","Unresolved SQL dependencies"]]) {
      if (!impact[key].length) continue;
      add(list,"dt",label);
      add(list,"dd",impact[key].join(", "));
    }
    add(block,"p","Dependencies are potential impacts. Check the access decisions and test the draft before replacing your file.");
  }
  add(report,"h2","Policy changes");
  for (const [object,old] of Object.entries(opening.model.objects)) {
    for (const [column,prop] of Object.entries(old.properties)) {
      if (prop.tags?.includes("identifier") && has(draft.objects[object]?.properties,column) && !draft.objects[object].properties[column].tags?.includes("identifier"))
        add(report,"p","Identifier protection removed · "+object+"."+column).className="warning";
    }
  }
  for (const notice of notices) add(report,"p",notice.replace("_"," "));
  for (const c of changes) {
    const identity = ["source","format","key","type","http"].includes(c.kind);
    const msg = add(report,"p",[c.severity,c.kind,c.purpose,c.target].filter(Boolean).join(" · ")+
      (identity ? " — Check record identity. Existing edits and snapshots will not be migrated." : ""));
    if (identity || c.severity === "expand") msg.className = "warning";
  }
  if (!changes.length && !notices.length) add(report,"p","No policy changes detected.");
  add(report,"h2","YAML diff");
  // One contiguous replacement keeps the diff linear even for a fully reformatted file.
  const a = opening.yaml.split("\n"), b = yaml.split("\n");
  let start = 0, end = 0;
  while (start < a.length && a[start] === b[start]) start++;
  while (end < Math.min(a.length,b.length)-start && a.at(-1-end) === b.at(-1-end)) end++;
  add(report,"pre",yaml === opening.yaml ? "Unchanged" : [
    ...a.slice(start,a.length-end).map(line => "- "+line),
    ...b.slice(start,b.length-end).map(line => "+ "+line)
  ].join("\n"));
  add(report,"h2","Proposed ontology.yaml");
  add(report,"pre",yaml);
  add(accessPanel,"h2","Access preview");
  for (const p of keys(access)) {
    const before = decisions(opening.access,p), after = decisions(access,p);
    const group = add(accessPanel,"details","");
    const summary = add(group,"summary",p);
    const table = add(group,"table","");
    const head = add(table,"tr","");
    for (const label of ["Capability","Opening","Draft"]) add(head,"th",label).scope="col";
    let count = 0;
    for (const key of new Set([...after.keys(),...before.keys()])) {
      const row = add(table,"tr","");
      add(row,"td",key);
      add(row,"td",before.get(key) || "Absent");
      add(row,"td",after.get(key) || "Absent");
      if (before.get(key) !== after.get(key)) {
        row.className="changed"; count++;
      }
    }
    summary.textContent += " · "+count+" changed";
    group.open = p === name || count > 0;
  }
}
