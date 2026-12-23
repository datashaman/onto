
let pending, undoDraft, controller, turns=[], generation=0;
function stopSend() {
  generation++;
  if (controller) {
    controller.abort();
    request("cancel").catch(()=>{});
    controller=null;
  }
  if (el("sendTurn")) {
    el("sendTurn").onclick=null;
    el("sendTurn").hidden=true;
    el("outgoing").replaceChildren();
    el("prepareTurn").disabled=false;
    el("stopTurn").hidden=true;
  }
}
function resetProposal() {
  stopSend();
  pending=undoDraft=null;
  el("proposal").replaceChildren();
  el("undoTurn").hidden=true;
  el("localDraft").value=JSON.stringify(model,null,2);
  el("sharedDraft").checked=!!model.security;
  contextFields(model);
}
function clearAssist() {
  stopSend();
  pending=undoDraft=null;
  turns=[];
  el("assist").replaceChildren();
  el("assist").hidden=true;
}
function contextFields(doc) {
  const parent=el("context");
  const previous=new Map([...parent.querySelectorAll("input")].map(i=>[i.value,i.checked]));
  parent.replaceChildren();
  for (const group of ["objects","purposes","actions"]) for (const key of keys(doc[group])) {
    const item=doc[group][key];
    for (const part of ["",...["sql","rules","approval","quality"].filter(k=>has(item,k))]) {
      const path=[group,key,part].filter(Boolean).join("/");
      const label=add(parent,"label","");
      const input=add(label,"input","");
      input.type="checkbox"; input.value=path;
      input.checked=previous.get(path) ?? !part;
      label.append(path);
    }
  }
}
function setupAssist() {
  clearAssist();
  const cfg=opening.assist;
  if (!cfg) return;
  const box=el("assist");
  box.hidden=false;
  add(box,"h2","Describe a change");
  add(box,"p",cfg.model+" · "+cfg.endpoint);
  add(box,"p","Only Send contacts the model. Names and messages may be sensitive. Hosted providers may retain them.");
  const context=add(box,"details","");
  add(context,"summary","Choose schema and expressions to share");
  add(context,"div","").id="context";
  const local=add(box,"details","");
  add(local,"summary","Local source bindings and private settings");
  const bindings=add(add(local,"label","Source bindings · JSON mapping of short names to source locations"),"textarea","");
  bindings.value="{}"; bindings.placeholder='{"orders":"orders.csv"}';
  add(local,"p","Only binding names are sent. Edit private values, shared security, tenant keys, filters and execution here. Review the complete candidate before accepting.");
  const draft=add(add(local,"label","Local draft JSON"),"textarea","");
  draft.id="localDraft"; draft.rows=10;
  const shared=add(add(local,"label","Create a shared project"),"input","");
  shared.id="sharedDraft";shared.type="checkbox"; shared.parentElement.hidden=!cfg.new;
  button(local,"Review local settings",async()=>{
    stopSend();
    const id=generation;
    try {
      const {model:doc}=await request("parse",{document:draft.value});
      if (id!==generation) return;
      if (cfg.new && !!doc?.security!==shared.checked) throw Error("Check shared mode and security settings.");
      await propose(doc,id);
    } catch(e){if(id===generation) status.textContent=e.message;}
  });
  const log=add(box,"div","");
  log.setAttribute("aria-live","polite");
  const prompt=add(add(box,"label","Request or follow-up"),"textarea","");
  prompt.id="authorPrompt";
  prompt.rows=3;
  prompt.placeholder="What should people be able to see or change?";
  const status=add(box,"p","");
  status.setAttribute("role","status"); status.id="turnStatus";
  status.textContent="For smaller models, select relevant objects and request one change at a time.";
  const outgoing=add(box,"div",""); outgoing.id="outgoing";
  const bar=add(box,"div","");bar.className="bar";
  for(const field of [context,prompt,bindings,draft,shared]) field.oninput=()=>{stopSend();status.textContent="";};
  const prepare=button(bar,"Preview messages",async()=>{
    stopSend();
    const id=generation;
    try {
      const input={prompt:prompt.value,history:turns,model:pending?.model||model,bindings:JSON.parse(bindings.value),
        include:[...context.querySelectorAll("input:checked")].map(i=>i.value)};
      const {messages}=await request("prepare",input);
      if(id!==generation) return;
      add(outgoing,"h3","Outgoing messages");
      for(const m of messages) add(outgoing,"pre",m.role+"\n"+m.content);
      status.textContent="Check each message before sending.";
      send.hidden=false;
      send.onclick=async()=>{
        if(id!==generation||controller) return;
        controller=new AbortController();
        prepare.disabled=true; send.hidden=true; stop.hidden=false;
        status.textContent="Waiting for the model…";
        try {
          const reply=await request("send",{...input,messages},controller.signal);
          if(id!==generation) return;
          controller=null;
          turns.push({role:"user",content:input.prompt});
          add(log,"p","You · "+input.prompt);
          if(reply.kind==="proposal") await propose(reply.model,id);
          if(id!==generation) return;
          if(reply.text) {
            turns.push({role:"assistant",content:reply.text});
            add(log,"p",reply.kind+" · "+reply.text);
            status.textContent="Model response. See Access preview below for local policy decisions.";
          }
          prompt.value="";
          stopSend();
          if(reply.text) prompt.focus();
        } catch(e) {
          if(id===generation){controller=null;stopSend();status.textContent=e.message+" Preview again to retry.";}
        }
      };
    } catch(e){if(id===generation) status.textContent=e.message;}
  });
  prepare.id="prepareTurn";
  const send=button(bar,"Send",()=>{});send.id="sendTurn";send.className="primary";
  const stop=button(bar,"Cancel",()=>{stopSend();status.textContent="Cancelled.";});stop.id="stopTurn";
  button(bar,"Clear conversation",()=>{
    turns=[];log.replaceChildren();prompt.value="";status.textContent="";
    changed();show("review");
  });
  const undo=button(bar,"Undo last proposal",()=>{
    model=undoDraft;changed();show("review");
  });undo.id="undoTurn";
  add(box,"div","").id="proposal";
}
async function propose(doc,id) {
  const report=await request("validate",{model:doc});
  if (generation!==id) return;
  if (!report.review) throw Error("Add a source before accepting.");
  pending={model:doc,report};
  contextFields(doc);
  el("localDraft").value=JSON.stringify(doc,null,2);
  const box=el("proposal");box.replaceChildren();
  const title=add(box,"h2","Proposed changes");title.tabIndex=-1;
  const focus=keys(doc.objects).find(k=>JSON.stringify(doc.objects[k])!==JSON.stringify(model.objects[k]))||keys(doc.objects)[0];
  const graph=add(box,"div","");
  const edges=Object.entries(doc.objects).flatMap(([from,o])=>Object.entries(o.links||{}).map(([label,l])=>({from,label,to:l.to,forward:true,incoming:true})));
  function draw(name,edge) {
    graph.replaceChildren();
    drawGraph(doc.objects,{name,edge},edges,k=>draw(k),(k,l)=>draw(k,k+"."+l),"Proposed structure · see policy decisions below",true,graph);
  }
  if(focus) draw(focus);
  const delta=add(box,"div","");
  for(const group of ["objects","purposes","actions","security"]) {
    const before=model[group]||{}, after=doc[group]||{};
    for(const k of new Set([...keys(before),...keys(after)])) {
      if(JSON.stringify(before[k])===JSON.stringify(after[k])) continue;
      add(delta,"h3",group+" / "+k);
      add(delta,"pre","− "+JSON.stringify(before[k]??null,null,2)+"\n+ "+JSON.stringify(after[k]??null,null,2));
    }
  }
  add(box,"p","Configuration valid. Review cumulative policy and YAML changes below. Derived results have independent grants. Source columns, SQL, joins and rule boundaries remain unchecked.");
  const changes=add(box,"div",""), access=add(box,"div","");
  renderReview(report,doc,changes,access);
  const label=add(box,"label","");
  const ack=add(label,"input","");ack.type="checkbox";
  label.append("I confirm the physical columns, access, identity, execution, removals, SQL and rule changes shown.");
  const accept=button(box,"Accept into draft",async()=>{
    const current=pending;
    try {
      await request("accept",{model:doc,review:report.review,acknowledge:ack.checked});
      if(current!==pending)return;
      const old=model;model=doc;changed();undoDraft=old;el("undoTurn").hidden=false;
      el("turnStatus").textContent="Accepted into draft.";show("review");
    } catch(e){if(current===pending)el("turnStatus").textContent=e.message;}
  });
  accept.disabled=true;ack.onchange=()=>accept.disabled=!ack.checked;
  button(box,"Revise",()=>el("authorPrompt").focus());
  button(box,"Discard proposal",()=>{changed();el("turnStatus").textContent="Proposal discarded.";});
  el("turnStatus").textContent="Review the proposal before accepting.";
  el("download").disabled=true;
  title.focus();
}
