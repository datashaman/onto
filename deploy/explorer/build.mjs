import {readFileSync,writeFileSync,appendFileSync} from 'node:fs';
const read=file=>readFileSync(file,'utf8');
const html=read('index.html').replaceAll('Local explorer','Explorer')
  .replace('/explorer.js','/explore/app.js').replace('/explorer.css','/explore/app.css')
  .replace('<body>', '<body data-hosted="true">')
  .replace('<button id="disconnect"', '<a id="admin" hidden href="/explore/admin">Administration</a><button id="logout" hidden>Sign out</button><button id="disconnect"')
  .replace('>Disconnect<','>Switch workspace<')
  .replace(/<form id="login"[^]*?<\/form>/, `<form id="login" hidden>
<small>ONTO EXPLORER</small><h1>Choose a workspace</h1>
<p id="intro">Your workspace determines which records and tools you can use.</p>
<label for="token">Workspace and purpose</label>
<select id="token" required></select>
<button class="primary">Open workspace →</button>
</form>
<section id="projects" hidden>
<small>ONLY YOU</small>
<div class="bar"><h2>Private projects</h2><button id="newProject">New project</button></div>
<p id="projectStatus" role="status"></p>
<form id="upload" hidden>
<label>Project name<input id="projectName" required maxlength="64" placeholder="Monthly sales"></label>
<label>Data files<input type="file" multiple required id="files" accept=".csv,.json,.parquet,.xlsx"></label>
<p>Up to 10 CSV, JSON or Parquet files, or one Excel workbook. 8 MiB total. Excel includes hidden rows and columns.</p>
<details id="advanced"><summary>Choose keys manually</summary>
<label>Object and unique column<input id="keys" placeholder="Orders=id Customers=code"></label>
<p>Use file names without extensions or Excel sheet names. Separate pairs with spaces.</p></details>
<p>Files stay on this server until you delete the project. Only your account can explore them. All discovered fields are included.</p>
<button class="primary">Import files</button> <button type="button" id="cancelUpload">Cancel</button>
</form>
<div id="projectList"></div>
</section>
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
appendFileSync('app.css',`
#console .columns {display:grid;grid-template-columns:minmax(260px,1fr) minmax(0,2.2fr);gap:20px;align-items:start}
#console a,#admin {color:#175742;margin-left:auto;font-weight:600}
#console article,#console aside {margin-bottom:20px;overflow-wrap:anywhere}
#console .bar label {flex:1 1 155px;min-width:0}
#console h2 {margin:8px 0 16px;font-size:21px}
#console section {background:#eff6f1;padding:16px;margin-top:20px;border-radius:12px}
#console details,#grants .bar {border-top:1px solid #dae3dd;padding:12px 0}
#console summary {font-size:15px}
#console hr {border:0;border-top:1px solid #dae3dd;margin:24px 0}
#console #account {margin-top:16px}
#console #grants strong {margin-right:auto}
#console dialog {color:inherit;width:min(480px,92%);border:0;border-radius:16px;padding:26px}
#console dialog::backdrop {background:#102a2480}
#console #disable,#console .danger,#message.error {color:#9d341c}
@media(max-width:760px){#console .columns{grid-template-columns:1fr;gap:0}}
`);
appendFileSync('app.css',`
#projects {background:white;border:1px solid #d7dfd8;border-radius:16px;max-width:540px;margin:4vh auto;padding:clamp(18px,3vw,32px);overflow-wrap:anywhere}
body:has(#workspace:not([hidden])) #projects {display:none}
body:has(#projects:not([hidden])) #login {margin:3vh auto;max-width:540px;box-shadow:none}
#projects .bar {justify-content:space-between}
#projects p {font-size:14px;margin:10px 0;white-space:pre-wrap}
#projectList .bar {margin-top:14px;border-top:1px solid #d7dfd8;padding-top:12px}
#projectList button:first-child {text-align:left;overflow-wrap:anywhere;flex:1}
#projectList button:last-child,#projectStatus.error {color:#923415}
#upload {margin:12px 0 20px}
#advanced {margin:16px 0}
`);
