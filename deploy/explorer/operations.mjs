const runHints={
  'Source import failed':'Check the connection, source permissions and input size.',
  'SQL calculation failed':'Check access to the input and preview each step for missing columns or changed types.',
  'Discovery failed':'Check the output key for nulls or duplicates and verify the output schema.',
  'Schema change':'Compare fields and types. Publish changed schemas as a new project.',
  'Reconciliation failed':'Check the published workspace totals against their reference queries.',
  'Blocked by input':'Resolve the upstream warning or age limit before rerunning this project.',
  'Build failed':'Check the plan, policy tests and destination. Some targets may already have been updated.',
  'Stale input':'Refresh the input first, then recalculate this output.'
};
function runLabel(event) {
  const duration=event.elapsedMs==null?'':' · '+(event.elapsedMs/1000).toFixed(2)+' s';
  return event.time+' UTC · '+event.trigger+' · '+event.outcome+duration;
}
function runAlerts(p) {
  const last=p.history?.[0]?.outcome;
  const alerts=[];
  if (p.status==='Failed' && !runHints[last]) alerts.push('Scheduled run failed');
  if (runHints[last]) alerts.push(last);
  if (p.warning && !runHints[last]) alerts.push(p.warning);
  if (p.expired) alerts.push('Source older than '+p.maxHours+' h');
  if (p.overdue) alerts.push('Schedule overdue');
  return alerts;
}
function operated() {
  return savedProjects.filter(p=>!p.shared && (!p.engine || p.operate));
}
function updateOperations() {
  const projects=operated(), alerts=projects.filter(p=>runAlerts(p).length);
  el('operations').hidden=!projects.length;
  el('operations').classList.toggle('stale',!!alerts.length);
  text('operations','Operations · '+(alerts.length?alerts.length+' need attention':'No active alerts'));
  el('operations').onclick=()=>{
    showRuns((alerts[0]||projects[0]).id);
    el('ops').showModal();
  };
}
function showRuns(id) {
  const all=operated(), current=all.find(p=>p.id===id)||all[0];
  const dialog=el('ops'), panel=el('runInfo'), tree=el('lineage');
  if (!current) return dialog.close();
  const children=p=>all.filter(child=>child.transform?.input===p.id);
  const impacts=p=>children(p).flatMap(child=>[child,...impacts(child)]);
  function add(parent,tag,value,style) {
    const node=document.createElement(tag);
    if (value) node.textContent=value;
    if (style) node.className=style;
    parent.append(node);
    return node;
  }
  function branch(parent,p) {
    const li=add(parent,'li'), alerts=runAlerts(p);
    const button=add(li,'button',p.name,alerts.length?'stale':'');
    button.setAttribute('aria-pressed',String(p===current));
    const kind=p.native?'Private build':p.engine?'Managed build':p.live?'Live input':p.transform?'Transform':p.connection?'Connection':'Upload';
    add(button,'span',kind+' · '+(alerts[0]||p.history?.[0]?.outcome||p.status||'Available'));
    button.onclick=()=>{
      showRuns(p.id);
      tree.querySelector('[aria-pressed=true]').focus({preventScroll:true});
      panel.scrollIntoView({block:'nearest'});
    };
    const next=children(p);
    if (next.length) {
      const list=add(li,'ul');
      for (const child of next) branch(list,child);
    }
  }
  async function reload(body) {
    dialog.inert=true;
    text('opsStatus','Updating…');
    let error;
    try {
      if (body) await projectRequest(body);
    } catch(e) {error=e}
    try {
      await loadProjects();
      showRuns(current.id);
    } catch(e) {error=e}
    finally {
      dialog.inert=false;
      if (error) text('opsStatus',error.message);
    }
  }
  el('reloadOps').onclick=()=>reload();
  el('closeOps').onclick=()=>dialog.close();
  dialog.oncancel=event=>{if (dialog.inert) event.preventDefault()};
  text('opsStatus','Select a project to inspect its dependencies. Checked '+new Date().toLocaleTimeString()+'.');
  tree.replaceChildren();
  for (const root of all.filter(p=>!p.transform)) branch(tree,root);
  panel.replaceChildren();
  add(panel,'h2',current.name);
  const last=current.history?.[0];
  for (const alert of runAlerts(current)) add(panel,'p',alert,'stale');
  if (runHints[last?.outcome]) add(panel,'p',runHints[last.outcome]);
  add(panel,'p',freshnessLabel(current));
  if (current.transform) add(panel,'p','Reads '+projectName(current.transform.input));
  if (current.due) add(panel,'p','Next scheduled run '+current.due+' UTC');
  if (current.retryAt) add(panel,'p','One retry due '+current.retryAt+' UTC');
  const downstream=impacts(current);
  const views=[current,...downstream].flatMap(p=>(p.published||[]).map(name=>p.name+' / '+name));
  add(panel,'h3','Downstream impact');
  add(panel,'p',downstream.length?downstream.map(p=>p.name).join(' · '):'No dependent projects.');
  add(panel,'p',views.length?'Published workspaces · '+views.join(' · '):'No published project workspaces.');
  if (current.connection || current.transform) {
    add(panel,'h3','Freshness alert');
    add(panel,'p','Use source age in hours. Zero disables this alert. Scheduled dependents wait for fresh input.');
    const form=add(panel,'form',null,'bar'), label=add(form,'label','Maximum age (h)');
    const age=add(label,'input');
    Object.assign(age,{type:'number',min:'0',max:'8760',value:String(current.maxHours||0),required:true});
    add(form,'button','Save limit');
    form.onsubmit=event=>{
      event.preventDefault();
      reload({operation:'monitor',id:current.id,hours:age.valueAsNumber});
    };
  }
  if (current.history) {
    add(panel,'h3',current.engine?'Build history':'Refresh history');
    const action=add(panel,'button',current.engine?'Build now':current.transform?'Recalculate now':'Refresh now');
    action.onclick=()=>{
      if (confirm(current.native?'Replace the private build output?':current.engine?'Publish all configured targets again? Inspect previous writes before retrying.':
          'Replace '+current.name+' for its readers using the current input, even if stale?')) {
        reload({operation:'refresh',id:current.id});
      }
    };
    if (!last) add(panel,'p','No recorded runs yet.');
    const list=add(panel,'ol');
    for (const event of current.history) add(list,'li',runLabel(event));
  }
}
