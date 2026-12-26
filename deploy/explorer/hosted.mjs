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
    if (res.status===403) return text('status','No workspace assigned. Contact your administrator.');
    if (!res.ok) throw Error();
    const {workspaces}=await res.json();
    if (!workspaces.length) return text('status','No workspace assigned. Contact your administrator.');
    for (const {name,purpose} of workspaces) el('token').add(new Option(name+' · '+purpose,name));
    el('login').hidden=false;
    el('token').focus();
  } catch {text('status','Cannot load workspaces. Reload to retry.')}
});
