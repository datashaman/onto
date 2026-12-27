import {createConnection} from 'node:net';
// Loopback-only backend for the browser. OAuth credentials never enter Explorer.
import * as oidc from 'openid-client';
import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { pathToFileURL } from 'node:url';

export async function control(token,request,channel="control") {
  const socket=createConnection('/run/onto-admin/'+channel);
  socket.setTimeout(125000,()=>socket.destroy(new Error('Administration timed out')));
  socket.setEncoding('utf8');
  socket.write(JSON.stringify({token,request})+'\n');
  let reply='';
  for await (const chunk of socket) reply+=chunk;
  return JSON.parse(reply);
}

const files = new Map([
  ['/explore/admin', ['text/html','admin.html']],
  ['/explore/admin.js', ['text/javascript','admin.mjs']],
  ['/explore', ['text/html', 'index.html']],
  ['/explore/app.js', ['text/javascript', 'app.js']],
  ['/explore/app.css', ['text/css', 'app.css']],
]);
const tools = new Set(['describe', 'query', 'get', 'list_runs', 'get_run', 'approval_status']);
const cookie = (sid, age) => `__Host-onto=${sid}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age=${age}`;

export function explorer(config, origin, upstream, assets, admins=[], manage=control, projects=process.env.ONTO_PROJECTS==='1',
    actions=process.env.ONTO_BROWSER_ACTIONS||'', review=process.env.ONTO_BROWSER_REVIEW==='1', projectMcp=process.env.ONTO_PROJECT_MCP==='1') {
  const allowed=new Set(actions.split(',').filter(name=>/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)));
  let uploads=0;
  const pending = new Map(), sessions = new Map();
  const sweep = setInterval(()=>{prune(pending);prune(sessions)},60000).unref();
  const callback = origin + '/explore/callback';
  function prune(map) {
    for (const [key, value] of map) if (value.until <= Date.now()) map.delete(key);
  }
  async function route(req, res) {
    res.setHeader('Cache-Control', 'no-store');
    res.setHeader('Content-Security-Policy', "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'");
    res.setHeader('Referrer-Policy', 'no-referrer');
    res.setHeader('X-Content-Type-Options', 'nosniff');
    const end = (status, data='') => res.writeHead(status).end(data);
    const redirect = location => res.writeHead(303, {location}).end();
    const url = new URL(req.url, origin);
    if (url.origin !== origin) return end(400);
    const path = url.pathname;
    const get = req.method === 'GET';
    if (path.startsWith('/explore/admin') && !admins.length) return end(404);
    if (get && path === '/explore/') return redirect('/explore');
    if (get && files.has(path)) {
      const [type, file] = files.get(path);
      res.setHeader('Content-Type', type + '; charset=utf-8');
      return end(200, assets.get(file));
    }
    const route=projects && projectMcp && /^\/explore\/project-mcp\/([a-zA-Z0-9_-]{1,64})\/([a-zA-Z0-9_-]{1,80})$/.exec(path);
    if (route) {
      if (req.method!=='POST') return end(405);
      if (req.headers.origin && req.headers.origin!==origin) return end(403);
      const bearer=/^Bearer (\S+)$/i.exec(req.headers.authorization||'');
      if (!bearer) return end(401);
      if (!/^application\/json(?:;|$)/i.test(req.headers['content-type']||'')) return end(415);
      if (uploads>=2) return end(429);
      uploads++;
      try {
        let raw='';
        req.setEncoding('utf8');
        for await (const chunk of req) {
          raw+=chunk;
          if (raw.length>65536) return end(413);
        }
        let rpc;
        try {rpc=JSON.parse(raw)} catch {return end(400)}
        if (rpc?.jsonrpc!=='2.0' || typeof rpc.method!=='string' ||
            (rpc.method!=='notifications/initialized' && typeof rpc.id!=='string' && !Number.isSafeInteger(rpc.id))) return end(400);
        const reply=await manage(bearer[1],{operation:'projectMcp',client:route[1],id:route[2],rpc},'projects');
        if (!reply.mcp) return end(403);
        if (rpc.method==='notifications/initialized') return end(202);
        res.setHeader('Content-Type','application/json');
        return end(200,JSON.stringify({jsonrpc:'2.0',id:rpc.id,...reply.mcp}));
      } finally {uploads--}
    }
    if (!get && req.headers.origin !== origin) return end(403);
    const sid = req.headers.cookie?.match(/(?:^|; *)__Host-onto=([a-f0-9-]+)(?:;|$)/)?.[1];
    prune(pending);
    prune(sessions);
    if (get && path === '/explore/login') {
      if (sessions.has(sid)) return redirect('/explore');
      if (pending.size >= 512) return end(429);
      const key = randomUUID();
      const expectedState = oidc.randomState(), expectedNonce = oidc.randomNonce();
      const pkceCodeVerifier = oidc.randomPKCECodeVerifier();
      const code_challenge = await oidc.calculatePKCECodeChallenge(pkceCodeVerifier);
      pending.set(key, {until:Date.now()+300000, checks:{expectedState, expectedNonce, pkceCodeVerifier}});
      res.setHeader('Set-Cookie', cookie(key, 300));
      return redirect(oidc.buildAuthorizationUrl(config, {redirect_uri:callback, scope:review?'openid onto:use onto:review':'openid onto:use',
        code_challenge, code_challenge_method:'S256', state:expectedState, nonce:expectedNonce, prompt:'login'}).href);
    }
    if (get && path === '/explore/callback') {
      const login = pending.get(sid);
      if (!login) return redirect('/explore?failed');
      pending.delete(sid);
      if (sessions.size >= 512) return end(429);
      let tokens;
      try { tokens = await oidc.authorizationCodeGrant(config, url, login.checks); }
      catch { return redirect('/explore?failed'); }
      const key = randomUUID();
      sessions.set(key, {tokens, subject:tokens.claims()?.sub, until:Date.now()+28800000});
      res.setHeader('Set-Cookie', cookie(key, 28800));
      return redirect('/explore');
    }
    const session = sessions.get(sid);
    if (path === '/explore/logout' && req.method === 'POST') {
      sessions.delete(sid);
      res.setHeader('Set-Cookie', cookie('',0));
      if (session?.tokens.refresh_token) {
        await oidc.tokenRevocation(config, session.tokens.refresh_token).catch(()=>{});
      }
      return end(204);
    }
    if (!session) return end(401);
    const headers = new Headers();
    let body, endpoint;
    const admin=admins.includes(session.subject);
    const project=projects && path==='/explore/projects' && req.method==='POST';
    if (project) {
      if (req.headers['content-type']!=='application/json') return end(415);
      if (uploads>=2) return end(429);
      uploads++;
      res.once('close',()=>{uploads--});
      const chunks=[];
      let bytes=0;
      for await (const chunk of req) {
        bytes+=chunk.length;
        if (bytes>12*1024*1024) return end(413);
        chunks.push(chunk);
      }
      try {body=JSON.parse(Buffer.concat(chunks).toString())} catch {return end(400)}
    } else if (path === '/explore/admin/api' && req.method === 'POST') {
      if (!admin) return end(403);
      if (req.headers['content-type'] !== 'application/json') return end(415);
      let raw='';
      req.setEncoding('utf8');
      for await (const chunk of req) {
        raw+=chunk;
        if (raw.length>4096) return end(413);
      }
      try {body=JSON.parse(raw)} catch {return end(400)}
    } else if (get && path === '/explore/workspaces') {
      if (projects) res.setHeader('Onto-Projects','1');
      if (admin) res.setHeader('Onto-Admin','1');
      res.setHeader('Onto-Actions',[...allowed].join(','));
      if (review) res.setHeader('Onto-Review','1');
      endpoint = '/workspaces';
    } else if (review && path==='/explore/approvals' && req.method==='POST') {
      const workspace=req.headers['onto-workspace'];
      if (!workspace || !/^[a-zA-Z0-9_-]{1,64}$/.test(workspace)) return end(400);
      if (req.headers['content-type']!=='application/json') return end(415);
      let raw='';
      for await (const chunk of req) {
        raw+=chunk;
        if (raw.length>1024) return end(413);
      }
      let data;
      try {data=JSON.parse(raw)} catch {return end(400)}
      const op=data?.operation, id=data?.approval_id;
      if (['list','unsettled'].includes(op) && Object.keys(data).length===1) body=JSON.stringify({operation:op});
      else if (['show','approve','reject','reconcile','cancel'].includes(op) &&
          Object.keys(data).length===2 && typeof id==='string' && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(id))
        body=JSON.stringify({operation:op,approval_id:id});
      else return end(400);
      endpoint='/approvals';
      headers.set('Onto-Workspace',workspace);
      headers.set('Content-Type','application/json');
    } else if (path === '/explore/mcp' && ['POST','DELETE'].includes(req.method)) {
      endpoint = '/mcp';
      const workspace = req.headers['onto-workspace'];
      if (!workspace || !/^[a-zA-Z0-9_-]{1,64}$/.test(workspace)) return end(400);
      headers.set('Onto-Workspace',workspace);
      if (req.headers['mcp-session-id']) headers.set('Mcp-Session-Id',req.headers['mcp-session-id']);
      if (req.method === 'POST') {
        if (req.headers['content-type'] !== 'application/json') return end(415);
        let raw='';
        req.setEncoding('utf8');
        for await (const chunk of req) {
          raw+=chunk;
          if (raw.length>65536) return end(413);
        }
        let rpc;
        try { rpc=JSON.parse(raw); } catch { return end(400); }
        const action=typeof rpc?.params?.name==='string' && /^(?:preview|act)_([A-Za-z_][A-Za-z0-9_]*)$/.exec(rpc.params.name);
        if (!['initialize','notifications/initialized','tools/list'].includes(rpc?.method)
            && !(rpc?.method==='tools/call' && (tools.has(rpc.params?.name) || (action && allowed.has(action[1]))))) return end(403);
        body=JSON.stringify(rpc);
        headers.set('Content-Type','application/json');
      }
    } else return end(404);
    if ((session.tokens.expiresIn() ?? Infinity) < 60) {
      try {
        session.refresh ??= oidc.refreshTokenGrant(config,session.tokens.refresh_token);
        const fresh = await session.refresh;
        if (!fresh.refresh_token) fresh.refresh_token=session.tokens.refresh_token;
        session.tokens=fresh;
      } catch {
        sessions.delete(sid);
        return end(401);
      } finally { session.refresh=null; }
    }
    if (!sessions.has(sid)) return end(401);
    if (!endpoint) {
      const reply=await manage(session.tokens.access_token,body,project?'projects':'control');
      res.setHeader('Content-Type','application/json');
      return end(reply.error ? 400 : 200,JSON.stringify(reply));
    }
    headers.set('Authorization','Bearer '+session.tokens.access_token);
    const result=await fetch(upstream+endpoint,{method:req.method, headers, body,
      redirect:'error',signal:AbortSignal.timeout(30000)});
    if (result.status===401) sessions.delete(sid);
    const id=result.headers.get('Mcp-Session-Id');
    if (id) res.setHeader('Mcp-Session-Id',id);
    res.setHeader('Content-Type','application/json');
    end(result.status,Buffer.from(await result.arrayBuffer()));
  }
  return createServer({requestTimeout:15000},(req,res)=>route(req,res).catch(()=>res.writeHead(502).end()))
    .once('close',()=>clearInterval(sweep));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const {ORIGIN, ISSUER, CLIENT_ID, CLIENT_SECRET_FILE} = process.env;
  if (new URL(ORIGIN).origin !== ORIGIN || !ORIGIN.startsWith('https://')) throw Error('Expected HTTPS origin');
  const config=await oidc.discovery(new URL(ISSUER),CLIENT_ID,readFileSync(CLIENT_SECRET_FILE,'utf8').trim());
  const assets=new Map([...files.values()].map(([,file])=>[file,readFileSync(file)]));
  explorer(config,ORIGIN,'http://127.0.0.1:8080',assets,(process.env.ADMIN_SUBJECTS||'').split(/\s+/).filter(Boolean)).listen(8280,'127.0.0.1');
}
