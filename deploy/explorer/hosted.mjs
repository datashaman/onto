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
    browserActions=new Set((res.headers.get('Onto-Actions')||'').split(','));
    browserReview=res.headers.get('Onto-Review')==='1';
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
function freshnessLabel({native,sourceAt,calculatedAt,warning,verified,engine,purpose,live}) {
  if (live) return "Live source";
  if (native) return 'Isolated native project · '+purpose;
  if (engine) return 'Live sources · '+purpose;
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
    text('purpose',projectName(request.id)+' · '+freshnessLabel(project||reply));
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
function fileData(file) {
  return new Promise((resolve,reject)=>{
    const reader=new FileReader();
    reader.onload=()=>resolve(reader.result.split(',')[1]);
    reader.onerror=()=>reject(Error('Unable to read '+file.name));
    reader.readAsDataURL(file);
  });
}

function nativeControls(panel,project,output) {
  const {id}=project;
  const bar=add(panel,'div','');
  bar.className='bar';
  const run=async (operation,fields={})=>{
    bar.inert=true;
    output.textContent='Working…';
    try {
      const reply=await projectRequest({operation,id,...fields});
      if (reply.data) downloadProjectFile(reply);
      output.textContent=(reply.report||'Complete')+(reply.truncated?'\nReport truncated.':'');
      return reply;
    } catch(error) {output.textContent=error.message; throw error}
    finally {bar.inert=false}
  };
  function task(label,op,fields={},warning) {
    pipeButton(bar,label,async()=>{
      const values={};
      for (const [name,title] of Object.entries(fields)) {
        values[name]=prompt(title)?.trim();
        if (!values[name]) return;
      }
      if (!warning || confirm(warning)) await run(op,values);
    });
  }
  if (project.compare) task('Compare purposes','compare',{left:'Current purpose',right:'Proposed purpose'});
  if (project.discover) task('Suggest links','discover');
  if (project.monitor) {
    task('Refresh quality','quality');
    task('Check schema drift','drift',{baseline:'Saved schema name'});
  }
  if (project.baseline) {
    task('Save schema','saveSchema',{baseline:'New schema name (existing names cannot be overwritten)'});
    task('Approve baseline','promote',{object:'Object name',observation:'Observation ID from Refresh quality'},
      'Replace the quality baseline with this reviewed observation?');
  }
  if (project.inspect) task('Export tenant inspection','tenantReport',{},'Download sensitive tenant activity to this device?');
}

// Keep the reviewed inputs in this view only. The server binds the token to their digest.
function managedReview(id,view) {
  let decision, token;
  return async (operation,args)=>{
    if (operation==='preview') decision=args;
    const reply=await projectRequest({id,view,operation:operation==='scan'?'scanMatches':operation+'Match',
      decision,token,acknowledge:args.acknowledge});
    token=reply.token;
    if (operation==='cancel') return;
    return JSON.parse(reply.review,(_,v,ctx)=>typeof v==='number' && !Number.isSafeInteger(v) ? ctx?.source ?? v : v);
  };
}

async function loadProjects(summary) {
  const {projects,connections={},targets={},writers={},nativeInputs={}}=await projectRequest({operation:'list'});
  el('connectLive').onclick=()=>liveDialog(targets);
  el('connectLive').disabled=false;
  const source=el('source');
  source.replaceChildren(new Option('Upload files',''),new Option('Native project ZIP','zip:'));
  el('zipSources').replaceChildren();
  for (const [alias,kind] of Object.entries(connections)) {
    source.add(new Option(alias+' · '+kind,alias));
  }
  for (const [alias,{label,path}] of Object.entries(nativeInputs)) {
    const input=add(add(el('zipSources'),'label',label+' · '+path),'input','');
    input.type='checkbox';
    input.value=alias;
  }
  for (const p of projects) if (!p.shared && !p.engine && !p.live) source.add(new Option('SQL from '+p.name,'sql:'+p.id));
  source.onchange=()=>{
    const zip=source.value==='zip:';
    el('zipOptions').hidden=el('zipOptions').disabled=!zip;
    const sql=source.value.startsWith('sql:');
    el('sqlOptions').hidden=el('sqlOptions').disabled=!sql;
    text('saveProject',zip?'Import native project':sql?'Materialize project':source.value?'Import snapshot':'Import files');
    const connected=!!source.value;
    el('fileOptions').hidden=el('files').disabled=connected;
    text('sourceNote',zip?'Include ontology.yaml at the ZIP root. No secrets or network access. Put build targets in output/. Up to 8 MiB compressed and 32 MiB expanded.':sql?'Run against the saved snapshot. SQL is stored with this private result. Return at least one row and at most 8 MiB.':connected?'Import a private copy. Refresh replaces it for you and all published workspaces.':
      Object.keys(connections).length===0?'Ask your operator to enable PostgreSQL, MySQL, S3 or Google Sheets for your account.':'');
  };
  source.onchange();
  savedProjects=projects;
  updateOperations();
  el('projectList').replaceChildren();
  for (const project of projects) {
    const {id,name,shared,engine,operate,connection,transform,hours=0,due,status,history=[]}=project;
    const row=document.createElement('div');
    row.className='bar';
    const open=document.createElement('button'), remove=document.createElement('button');
    const kind={snapshot:'Private snapshot',live:'Live connection',managed:'Managed engine',workspace:project.live?'Live workspace':'Shared workspace'};
    open.textContent=(project.native?'Private native':kind[project.kind])+' · '+name+' →';
    open.onclick=async()=>{
      el('projects').inert=true;
      try {await connect('project:'+id)} finally {el('projects').inert=false}
    };
    remove.textContent='Delete';
    remove.setAttribute('aria-label','Delete '+name);
    remove.onclick=async()=>{
      if (!confirm(project.live?'Delete '+name+' with its saved connection and workspaces? Source data stays intact.':'Delete '+name+' and its uploaded files? This cannot be undone.')) return;
      el('projects').inert=true;
      try {
        await projectRequest({operation:'delete',id});
        await loadProjects('Project deleted.');
      } catch(error) {projectError(error)}
      finally {el('projects').inert=false}
    };
    row.append(open);
    const panel=add(row,'details','');
    add(panel,'summary','Activity and diagnostics');
    add(panel,'p','Project ID · '+id);
    add(panel,'code',location.origin+'/explore/project-mcp/CLIENT_ID/'+id);
    add(panel,'p','Read-only MCP requires a registered client and an operator grant.');
    const controls=add(panel,'div','');
    controls.className='bar';
    const output=add(panel,'pre','');
    output.setAttribute('role','status');
    if (engine) nativeControls(panel,project,output);
    const tasks=[['activity','My activity']];
    if (engine && project.diagnose) tasks.push(['doctor','Check connections']);
    if (engine && project.audit) tasks.push(['audit','Identifier audit']);
    if (engine && project.recover) tasks.push(['verifyProjection','Verify edits'],['rebuildProjection','Rebuild current edits']);
    for (const [operation,label] of tasks) pipeButton(controls,label,async()=>{
      if (operation==='rebuildProjection' &&
          prompt('Rebuild current edits from history for all users. Check the backup first. Type '+id+' to confirm.')!==id) return;
      controls.inert=true;
      output.textContent='Checking…';
      try {
        const reply=await projectRequest({operation,id,confirm:operation==='rebuildProjection'?id:undefined});
        output.textContent=reply.events ? reply.events.map(e=>e.time+' UTC · '+e.operation).join('\n')||'No recent activity.'
          : (reply.report||'Complete')+(reply.truncated?'\nTruncated. Use the CLI for the complete report.':'');
      } catch(error) {output.textContent=error.message}
      finally {controls.inert=false}
    });
    if (!shared) {
      if (!engine) {
        const edit=document.createElement('button');
        edit.textContent='Workspaces';
        edit.onclick=()=>openEditor(id,name).catch(projectError);
        row.append(edit);
        if (project.kind==='snapshot' && !connection && !transform) {
          pipeButton(row,'Download project',async()=>{
            if (!confirm('Download all original data fields and the private model for '+name+'? Protect this ZIP as you would the source files.')) return;
            downloadProjectFile(await projectRequest({operation:'exportProject',id}));
          });
        }
        pipelineButtons(row,project);
        if (project.live && (project.target.startsWith(':') || ['postgres','mysql'].includes(targets[project.target]?.kind))) {
          const rotate=document.createElement('button');
          rotate.textContent='Update password';
          rotate.onclick=()=>liveDialog(targets,project);
          row.append(rotate);
        }
      }
      if (connection || transform || operate) {
        const input=transform?projectName(transform.input):connection;
        const note=document.createElement('div');
        const action=project.native?'Replace the private build output for '+name:engine?'Verify and publish all configured targets for '+name:
          transform?'Recalculate '+name+' from '+input:'Fetch new data for '+name+' from '+input;
        const jobs=engine?[['plan','Plan'],['test','Test'],['refresh','Build']]:[['refresh',transform?'Recalculate':'Refresh']];
        for (const [operation,label] of jobs) {
          const run=document.createElement('button');
          run.textContent=label;
          run.disabled=!!connection&&!Object.hasOwn(connections,connection);
          run.onclick=async()=>{
            if (operation==='refresh' && !confirm(action+(project.native?'?':engine?'? This can replace published data.':'? Members of published workspaces will see the result.'))) return;
            el('projects').inert=true;
            projectMessage('Working on '+name+'…');
            try {
              const {report}=await projectRequest({operation,id});
              await loadProjects(report||name+' updated.');
            } catch(error) {
              await loadProjects().catch(()=>{});
              projectError(error);
            } finally {el('projects').inert=false}
          };
          row.append(run);
        }
        const info=document.createElement('p');
        info.textContent=project.native?'Build runs in isolation and saves output/ for download. Sources: '+(project.aliases.map(a=>nativeInputs[a]?.label||'Unavailable').join(', ')||'ZIP only'):engine?'Build runs the project checks before publishing to configured destinations.':
          input+(connection&&!Object.hasOwn(connections,connection)?' · Connection unavailable':'');
        note.append(info);
        if (transform) {
          const details=document.createElement('details'), title=document.createElement('summary'), sql=document.createElement('pre');
          title.textContent='Saved SQL · '+transform.object+' · Key '+transform.key;
          sql.textContent=transform.sql;
          details.append(title,sql);
          note.append(details);
        }
        const label=document.createElement('label'), schedule=document.createElement('select');
        label.textContent=(engine?'Build ':'Refresh ')+name;
        for (const [value,title] of [[0,'Manual'],[1,'Hourly'],[24,'Daily']]) schedule.add(new Option(title,value));
        schedule.value=String(hours);
        schedule.onchange=async()=>{
          const next=Number(schedule.value);
          if (next && !confirm(project.native?'Schedule private builds with the selected sources?':engine?'Schedule verified builds for all configured destinations?':'Automatically replace '+name+' for you and all published workspaces?')) {
            schedule.value=String(hours);
            return;
          }
          el('projects').inert=true;
          try {
            await projectRequest({operation:'schedule',id,hours:next});
            await loadProjects('Schedule saved.');
          } catch(error) {schedule.value=String(hours);projectError(error)}
          finally {el('projects').inert=false}
        };
        label.append(schedule);
        note.append(label);
        if (due) {
          const when=document.createElement('p');
          when.textContent=status+' · Next run due '+due+' UTC';
          if (!engine && status==='Failed') when.textContent+=' · Previous data kept.';
          note.append(when);
        }
        if (project.retryAt) {
          const retry=document.createElement('p');
          retry.textContent='Retry due '+project.retryAt+' UTC';
          note.append(retry);
        }
        if (history.length) {
          const details=document.createElement('details'), title=document.createElement('summary');
          title.textContent='Refresh history · '+history[0].outcome;
          details.append(title);
          for (const event of history) {
            const line=document.createElement('p');
            line.textContent=runLabel(event);
            details.append(line);
          }
          note.append(details);
        }
        row.afterNote=note;
      }
      if (project.native) {
        pipeButton(row,'Download project',async()=>downloadProjectFile(await projectRequest({operation:'exportProject',id})));
        if (project.calculatedAt) {
          pipeButton(row,'Download last build',async()=>downloadProjectFile(await projectRequest({operation:'downloadBuild',id})));
          publishControls(project,writers,row,add(row,'span','Built '+project.calculatedAt+' UTC'));
        }
      }
      if (!engine || project.native) row.append(remove);
    }
    el('projectList').append(row);
    const stamp=document.createElement('p');
    stamp.textContent=freshnessLabel(project);
    if (project.warning) stamp.className='stale';
    el('projectList').append(stamp);
    if (row.afterNote) el('projectList').append(row.afterNote);
    if (project.pipeline) pipelineDownloads(project,writers);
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
    if (connection==='zip:') {
      const zip=el('projectZip').files[0];
      if (!zip || zip.size>8388608) throw Error('Choose a ZIP up to 8 MiB.');
      const aliases=[...el('zipSources').querySelectorAll(':checked')].map(input=>input.value);
      const reply=await projectRequest({operation:'create',name:el('projectName').value,
        native:await fileData(zip),purpose:el('zipPurpose').value.trim(),aliases});
      toggleUpload(false);
      await loadProjects(reply.summary);
      return;
    }
    for (const file of selected) {
      const name=file.name.replace(/\.[^.]+$/,ext=>ext.toLowerCase());
      if (Object.hasOwn(files,name)) throw Error('Choose distinct file names.');
      files[name]=await fileData(file);
    }
    const keys=el('keys').value.trim().split(/\s+/).filter(Boolean);
    const data=connection.startsWith('sql:')?{transform:{input:connection.slice(4),sql:el('transformSql').value.trim(),
      object:el('outputObject').value.trim(),key:el('outputKey').value.trim()}}:connection?{connection}:{files,keys};
    const model=el('nativeModel').files[0];
    if (!connection && model) {
      if (model.size>131072) throw Error('Choose an ontology.yaml up to 128 KiB.');
      data.ontology=await model.text();
    }
    const reply=await projectRequest({operation:'create',name:el('projectName').value,...data});
    toggleUpload(false);
    await loadProjects('Project saved. '+reply.summary);
  } catch(error) {projectError(error);el('advanced').open=true}
  finally {el('projects').inert=false}
};

function liveDialog(targets,project) {
  const dialog=el('liveDialog'), form=el('liveForm'), dest=el('destination');
  const discover=el('discoverLive'), datasets=el('datasets'), objects=el('liveObjects');
  const sample=el('sample'), name=el('liveName');
  let revision;
  form.reset();
  dest.replaceChildren(...Object.entries(targets).map(([id,item])=>new Option(id+' · '+item.label,id)));
  if (project?.target.startsWith(':')) {
    const saved=JSON.parse(project.target.slice(1));
    dest.add(new Option(saved.kind+' · '+saved.host+':'+saved.port+'/'+saved.database,project.target));
  } else if (!project) {
    dest.add(new Option('Public PostgreSQL',':postgres'));
    dest.add(new Option('Public MySQL',':mysql'));
  }
  dest.disabled=!!project;
  if (project) dest.value=project.target;
  text('liveTitle',project?'Update password for '+project.name:'Connect data');
  text('liveNote',project?'Enter the existing username and new password. Published workspaces will use the new credentials.':
    'Choose a destination to find tables or files. Queries read the current data each time.');
  discover.textContent=project?'Test and save password':'Test and discover';
  function reset() {
    el('credentials').hidden=el('credentials').disabled=!dest.length || ['files','s3','sheets'].includes(targets[dest.value]?.kind);
    datasets.hidden=datasets.disabled=sample.hidden=true;
    objects.replaceChildren();
    revision=null;
    text('liveStatus','');
    sample.textContent='';
  }
  dest.onchange=()=>{
    const mysql=dest.value===':mysql';
    el('publicDb').hidden=el('publicDb').disabled=!!project || !dest.value.startsWith(':');
    el('dbSchema').parentElement.hidden=el('dbSchema').disabled=mysql;
    el('dbPort').value=mysql?'3306':'5432';
    el('dbSchema').value='public';
    el('dbPassword').value=el('dbUser').value='';
    reset();
  };
  el('publicDb').oninput=()=>{el('dbPassword').value='';reset()};
  dest.onchange();
  el('dbUser').oninput=el('dbPassword').oninput=reset;
  reset();
  dialog.onclose=()=>{form.reset();reset()};
  el('closeLive').onclick=()=>dialog.close();
  dialog.oncancel=event=>{if (form.inert) event.preventDefault()};
  async function submit(operation,selected=[]) {
    form.inert=true;
    text('liveStatus','Checking the source…');
    el('liveStatus').classList.remove('error');
    sample.hidden=true;
    try {
      let target=dest.value;
      if (!el('publicDb').disabled) {
        const kind=target.slice(1), database=el('dbName').value.trim();
        target=':'+JSON.stringify({kind,host:el('dbHost').value.trim().toLowerCase(),port:Number(el('dbPort').value),
          database,schema:kind==='mysql'?database:el('dbSchema').value.trim()});
      }
      const reply=await projectRequest({operation,target,pin:targets[dest.value]?.pin,username:el('dbUser').value,
        password:el('dbPassword').value,revision,datasets:selected,name:name.value,id:project?.id});
      if (operation==='inspect') {
        reset();
        revision=reply.revision;
        for (const [id,item] of Object.entries(reply.objects)) {
          const row=document.createElement('article'), label=document.createElement('label');
          const box=document.createElement('input'), fields=document.createElement('p'), preview=document.createElement('button');
          box.type='checkbox';box.value=id;
          label.append(box,id+' · key '+item.key);
          fields.textContent=item.fields.map(f=>item.identifiers.includes(f)?f+' (identifier)':f).join(', ');
          preview.type='button';preview.textContent='Preview '+id;
          preview.onclick=()=>submit('preview',[id]);
          row.append(label,fields,preview);objects.append(row);
        }
        datasets.hidden=datasets.disabled=!objects.childElementCount;
        text('liveStatus',objects.childElementCount+' datasets found.');
      } else if (operation==='preview') {
        text('liveStatus','Preview of '+selected[0]);
        sample.textContent=JSON.stringify(reply.rows,null,2);
        sample.hidden=false;
        sample.scrollIntoView({block:'nearest'});
      } else {
        dialog.close();
        await loadProjects(operation==='rotate'?'Password updated.':'Live project created. Use Workspaces to publish a restricted view.');
      }
    } catch(error) {
      text('liveStatus',error.message);
      el('liveStatus').classList.add('error');
      if (!dialog.open) projectError(error);
    } finally {form.inert=false}
  }
  form.onsubmit=event=>{
    event.preventDefault();
    if (project) return submit('rotate');
    if (event.submitter!==el('registerLive')) return submit('inspect');
    const selected=[...objects.querySelectorAll('input:checked')].map(box=>box.value);
    if (!selected.length || !name.value.trim()) return text('liveStatus','Select datasets and enter a project name.');
    return submit('register',selected);
  };
  dialog.showModal();
}

let browserActions=new Set(), browserReview=false;

function recordReview(id,object,key,unified) {
  const panel=add('result','section','');
  const output=add(panel,'pre','');
  const actions=unified?[['identityHistory','Identity history']]:[['history','Edit history'],['conflicts','Source conflicts']];
  for (const [operation,label] of actions) {
    button(panel,label,async()=>{
      panel.inert=true;
      try {
        const reply=await projectRequest({operation,id,object,key});
        output.textContent=(reply.report||'No entries.')+(reply.truncated?'\nTruncated. Use the CLI for the complete report.':'');
      } catch(error) {output.textContent=error.message}
      finally {panel.inert=false}
    });
  }
}

async function sharedCorrection(action,args,review,form,current) {
  try {
    const preview=JSON.parse(await call('preview_'+action,args));
    if (current!==attempt) return;
    if (preview.status!=='preview' || preview.execute) throw Error();
    add(review,'pre',JSON.stringify({before:preview.before,after:preview.after},null,2));
    const intent={...args,idempotency_key:crypto.randomUUID()};
    const send=button(review,preview.requires_approval?'Submit for approval':'Record correction',async()=>{
      if (current!==attempt) return;
      send.disabled=true;
      form.inert=true;
      try {
        const reply=await call('act_'+action,intent);
        if (current!==attempt) return;
        text('receipt',reply);
        render();
      } catch {
        if (current!==attempt) return;
        send.disabled=false;
        send.textContent='Retry same submission';
        text('receipt','Outcome unknown or rejected. Check status before retrying. Request '+intent.idempotency_key);
      }
    });
  } catch {
    if (current===attempt) review.textContent='Preview unavailable. Reload the record and check permissions and values.';
  }
}

function setupReviews(tools) {
  const panel=el('reviews');
  panel.replaceChildren();
  panel.hidden=privateProject() || !(browserReview || tools.has('approval_status'));
  if (panel.hidden) return;
  const content=add(panel,'details','');
  add(content,'summary','Approvals and reconciliation');
  const output=add(content,'div','');
  const workspace=token;
  async function run(operation,approval_id) {
    if (token!==workspace || !content.isConnected) return;
    content.inert=true;
    output.textContent='Checking…';
    try {
      if (operation==='status') {
        output.textContent=await call('approval_status',{approval_id});
        return;
      }
      const res=await fetch('/explore/approvals',{method:'POST',redirect:'error',
        headers:{'Content-Type':'application/json','Onto-Workspace':workspace},
        body:JSON.stringify({operation,approval_id})});
      if (!res.ok) throw Error();
      const result=await res.json();
      output.replaceChildren();
      if (Array.isArray(result)) {
        if (!result.length) output.textContent='No entries.';
        for (const item of result) {
          const id=item.approval_id;
          button(output,[item.action,item.object,item.key,id].join(' · '),()=>run('show',id));
        }
        return;
      }
      add(output,'pre',JSON.stringify(result,null,2));
      if (operation!=='show' || result.approval_id!==approval_id) return;
      const ops=result.status==='pending'?['approve','reject']:
        result.status==='requires_action'?['reconcile','cancel']:result.status==='pending_reconciliation'?['reconcile']:[];
      for (const op of ops) button(output,op,()=>{
        if (prompt('Review the change carefully. This may commit an edit or affect a sandbox refund. Type '+op+' '+approval_id)===op+' '+approval_id)
          run(op,approval_id);
      });
    } catch {
      output.textContent='Review unavailable. Verify your access and check the outcome before repeating a decision.';
    } finally {content.inert=false}
  }
  if (tools.has('approval_status')) {
    const id=add(add(content,'label','Approval ID'),'input','');
    button(content,'Check status',()=>run('status',id.value.trim()));
  }
  if (browserReview) {
    button(content,'Pending requests',()=>run('list'));
    button(content,'Unsettled refunds',()=>run('unsettled'));
  }
}
