function downloadProjectFile(result) {
  let bytes=result.yaml;
  if (!bytes) {
    const raw=atob(result.data);
    bytes=new Uint8Array(raw.length);
    for (let i=0;i<raw.length;i++) bytes[i]=raw.charCodeAt(i);
  }
  const link=document.createElement('a');
  link.href=URL.createObjectURL(new Blob([bytes],{type:'application/octet-stream'}));
  link.download=result.name||'ontology.yaml';
  link.click();
  setTimeout(()=>URL.revokeObjectURL(link.href),30000);
  return link.download;
}

function pipeButton(parent,label,action) {
  const b=document.createElement('button');
  b.textContent=label;
  b.onclick=()=>action().catch(projectError);
  parent.append(b);
  return b;
}

function pipelineButtons(row,project) {
  pipeButton(row,'New pipeline',()=>openPipeline(project.id));
  if (project.pipeline) pipeButton(row,'Edit as copy',()=>openPipeline(project.transform.input,project));
}

function pipelineDownloads(project,writers) {
  const box=document.createElement('details'), title=document.createElement('summary');
  box.className='pipelineFiles';
  title.textContent='Build or export · '+project.name;
  const bar=document.createElement('div'), select=document.createElement('select'), note=document.createElement('p');
  bar.className='bar';
  select.setAttribute('aria-label','Output format for '+project.name);
  select.add(new Option('Parquet','parquet'));
  select.add(new Option('SQLite','sqlite'));
  note.textContent='Build reads the current input. The YAML definition references your original sources.';
  bar.append(select);
  for (const [label,operation] of [['Build file','buildPipeline'],['Download YAML','exportPipeline']]) {
    pipeButton(bar,label,async()=>{
      bar.inert=true;
      note.textContent='Preparing download…';
      try {
        const result=await projectRequest({operation,id:project.id,destination:select.value});
        const filename=downloadProjectFile(result);
        note.textContent='Prepared '+filename+'.';
      } catch(error) {note.textContent=error.message}
      finally {bar.inert=false}
    });
  }
  publishControls(project,writers,bar,note);
  box.append(title,note,bar);
  el('projectList').append(box);
}

async function openPipeline(id,copy) {
  const {objects}=await projectRequest({operation:'pipeline',id});
  const dialog=el('builder'), nodes=el('steps'), add=el('addStep'), panel=el('pipePanel');
  const names=Object.keys(objects), spec=structuredClone(copy?.pipeline||{source:names[0],steps:[]});
  const labels={filter:'Filter',join:'Join',aggregate:'Group',sql:'SQL'};
  text('pipeOrigin',projectName(id));
  el('whyLabel').hidden=!Object.values(objects).some(item=>item.identifiers.length);
  el('pipeName').value=copy?copy.name+' copy':'';
  el('pipeObject').value=copy?.transform.object||'Result';
  el('pipeKey').value=copy?.transform.key||objects[spec.source].key;
  function clear() {
    el('pipeRows').replaceChildren();
    el('pipeDetails').hidden=true;
    text('pipeSql','');
    text('pipeStatus','Preview a step to check up to ten rows.');
    el('pipeStatus').classList.remove('error');
  }
  async function request(body) {
    dialog.inert=true;
    clear();
    text('pipeStatus',body.operation==='sample'?'Running preview…':'Validating and saving…');
    try {
      const result=await projectRequest(body);
      if (body.operation==='create') {
        dialog.close();
        await loadProjects('Pipeline saved. Open the project to explore its rows.');
        return;
      }
      const {rows,sql}=result;
      text('pipeStatus','Stage '+body.pipeline.steps.length+' · '+rows.length+' preview rows');
      text('pipeSql',sql);
      el('pipeDetails').hidden=false;
      if (rows.length) {
        const table=document.createElement('table'), columns=Object.keys(rows[0]);
        const head=table.createTHead().insertRow(), tbody=table.createTBody();
        for (const c of columns) {
          const th=document.createElement('th');th.textContent=c;head.append(th);
        }
        for (const row of rows) {
          const tr=tbody.insertRow();
          for (const c of columns) tr.insertCell().textContent=row[c]??'—';
        }
        el('pipeRows').append(table);
      }
    } catch(error) {
      if (!dialog.open) return projectError(error);
      text('pipeStatus',error.message);
      el('pipeStatus').classList.add('error');
    } finally {
      dialog.inert=false;
      if (dialog.open) panel.scrollIntoView({block:'nearest'});
    }
  }
  function draw() {
    clear();
    nodes.replaceChildren();
    let fields=[...objects[spec.source].fields];
    for (const [index,step] of [spec,...spec.steps].entries()) {
      const card=document.createElement('article'), bar=document.createElement('div');
      const title=document.createElement('small'), inputs=document.createElement('div');
      bar.className='bar';inputs.className='pipeFields';
      title.textContent=index+' · '+(labels[step.kind]||'Source');
      bar.append(title);card.append(bar,inputs);nodes.append(card);
      pipeButton(bar,'Preview',()=>request({operation:'sample',id,justification:el('pipeWhy').value,
        pipeline:{source:spec.source,steps:spec.steps.slice(0,index)}}));
      if (index) pipeButton(bar,'Remove',async()=>{spec.steps.splice(index-1,1);draw()});
      function control(label,key,options,initial='',suggestions) {
        const wrap=document.createElement('label');
        const input=document.createElement(options?'select':key==='sql'?'textarea':'input');
        input.setAttribute('aria-label',label);
        if (options) for (const value of options) input.add(new Option(value,value));
        if (suggestions) {
          const list=document.createElement('datalist');
          list.id='pipe-'+index+'-'+key;
          list.replaceChildren(...suggestions.map(f=>new Option(f,f)));
          input.setAttribute('list',list.id);inputs.append(list);
        }
        if (key==='sql') input.rows=4;
        step[key]??=options?options[0]:initial;
        input.value=step[key];
        wrap.append(label,input);inputs.append(wrap);
        input.oninput=()=>{step[key]=input.value;clear()};
        if (options) input.onchange=()=>{
          step[key]=input.value;
          if (key==='table') {delete step.right;delete step.field}
          if (key==='source') el('pipeKey').value=objects[step.source].key;
          draw();
        };
      }
      const field=(label,key)=>control(label,key,null,fields[0]||'',fields);
      if (!index) {
        control('Dataset','source',names);
        const note=document.createElement('p');note.textContent=fields.join(' · ');card.append(note);
      } else if (step.kind==='filter') {
        field('Column','field');control('Compare','op',['=','<>','>','>=','<','<=']);
        control('Value','value');control('Type','type',['Text','Number']);
        step.numeric=step.type==='Number';
      } else if (step.kind==='join') {
        control('Join type','join',['LEFT','INNER']);control('Dataset','table',names);
        field('Current key','left');
        control('Match key','right',objects[step.table].fields);
        control('Add column','field',objects[step.table].fields);
        control('As','alias',null,'joined_'+index);
        fields.push(step.alias);
      } else if (step.kind==='aggregate') {
        field('Group by','group');control('Function','fn',['COUNT','SUM','AVG','MIN','MAX']);
        if (step.fn!=='COUNT') field('Measure','field');
        control('As','alias',null,'total');
        fields=[step.group,step.alias];
      } else {
        control('Read from stage'+(index-1),'sql',null,'SELECT * FROM stage'+(index-1));
        fields=[];
      }
    }
    el('outputFields').replaceChildren(...fields.map(f=>new Option(f,f)));
    for (const button of add.children) button.disabled=spec.steps.length>=12;
  }
  add.replaceChildren();
  for (const [kind,label] of Object.entries(labels)) {
    pipeButton(add,'+ '+label,async()=>{spec.steps.push({kind});draw();nodes.lastChild.scrollIntoView({block:'nearest'})});
  }
  el('pipeSave').onclick=()=>request({operation:'create',name:el('pipeName').value.trim(),pipeline:spec,
      transform:{input:id,object:el('pipeObject').value.trim(),key:el('pipeKey').value.trim()}});
  el('pipeClose').onclick=()=>dialog.close();
  dialog.oncancel=e=>{if (dialog.inert) e.preventDefault()};
  dialog.onclose=()=>{clear();nodes.replaceChildren();el('pipeWhy').value=''};
  draw();
  dialog.showModal();
}

function publishControls(project,writers,bar,note) {
  if (Object.keys(writers).length) {
    const target=document.createElement('select');
    target.setAttribute('aria-label','Publish destination for '+project.name);
    for (const [id,item] of Object.entries(writers)) target.add(new Option(id+' · '+item.target,id));
    bar.append(target);
    pipeButton(bar,'Publish saved result',async()=>{
      const writer=writers[target.value];
      const key=project.native?prompt('Unique key for the single Parquet result (up to 8 MiB)','id'):undefined;
      if (project.native && !key) return;
      if (!confirm('Replace '+writer.target+' with the saved result of '+project.name+' from '+project.calculatedAt+' UTC?')) return;
      bar.inert=true;
      note.textContent='Publishing saved result…';
      try {
        await projectRequest({operation:project.native?'publishNative':'publishPipeline',id:project.id,key,destination:target.value,
          pin:writer.pin,revision:project.revision});
        note.textContent='Published to '+writer.target;
      } catch(error) {note.textContent=error.message}
      finally {bar.inert=false}
    });
  }
}
