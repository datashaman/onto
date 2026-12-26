import {readFileSync,writeFileSync,appendFileSync} from 'node:fs';
const read=file=>readFileSync(file,'utf8');
const html=read('index.html').replaceAll('Local explorer','Explorer')
  .replace('/explorer.js','/explore/app.js').replace('/explorer.css','/explore/app.css')
  .replace('<body>', '<body data-hosted="true">')
  .replace('<button id="disconnect"', '<button id="logout" hidden>Sign out</button><button id="disconnect"')
  .replace('>Disconnect<','>Switch workspace<')
  .replace(/<form id="login"[^]*?<\/form>/, `<form id="login" hidden>
<small>ONTO EXPLORER</small><h1>Choose a workspace</h1>
<p id="intro">Your workspace determines which records and tools you can use.</p>
<label for="token">Workspace and purpose</label>
<select id="token" required></select>
<button class="primary">Open workspace →</button>
</form>
<section id="signin" hidden><small>ONTO EXPLORER</small><h1>Sign in to Explorer</h1>
<p>Use your organization’s account to open a private workspace.</p>
<a class="primary" href="/explore/login">Sign in →</a></section>
<details id="connection" hidden><summary>Connect an MCP client</summary><p id="instructions"></p><pre id="config"></pre></details>`);
writeFileSync('index.html',html);
writeFileSync('app.js',['graph.js','explorer.js','identities.js','hosted.mjs'].map(read).join('\n'));
appendFileSync('app.css',`
#signin {margin:10vh auto;max-width:490px;background:white;border:1px solid #d7dfd8;padding:32px;border-radius:16px}
#signin a {display:inline-block;text-decoration:none;border-radius:8px}
#logout {margin-left:auto}
#connection {margin-bottom:20px}
#connection pre {white-space:pre-wrap;overflow-wrap:anywhere}
`);
