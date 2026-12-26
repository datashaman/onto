const el=id=>document.getElementById(id);
const dialog=document.querySelector('dialog');
let data;
const selected=()=>data.users.find(user=>user.id===el('people').value);
const grants=()=>data.grants.filter(row=>row.subject===selected().id);
function add(parent,tag,text) {
  const child=document.createElement(tag);
  child.textContent=text;
  parent.append(child);
  return child;
}
function options(id,items) {
  el(id).replaceChildren(...items.map(([key,label])=>new Option(label,key)));
}
function message(text,error=false) {
  el('message').textContent=text;
  el('message').classList.toggle('error',error);
}
async function api(operation,args={}) {
  const response=await fetch('/explore/admin/api',{method:'POST',redirect:'error',
    headers:{'Content-Type':'application/json'},body:JSON.stringify({operation,revision:data?.revision,...args})});
  if (response.status===401) throw Error('Sign in through Explorer to continue.');
  if (response.status===403) throw Error('This account does not have administrative access.');
  if (!response.headers.get('content-type')?.includes('application/json')) throw Error('Check the service and reload before retrying.');
  const result=await response.json();
  if (!response.ok) throw Error(result.error);
  return result;
}
async function refresh(name) {
  data=await api('list');
  options('people',data.users.map(u=>[u.id,u.name+(u.enabled?'':' · disabled')]));
  const user=data.users.find(u=>u.name===name);
  if (user) el('people').value=user.id;
  options('tenant',data.tenants.map(t=>[t,t]));
  options('purpose',Object.keys(data.purposes).map(p=>[p,p]));
  const history=el('history');
  history.replaceChildren();
  if (!data.audit.length) add(history,'p','No changes yet.');
  for (const row of data.audit) {
    const item=add(history,'details','');
    add(item,'summary',[row.time,row.operation,row.username,row.outcome].join(' · '));
    add(item,'p','Operator '+row.actor);
    for (const [key,g] of Object.entries(JSON.parse(row.detail))) {
      add(item,'p',[key,g.workspace,g.tenant,g.purpose].join(' · '));
    }
  }
  render();
  el('panel').hidden=false;
}
async function save(operation,question,args={}) {
  if (!confirm(question)) return;
  el('panel').inert=true;
  message('Saving…');
  try {
    const name=selected().name;
    const result=await api(operation,{target:selected().id,...args});
    if (result.password) {
      el('password').value=result.password;
      dialog.showModal();
      el('password').select();
    }
    el('create').reset();
    await refresh(operation==='create'?args.target:name);
    message('Changes saved.');
  } catch(error) {
    message(error.message+' Reload to see the latest changes.',true);
  } finally {
    el('panel').inert=false;
    el('message').scrollIntoView({block:'nearest'});
  }
}
function render() {
  const user=selected();
  el('title').textContent=user.name;
  el('state').textContent=!user.managed?'PROTECTED ACCOUNT':user.enabled?'ACTIVE':'DISABLED';
  el('account').hidden=el('assign').hidden=!user.enabled||!user.managed;
  const list=el('grants');
  list.replaceChildren();
  if (!grants().length) add(list,'p','No workspace access assigned.');
  for (const g of grants()) {
    const row=add(list,'div','');
    row.className='bar';
    add(row,'strong',g.workspace);
    add(row,'span',g.tenant+' · '+g.purpose);
    if (user.managed) {
      const remove=add(row,'button','Revoke');
      remove.className='danger';
      remove.onclick=()=>save('revoke','Remove '+user.name+' from '+g.workspace+'? Removing the last member retires the workspace.',{workspace:g.workspace});
    }
  }
  const names=[...new Set(data.grants.map(g=>g.workspace))].sort();
  options('spaces',[...names.map(n=>[n,n]),['','Create workspace…']]);
  el('label').value='';
  choose();
}
function choose() {
  const key=el('spaces').value;
  el('new').hidden=el('label').disabled=el('tenant').disabled=!!key;
  const current=grants().find(g=>g.workspace===key);
  if (key) el('tenant').value=(current||data.grants.find(g=>g.workspace===key)).tenant;
  el('purpose').value=current?.purpose||'';
  el('save').textContent=current?'Update purpose':key?'Assign workspace':'Create and assign';
  preview();
}
function preview() {
  const p=data.purposes[el('purpose').value];
  const pane=el('preview');
  pane.replaceChildren();
  if (!p) return add(pane,'p','Choose a purpose to see what this user can access.');
  add(pane,'div','Tenant · '+el('tenant').value);
  add(pane,'div','Read · '+(p.fields.join(', ')||'No fields'));
  if (Object.keys(p.filters).length) add(pane,'div','Row filters · '+JSON.stringify(p.filters));
  if (p.quality.length) add(pane,'div','Required quality checks · '+p.quality.join(', '));
  add(pane,'div','MCP actions · '+(p.actions.join(', ')||'None'));
  add(pane,'div','Reviews · '+(p.reviews.join(', ')||'None'));
  add(pane,'p','Explorer is read-only. Source restrictions, approval rules and runtime checks still apply.');
}
el('create').onsubmit=e=>{
  e.preventDefault();
  const target=el('username').value;
  save('create','Create '+target+' without workspace access?',{target});
};
el('assign').onsubmit=e=>{
  e.preventDefault();
  const workspace=el('spaces').value||el('label').value;
  if (!el('spaces').value&&data.grants.some(g=>g.workspace===workspace)) return message('Select the existing workspace instead.',true);
  const purpose=el('purpose').value,tenant=el('tenant').value;
  save('grant','Save '+selected().name+' in '+workspace+' with purpose '+purpose+' for tenant '+tenant+'?',{workspace,tenant,purpose});
};
el('disable').onclick=()=>save('disable','Disable '+selected().name+' and end their Keycloak sessions?');
el('reset').onclick=()=>save('reset','Reset the password for '+selected().name+' and end their Keycloak sessions?');
el('people').onchange=render;
el('spaces').onchange=choose;
el('purpose').onchange=el('tenant').onchange=preview;
dialog.onclose=()=>{el('password').value=''};
window.addEventListener('pagehide',()=>{dialog.close();el('password').value='';el('panel').hidden=true});
window.addEventListener('pageshow',e=>{if (e.persisted) location.reload()});
window.addEventListener('storage',e=>{if(e.key==='onto.logout') location.replace('/explore')});
refresh().then(()=>message('Manage workspace membership and review permissions before saving.')).catch(error=>message(error.message,true));
