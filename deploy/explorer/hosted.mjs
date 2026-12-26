function showConnection(workspace) {
  el('connection').hidden=false;
  text('instructions','Use Streamable HTTP and an OAuth token assigned to this workspace for your MCP client. Your browser session stays here. Send both headers on every request.');
  text('config',location.origin+'/mcp\nOnto-Workspace: '+workspace+'\nAuthorization: Bearer <access token>');
}

el('logout').onclick=async()=>{
  disconnect(true);
  try {
    const res=await fetch('/explore/logout',{method:'POST',redirect:'error'});
    if (!res.ok) throw Error();
    try { localStorage.setItem('onto.logout',Date.now().toString()); } catch { /* Storage blocked. */ }
    location.replace('/explore');
  } catch {text('status','Unable to confirm sign-out. Retry before leaving this device.')}
};
window.addEventListener('storage',e=>{
  if (e.key==='onto.logout') location.replace('/explore');
});
window.addEventListener('pageshow',async event=>{
  if (event.persisted) return location.reload();
  try {
    const res=await fetch('/explore/workspaces',{redirect:'error',cache:'no-store'});
    if (res.status===401) {
      el('signin').hidden=false;
      if (location.search==='?failed') text('status','Sign-in failed or expired. Please try again.');
      return;
    }
    el('logout').hidden=false;
    el('admin').hidden=res.headers.get('Onto-Admin')!=='1';
    const enabled=res.headers.get('Onto-Projects')==='1';
    if (enabled) {
      el('projects').hidden=false;
      loadProjects().catch(projectError);
      if (res.status===403) return;
    }
    if (res.status===403) return text('status','No workspace assigned. Contact your administrator.');
    if (!res.ok) throw Error();
    const {workspaces}=await res.json();
    if (enabled && !workspaces.length) return;
    if (!workspaces.length) return text('status','No workspace assigned. Contact your administrator.');
    for (const {name,purpose} of workspaces) el('token').add(new Option(name+' · '+purpose,name));
    el('login').hidden=false;
    el('token').focus();
  } catch {text('status','Cannot load workspaces. Reload to retry.')}
});

let savedProjects=[];
function projectName(id) {
  return savedProjects.find(p=>p.id===id)?.name || 'Private project';
}
function freshnessLabel({sourceAt,calculatedAt,warning,verified}) {
  const parts=[sourceAt?'Source snapshot '+sourceAt+' UTC':'Source time unknown'];
  if (calculatedAt && calculatedAt!==sourceAt) parts.push('Calculated '+calculatedAt+' UTC');
  if (verified!==undefined) parts.push(verified?'Reference check passed':'No reference check');
  if (warning) parts.unshift('Check freshness — '+warning);
  return parts.join(' · ');
}
async function projectRequest(request) {
  const res=await fetch('/explore/projects',{method:'POST',redirect:'error',cache:'no-store',
    headers:{'Content-Type':'application/json'},body:JSON.stringify(request)});
  if (res.status===401) {location.replace('/explore'); throw Error('Sign in again.')}
  if (res.status===413) throw Error('Choose files totaling 8 MiB or less.');
  if (res.status===429) throw Error('Server busy. Retry in a moment.');
  if (!res.headers.get('content-type')?.includes('application/json')) throw Error('Project service unavailable.');
  const reply=await res.json();
  if (!res.ok) throw Error(reply.error);
  if (request.operation==='read' && token==='project:'+request.id) {
    const project=savedProjects.find(p=>p.id===request.id);
    const {sourceAt,calculatedAt,warning,verified}=reply;
    if (project) Object.assign(project,{sourceAt,calculatedAt,warning,verified});
    text('purpose',projectName(request.id)+' · '+freshnessLabel(reply));
  }
  return reply;
}
function projectMessage(message,error=false) {
  text('projectStatus',message);
  el('projectStatus').classList.toggle('error',error);
}
function projectError(error) {
  projectMessage(error.message,true);
}
async function loadProjects(summary) {
  const {projects,connections={}}=await projectRequest({operation:'list'});
  const source=el('source');
  source.replaceChildren(new Option('Upload files',''));
  for (const [alias,kind] of Object.entries(connections)) source.add(new Option(alias+' · '+kind,alias));
  for (const p of projects) if (!p.shared) source.add(new Option('SQL from '+p.name,'sql:'+p.id));
  source.onchange=()=>{
    const sql=source.value.startsWith('sql:');
    el('sqlOptions').hidden=el('sqlOptions').disabled=!sql;
    text('saveProject',sql?'Materialize project':source.value?'Import snapshot':'Import files');
    const connected=!!source.value;
    el('fileOptions').hidden=el('files').disabled=connected;
    text('sourceNote',sql?'Run against the saved snapshot. SQL is stored with this private result. Return at least one row and at most 8 MiB.':connected?'Import a private copy. Refresh replaces it for you and all published workspaces.':
      Object.keys(connections).length===0?'Ask your operator to enable PostgreSQL, MySQL, S3 or Google Sheets for your account.':'');
  };
  source.onchange();
  savedProjects=projects;
  el('projectList').replaceChildren();
  for (const project of projects) {
    const {id,name,shared,connection,transform,hours=0,due,status,history=[]}=project;
    const row=document.createElement('div');
    row.className='bar';
    const open=document.createElement('button'), remove=document.createElement('button');
    open.textContent=(shared?'Shared · ':'Private · ')+name+' →';
    open.onclick=async()=>{
      el('projects').inert=true;
      try {await connect('project:'+id)} finally {el('projects').inert=false}
    };
    remove.textContent='Delete';
    remove.setAttribute('aria-label','Delete '+name);
    remove.onclick=async()=>{
      if (!confirm('Delete '+name+' and its uploaded files? This cannot be undone.')) return;
      el('projects').inert=true;
      try {
        await projectRequest({operation:'delete',id});
        await loadProjects('Project deleted.');
      } catch(error) {projectError(error)}
      finally {el('projects').inert=false}
    };
    row.append(open);
    if (!shared) {
      const edit=document.createElement('button');
      edit.textContent='Workspaces';
      edit.onclick=()=>openEditor(id,name).catch(projectError);
      row.append(edit);
      if (connection || transform) {
        const input=transform?projectName(transform.input):connection;
        const refresh=document.createElement('button');
        refresh.textContent=transform?'Recalculate':'Refresh';
        refresh.disabled=!!connection&&!Object.hasOwn(connections,connection);
        refresh.onclick=async()=>{
          const action=transform?'Recalculate '+name+' from the saved '+input+' snapshot without fetching new data':'Fetch new data for '+name+' from '+input;
          if (!confirm(action+'? Members of published workspaces will see the result.')) return;
          el('projects').inert=true;
          projectMessage('Refreshing '+name+'…');
          try {
            await projectRequest({operation:'refresh',id});
            await loadProjects((transform?'Recalculated ':'Refreshed ')+name+'.');
          } catch(error) {
            await loadProjects().catch(()=>{});
            projectError(error);
          }
          finally {el('projects').inert=false}
        };
        row.append(refresh);
        const note=document.createElement('div');
        const info=document.createElement('p');
        info.textContent=input+(refresh.disabled?' · Connection unavailable':'');
        note.append(info);
        if (transform) {
          const details=document.createElement('details'), title=document.createElement('summary'), sql=document.createElement('pre');
          title.textContent='Saved SQL · '+transform.object+' · Key '+transform.key;
          sql.textContent=transform.sql;
          details.append(title,sql);
          note.append(details);
        }
        const label=document.createElement('label'), schedule=document.createElement('select');
        label.textContent='Refresh '+name;
        for (const [value,title] of [[0,'Manual'],[1,'Hourly'],[24,'Daily']]) schedule.add(new Option(title,value));
        schedule.value=String(hours);
        schedule.onchange=async()=>{
          const next=Number(schedule.value);
          if (next && !confirm('Automatically replace '+name+' for you and all published workspaces?')) {
            schedule.value=String(hours);
            return;
          }
          el('projects').inert=true;
          try {
            await projectRequest({operation:'schedule',id,hours:next});
            await loadProjects('Refresh schedule saved.');
          } catch(error) {schedule.value=String(hours);projectError(error)}
          finally {el('projects').inert=false}
        };
        label.append(schedule);
        note.append(label);
        if (due) {
          const when=document.createElement('p');
          when.textContent=status+' · Next refresh due '+due+' UTC';
          if (status==='Failed') when.textContent+=' · Previous data kept.';
          note.append(when);
        }
        if (history.length) {
          const details=document.createElement('details'), title=document.createElement('summary');
          title.textContent='Refresh history · '+history[0].outcome;
          details.append(title);
          for (const event of history) {
            const line=document.createElement('p');
            line.textContent=event.time+' UTC · '+event.trigger+' · '+event.outcome;
            details.append(line);
          }
          note.append(details);
        }
        row.afterNote=note;
      }
      row.append(remove);
    }
    el('projectList').append(row);
    const stamp=document.createElement('p');
    stamp.textContent=freshnessLabel(project);
    if (project.warning) stamp.className='stale';
    el('projectList').append(stamp);
    if (row.afterNote) el('projectList').append(row.afterNote);
  }
  projectMessage(summary||(projects.length?'Open a project to explore its data.':'Import a file to explore your own data.'));
}
function toggleUpload(visible) {
  el('upload').hidden=!visible;
  el('newProject').hidden=visible;
  if (visible) el('projectName').focus();
  else {el('upload').reset();el('source').onchange()}
}
el('newProject').onclick=()=>toggleUpload(true);
el('cancelUpload').onclick=()=>toggleUpload(false);
el('upload').onsubmit=async event=>{
  event.preventDefault();
  const connection=el('source').value;
  const selected=connection?[]:[...el('files').files];
  if (selected.length>10||selected.reduce((n,f)=>n+f.size,0)>8388608) return projectError(Error('Choose up to ten files totaling 8 MiB or less.'));
  const files=Object.create(null);
  el('projects').inert=true;
  projectMessage('Inspecting files and checking keys…');
  try {
    for (const file of selected) {
      const name=file.name.replace(/\.[^.]+$/,ext=>ext.toLowerCase());
      if (Object.hasOwn(files,name)) throw Error('Choose distinct file names.');
      files[name]=await new Promise((resolve,reject)=>{
        const reader=new FileReader();
        reader.onload=()=>resolve(reader.result.split(',')[1]);
        reader.onerror=()=>reject(Error('Unable to read '+name));
        reader.readAsDataURL(file);
      });
    }
    const keys=el('keys').value.trim().split(/\s+/).filter(Boolean);
    const data=connection.startsWith('sql:')?{transform:{input:connection.slice(4),sql:el('transformSql').value.trim(),
      object:el('outputObject').value.trim(),key:el('outputKey').value.trim()}}:connection?{connection}:{files,keys};
    const reply=await projectRequest({operation:'create',name:el('projectName').value,...data});
    toggleUpload(false);
    await loadProjects('Project saved. '+reply.summary);
  } catch(error) {projectError(error);el('advanced').open=true}
  finally {el('projects').inert=false}
};
