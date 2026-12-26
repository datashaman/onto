
// The server compiles a policy from these choices and verifies each read.
async function openEditor(id,name) {
  const {objects,workspaces}=await projectRequest({operation:'edit',id});
  const dialog=el('editor'), form=el('publish'), editions=el('editions');
  const fields=Object.entries(objects).flatMap(([obj,v])=>v.fields.map(f=>obj+'.'+f));
  const selected=()=>workspaces.find(w=>w.id===editions.value);
  const boxes=[];
  text('editTitle',name);
  editions.replaceChildren(new Option('Create a workspace…',''),...workspaces.map(w=>new Option(w.name,w.id)));
  function control(parent,label,input) {
    const l=document.createElement('label');
    l.append(label,input);
    parent.append(l);
    return input;
  }
  function checkbox(row,label,checked,locked=false) {
    const input=document.createElement('input');
    input.type='checkbox';
    input.checked=checked;
    input.disabled=locked;
    const l=document.createElement('label');
    l.append(input,label);
    row.append(l);
    return input;
  }
  function link(values={}) {
    const row=document.createElement('div');
    row.className='bar';
    const from=control(row,'From field',document.createElement('select'));
    const label=control(row,'Link name',document.createElement('input'));
    const target=control(row,'To object',document.createElement('select'));
    label.required=true;
    label.value=values.label||'';
    for (const f of fields) from.add(new Option(f,f));
    for (const [obj,v] of Object.entries(objects)) target.add(new Option(obj+'.'+v.key,obj));
    if (values.source) {
      from.value=values.source+'.'+values.via;
      target.value=values.target;
    }
    const remove=document.createElement('button');
    remove.type='button';
    remove.textContent='Remove';
    remove.onclick=()=>{row.remove();review()};
    row.append(remove);
    row.definition=()=>{
      const [source,via]=from.value.split('.');
      return {source,via,label:label.value.trim(),target:target.value};
    };
    el('relationships').append(row);
  }
  const metrics=el('metricDefinitions'), measure=el('metricField');
  function metric(path, value={}) {
    const row=document.createElement('fieldset'), legend=document.createElement('legend');
    row.path=path;
    legend.textContent=path;
    row.append(legend);
    const [obj,field]=path.split('.');
    function entry(label,initial='') {
      const input=control(row,label,document.createElement('input'));
      input.value=initial;
      input.required=true;
      input.maxLength=512;
      return input;
    }
    const owner=entry('Owner',value.owner), unit=entry('Unit',value.unit);
    const inclusion=entry('Calculation and inclusion rules',value.inclusion);
    const rollup=control(row,'Rollup',document.createElement('select'));
    for (const choice of ['none','sum','min','max']) rollup.add(new Option(choice,choice));
    rollup.value=value.rollup||'none';
    const grain=document.createElement('fieldset'), title=document.createElement('legend');
    title.textContent='One row per combination of these fields (leave empty for a single total)';
    grain.append(title);
    row.append(grain);
    const dimensions=objects[obj].fields.filter(f=>f!==field).map(f=>[f,checkbox(grain,f,value.grain?.includes(f)||false)]);
    const date=control(row,'Time field',document.createElement('select'));
    date.add(new Option('All time',''));
    for (const [f] of dimensions) date.add(new Option(f,f));
    date.value=value.time?.field||'';
    const period=entry('Period (e.g. day)',value.time?.period), timezone=entry('IANA timezone',value.time?.timezone||'UTC');
    date.onchange=()=>{
      for (const input of [period,timezone]) input.parentElement.hidden=input.disabled=!date.value;
      const selected=dimensions.find(([f])=>f===date.value);
      if (selected) selected[1].checked=true;
      review();
    };
    const remove=document.createElement('button');
    remove.type='button';
    remove.textContent='Remove metric';
    remove.onclick=()=>{row.remove();review()};
    row.append(remove);
    row.definition=()=>({owner:owner.value.trim(),unit:unit.value.trim(),inclusion:inclusion.value.trim(),
      rollup:rollup.value,grain:dimensions.filter(([,box])=>box.checked).map(([f])=>f),
      time:date.value?{kind:'window',field:date.value,period:period.value.trim(),timezone:timezone.value.trim()}:{kind:'all_time'}});
    metrics.append(row);
    date.onchange();
  }
  function spec() {
    return {
      purpose:el('spacePurpose').value.trim(),
      members:el('members').value.split(/[,\s]+/).filter(Boolean),
      reads:boxes.filter(b=>b.read.checked).map(b=>b.field),
      identifiers:boxes.filter(b=>b.tag.checked).map(b=>b.field),
      metrics:Object.fromEntries([...metrics.children].map(row=>[row.path,row.definition()])),
      links:[...el('relationships').children].map(row=>row.definition()),
      reconcile:el('reconcile').value.trim(),
      column:el('tenantColumn').value.trim(),value:el('tenantValue').value.trim()
    };
  }
  function review() {
    const s=spec();
    const previous=measure.value;
    const choices=boxes.filter(b=>b.read.checked&&!b.tag.checked&&!Object.hasOwn(s.metrics,b.field)).map(b=>b.field);
    measure.replaceChildren(...choices.map(f=>new Option(f,f)));
    if (choices.includes(previous)) measure.value=previous;
    el('addMetric').disabled=!choices.length;
    text('metricHint',choices.length?'':'Select another readable field above to define a metric.');
    text('review','Read access · '+(s.reads.join(', ')||'No fields selected'));
    const summary=document.createElement('p');
    summary.textContent=[s.column||s.value?s.column+' = '+s.value:'All rows',s.members.join(', ')||'No members',s.purpose||'Choose a purpose'].join(' · ');
    el('review').append(summary);
    const check=document.createElement('p');
    check.textContent=s.reconcile?'Reference check required':selected()?.spec.reconcile?'Removing the reference check':'No reference check';
    el('review').append(check);
    for (const [field,m] of Object.entries(s.metrics)) {
      const detail=document.createElement('p');
      detail.textContent=[field,m.owner,m.unit,m.rollup,m.grain.join(', ')||'Single total',m.inclusion].join(' · ');
      el('review').append(detail);
    }
  }
  function fill() {
    const w=selected(), s=w?.spec;
    el('spaceName').value=w?.name||'';
    el('spacePurpose').value=s?.purpose||'';
    el('members').value=s?.members.join(', ')||'';
    el('reconcile').value=s?.reconcile||'';
    el('tenantColumn').value=s?.column||'';
    el('tenantValue').value=s?.value||'';
    el('unpublish').hidden=!w;
    text('editError','');
    text('columns','');
    text('relationships','');
    metrics.replaceChildren();
    boxes.length=0;
    for (const [obj,v] of Object.entries(objects)) {
      const group=document.createElement('fieldset');
      const legend=document.createElement('legend');
      legend.textContent=obj;
      group.append(legend);
      for (const f of v.fields) {
        const field=obj+'.'+f, locked=v.identifiers.includes(f);
        const row=document.createElement('div');
        row.className='pair';
        const read=checkbox(row,f+(v.key===f?' · key':''),s?.reads.includes(field)||false);
        const tag=checkbox(row,'Identifier',locked||s?.identifiers.includes(field)||false,locked);
        boxes.push({field,read,tag});
        group.append(row);
      }
      el('columns').append(group);
    }
    for (const [path,value] of Object.entries(s?.metrics||{})) metric(path,value);
    for (const item of s?.links||[]) link(item);
    review();
  }
  async function save(operation) {
    const w=selected(), model=spec(), title=el('spaceName').value.trim();
    const question=operation==='publish'
      ?'Publish '+title+' to '+model.members.join(', ')+' with '+model.reads.length+' fields and '+(model.column?model.column+' = '+model.value:'all rows')+'?'
      :'Revoke access for everyone in '+w.name+'?';
    const removing=operation==='publish' && w?.spec.reconcile && !model.reconcile;
    if (!confirm(removing?'Remove the reference check? '+question:question)) return;
    form.inert=true;
    text('editError','');
    try {
      await projectRequest({operation,id,workspace:w?.id,version:w?.version,name:title,spec:model});
      dialog.close();
      await loadProjects(operation==='publish'?'Workspace published.':'Workspace unpublished.');
    } catch(error) {
      if (!dialog.open) return projectError(error);
      text('editError',error.message);
    } finally {form.inert=false}
  }
  editions.onchange=fill;
  form.oninput=review;
  el('addMetric').onclick=()=>metric(measure.value);
  el('addLink').onclick=()=>link();
  el('unpublish').onclick=()=>save('unpublish');
  form.onsubmit=e=>{e.preventDefault();save('publish')};
  el('closeEditor').onclick=()=>dialog.close();
  fill();
  dialog.showModal();
  dialog.scrollTop=0;
}
