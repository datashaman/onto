import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {createSign,generateKeyPairSync} from 'node:crypto';
import * as oidc from 'openid-client';
import {explorer} from './server.mjs';

for (const enabled of [false,true]) test('browser login, isolation, renewal and logout with review '+(enabled?'enabled':'disabled'),async t=>{
  const origin='https://example.org', issuer=origin+'/issuer';
  const listen=async s=>{
    s.listen(0,'127.0.0.1');
    await once(s,'listening');
    t.after(()=>s.close());
    return 'http://127.0.0.1:'+s.address().port;
  };
  let calls=0, revoked=false, nonce;
  const upstream=await listen(createServer((req,res)=>{
    calls++;
    assert.equal(req.headers.authorization,'Bearer renewed');
    assert.equal(req.headers.cookie,undefined);
    assert.equal(req.headers['onto-workspace'],'east');
    res.writeHead(200,{'Mcp-Session-Id':'session'}).end('{}');
  }));
  const config=new oidc.Configuration({issuer,authorization_endpoint:issuer+'/auth',
    token_endpoint:issuer+'/token',revocation_endpoint:issuer+'/revoke'},'explorer','secret');
  const {privateKey}=generateKeyPairSync('rsa',{modulusLength:2048});
  config[oidc.customFetch]=async (url,{body})=>{
    if(String(url).endsWith('/revoke')){revoked=true;return new Response('')}
    if(body.get('grant_type')==='refresh_token') return Response.json({access_token:'renewed',expires_in:300,token_type:'Bearer'});
    assert.ok(body.get('code_verifier'));
    const enc=x=>Buffer.from(JSON.stringify(x)).toString('base64url');
    const now=Math.floor(Date.now()/1000);
    const payload=enc({alg:'RS256'})+'.'+enc({iss:issuer,aud:'explorer',sub:'casey',nonce,iat:now,exp:now+300});
    const id_token=payload+'.'+createSign('RSA-SHA256').update(payload).sign(privateKey,'base64url');
    return Response.json({id_token,access_token:'original',refresh_token:'refresh',expires_in:10,token_type:'Bearer'});
  };
  process.env.ONTO_PROJECTS='1';
  const admins=[];
  let changes=0;
  const base=await listen(explorer(config,origin,upstream,new Map(),admins,async(token,body,channel)=>{
    if (body.operation==='projectMcp') {
      assert.equal(token,'agent-token');
      assert.equal(channel,'projects');
      assert.equal(body.id,'shared-abc');
      assert.equal(body.client,'agent');
      return {mcp:{result:{}}};
    }
    assert.equal(token,'renewed');
    assert.deepEqual(body,{operation:'list'});
    if (channel==='projects') return {projects:[]};
    changes++;
    return {users:[]};
  },true,enabled?'CorrectAmount':'',enabled,enabled));
  if (enabled) {
    const url=base+'/explore/project-mcp/agent/shared-abc';
    const body=JSON.stringify({jsonrpc:'2.0',id:7,method:'ping'});
    const headers={'Content-Type':'application/json',Authorization:'Bearer agent-token'};
    assert.equal((await fetch(url,{method:'POST',headers:{cookie:'test'},body})).status,401);
    assert.equal((await fetch(url,{method:'POST',headers:{...headers,origin:'https://other.example'},body})).status,403);
    assert.deepEqual(await (await fetch(url,{method:'POST',headers,body})).json(),{jsonrpc:'2.0',id:7,result:{}});
  }
  let cookie='';
  async function send(path,body,from=origin){
    return fetch(base+'/explore/'+path,{redirect:'manual',method:body?'POST':'GET',body,
      headers:{origin:from,cookie,'Content-Type':'application/json','Onto-Workspace':'east',Authorization:'Bearer spoof'}});
  }
  const root=await send('');
  assert.equal(root.status,303);
  assert.equal(root.headers.get('location'),'/explore');
  const list=JSON.stringify({operation:'list'});
  assert.equal((await send('admin/api',list)).status,404);
  admins.push('other');
  assert.equal((await send('admin/api',list)).status,401);
  const begin=await send('login');
  const auth=new URL(begin.headers.get('location'));
  assert.equal(auth.searchParams.get('code_challenge_method'),'S256');
  assert.equal(auth.searchParams.get('scope').includes('onto:review'),enabled);
  nonce=auth.searchParams.get('nonce');
  const path='callback?code=sample&state='+auth.searchParams.get('state');
  assert.equal((await send(path)).headers.get('location'),'/explore?failed');
  cookie=begin.headers.get('set-cookie').split(';')[0];
  const callback=await send(path);
  assert.equal(callback.headers.get('location'),'/explore');
  assert.match(callback.headers.get('set-cookie'),/Secure; HttpOnly; SameSite=Lax/);
  assert.equal((await send(path)).headers.get('location'),'/explore?failed');
  cookie=callback.headers.get('set-cookie').split(';')[0];
  assert.equal((await send('admin/api',list)).status,403);
  assert.equal((await send('projects',list,'https://other.example')).status,403);
  assert.deepEqual(await (await send('projects',list)).json(),{projects:[]});
  admins.push('casey');
  assert.equal((await send('admin/api',list,'https://other.example')).status,403);
  assert.equal((await send('admin/api','x'.repeat(4097))).status,413);
  assert.deepEqual(await (await send('admin/api',list)).json(),{users:[]});
  const query=JSON.stringify({method:'tools/call',params:{name:'query'}});
  assert.equal((await send('mcp',query,'https://other.example')).status,403);
  assert.equal((await send('mcp',query.replace('query','act_Edit'))).status,403);
  assert.equal((await send('mcp',query)).headers.get('Mcp-Session-Id'),'session');
  assert.equal((await send('mcp',query.replace('query','preview_CorrectAmount'))).status,enabled?200:403);
  assert.equal((await send('mcp',query.replace('query','act_CorrectAmount'))).status,enabled?200:403);
  assert.equal((await send('approvals',list,'https://other.example')).status,403);
  if (enabled) assert.equal((await send('approvals','{"operation":"approve"}')).status,400);
  assert.equal((await send('approvals',list)).status,enabled?200:404);
  assert.equal((await send('logout','{}')).status,204);
  assert.ok(revoked);
  assert.equal((await send('projects',list)).status,401);
  assert.equal((await send('admin/api',list)).status,401);
  assert.equal(changes,1);
  assert.equal((await send('mcp',query)).status,401);
  assert.equal(calls,enabled?4:1);
});
