async function identities() {
  const current = attempt, name = view.name;
  text("title", "Reconcile records · "+name);
  text("notice", "Checking current sources…");
  const managed = privateProject() && managedReview(token.slice(8),name);
  const request = async (operation, args={}) => {
    if (managed) return managed(operation,args);
    const response = await fetch("/reconcile", {
      method:"POST", cache:"no-store", redirect:"error",
      headers:{"Content-Type":"application/json", Authorization:"Bearer "+token, "Mcp-Session-Id":session},
      body:JSON.stringify({operation,view:name,...args})
    });
    if (!response.ok) throw Error("Review unavailable");
    return JSON.parse(await response.text(),(_,v,ctx)=>typeof v==="number" && !Number.isSafeInteger(v) ? ctx?.source ?? v : v);
  };
  function retry() {
    if (current!==attempt) return;
    clearRead();
    text("notice","Review changed or incomplete. Check the sources and decision history, then scan again.");
    button("result","Scan again",render);
  }
  try {
    const report=await request("scan");
    if (current!==attempt) return;
    text("notice",Object.entries(report.counts).map(([k,v])=>v+" "+k.replaceAll("_"," ")).join(" · "));
    const list=add("result","div","");
    const preview=add("result","section","");
    const compare=(parent,title,values)=>{
      const card=add(parent,"section","");
      add(card,"h3",title);
      const dl=add(card,"dl","");
      for (const [field,value] of Object.entries(values||{})) {
        add(dl,"dt",field);
        add(dl,"dd",value==null || value==="" ? "Missing" : String(value));
      }
      return card;
    };
    const showOutput=(parent,title,out)=>{
      const card=add(parent,"section","");
      add(card,"h3",title);
      if (!out) return add(card,"p","No published record");
      for (const [field,item] of Object.entries(out.fields)) {
        add(card,"p",field+" · "+(item.value??"—")+" · "+item.state+" "+item.contributors.map(c=>c.source+" "+c.key).join(", "));
      }
    };
    for (const row of report.anchors) {
      const panel=add(list,"details","");
      add(panel,"summary",row.source+" "+row.anchor+" · "+row.state.replaceAll("_"," "));
      add(panel,"h2","Identity");
      const cards=add(panel,"div","");
      cards.className="identityCards";
      compare(cards,row.source+" "+row.anchor,row.values);
      const selected=new Map();
      const reason=add(panel,"label","Reason for decision");
      const input=add(reason,"input","");
      input.required=true; input.maxLength=1024;
      const propose=async action=>{
        if (!input.value.trim()) {input.focus();input.reportValidity();return;}
        try {
          list.inert=true;
          const result=await request("preview",{action:{anchor:row.anchor,...action},reason:input.value,revision:report.revision});
          if (current!==attempt) return;
          list.hidden=true;
          preview.replaceChildren();
          const heading=add(preview,"h2","Review "+action.kind+" · "+row.anchor);
          heading.tabIndex=-1;heading.focus();
          const selection=action.members ? Object.entries(action.members).map(([s,k])=>s+" "+k).join(", ") :
            [action.source,action.key,action.field].filter(Boolean).join(" ");
          add(preview,"p",selection+" · "+result.reason);
          if (result.invalidated.length) add(preview,"p","Review these field choices again · "+result.invalidated.join(", "));
          const change=add(preview,"div","");
          change.className="identityCards";
          showOutput(change,"Before",result.before);
          showOutput(change,"After",result.after);
          const ambiguous=result.competing;
          if (ambiguous) for (const c of row.candidates)
            add(preview,"p",c.source+" "+c.key+" · matches "+c.anchors.join(", "));
          const ack=add(preview,"label","");
          ack.hidden=!ambiguous;
          const check=add(ack,"input","");check.type="checkbox";
          ack.append("I checked the competing matches");
          const confirm=button(preview,"Confirm decision",async()=>{
            confirm.disabled=true;
            try {
              const saved=await request("confirm",{decision:result.decision,acknowledge:check.checked});
              if (current!==attempt) return;
              text("receipt","Recorded decision "+saved.recorded);
              render();
            } catch {retry();}
          });
          confirm.className="primary";
          confirm.disabled=ambiguous;
          check.onchange=()=>{confirm.disabled=!check.checked;};
          button(preview,"Cancel",async()=>{
            confirm.disabled=true;
            try { await request("cancel"); }
            catch {retry();return;}
            preview.replaceChildren();list.inert=list.hidden=false;input.focus();
          });
        } catch {retry();}
      };
      for (const c of row.candidates) {
        const card=compare(cards,c.source+" "+c.key,c.values);
        add(card,"p",c.state+" · "+c.matches.map(m=>m.join(" + ")).join(" or "));
        if (c.anchors.length>1) add(card,"p","Competing anchors · "+c.anchors.join(", "));
        if (c.state==="proposed") {
          const label=add(card,"label","");
          const radio=add(label,"input","");
          radio.type="radio";radio.name=JSON.stringify([row.anchor,c.source]);
          radio.onchange=()=>selected.set(c.source,c.key);
          label.append("Select "+c.source+" "+c.key);
          button(card,"Reject "+c.key,()=>propose({kind:"reject",source:c.source,key:c.key}));
        }
      }
      if (row.candidates.some(c=>c.state==="proposed")) button(panel,"Preview selected matches",()=>{
        if (!selected.size) return text("notice","Select at least one candidate.");
        propose({kind:"confirm",members:Object.fromEntries(selected)});
      });
      for (const [source,key] of Object.entries(row.members))
        button(panel,"Detach "+source+" "+key,()=>propose({kind:"detach",source}));
      if (row.output) {
        add(panel,"h2","Field conflicts");
        showOutput(panel,"Published values",row.output);
        for (const [field,item] of Object.entries(row.output.fields)) if (item.disagreement) {
          for (const {source,values} of [row,...row.candidates.filter(c=>c.state==="confirmed")]) {
            if (values[field]!=null && String(values[field]).trim())
              button(panel,"Use "+source+" "+field,()=>propose({kind:"choose",source,field}));
          }
        }
      }
      if (row.history.length) {
        const history=add(panel,"details","");
        add(history,"summary","Decision history");
        for (const e of row.history) add(history,"p",e.at+" · "+e.actor+" · "+JSON.stringify(e.operation)+" · "+e.reason+" · "+e.decision);
        button(history,"Reverse last decision",()=>propose({kind:"reverse",key:row.history.at(-1).decision}));
      }
    }
    if (report.unattached.length) add(list,"h2","Unmatched records");
    for (const c of report.unattached) compare(list,c.source+" "+c.key,c.values);
  } catch {retry();}
}
