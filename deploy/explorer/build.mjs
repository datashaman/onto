import {readFileSync,writeFileSync,appendFileSync} from 'node:fs';
const read=file=>readFileSync(file,'utf8');
const html=read('index.html').replaceAll('Local explorer','Explorer')
  .replace('/explorer.js','/explore/app.js').replace('/explorer.css','/explore/app.css')
  .replace('<details id="activity"', '<section id="reviews" hidden></section><details id="activity"')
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
<small>YOUR DATA</small>
<div class="bar"><h2>Projects and workspaces</h2><button id="newProject">New project</button><button id="connectLive" disabled>Connect data</button></div>
<button id="operations" hidden>Operations</button>
<dialog id="ops" aria-labelledby="opsTitle">
<div class="bar"><h2 id="opsTitle">Pipeline operations</h2><button id="reloadOps">Reload status</button><button id="closeOps">Close</button></div>
<p id="opsStatus" role="status"></p>
<div class="opsGrid">
<div><small>PROJECT LINEAGE</small><ul id="lineage"></ul></div>
<div id="runInfo"></div>
</div>
</dialog>
<p id="projectStatus" role="status"></p>
<dialog id="liveDialog" aria-labelledby="liveTitle">
<form id="liveForm" method="dialog" autocomplete="off">
<small>LIVE CONNECTION</small><h2 id="liveTitle">Connect data</h2>
<p id="liveNote"></p>
<label>Destination<select id="destination" required></select></label>
<fieldset id="publicDb" hidden disabled>
<legend>Public database · verified TLS</legend>
<label>Hostname<input id="dbHost" maxlength="253" placeholder="db.example.org" required></label>
<label>Port<input type="number" id="dbPort" min="1" max="65535" required></label>
<label>Database<input id="dbName" maxlength="64" required></label>
<label>Schema<input id="dbSchema" maxlength="64" required></label>
<p>Use a public IPv4 hostname. Private networks and file directories need operator approval.</p>
</fieldset>
<fieldset id="credentials">
<legend>Read-only database account</legend>
<label>Username<input id="dbUser" maxlength="1024" required autocomplete="off"></label>
<label>Password<input type="password" id="dbPassword" maxlength="1024" required autocomplete="new-password"></label>
<p>Onto encrypts saved credentials on the server. Workspace members only see the fields and rows you publish.</p>
</fieldset>
<button id="discoverLive" class="primary">Test and discover</button>
<p id="liveStatus" role="status"></p>
<fieldset id="datasets" hidden><legend>Choose datasets</legend><div id="liveObjects"></div>
<p>Preview shows up to five rows and excludes detected identifiers. Review sensitive fields before sharing.</p>
<pre id="sample" hidden></pre>
<label>Project name<input id="liveName" maxlength="64"></label>
<button id="registerLive" class="primary">Create live project</button>
</fieldset>
<button type="button" id="closeLive">Cancel</button>
</form></dialog>
<form id="upload" hidden>
<label>Project name<input id="projectName" required maxlength="64" placeholder="Monthly sales"></label>
<label>Source<select id="source"><option value="">Upload files</option></select></label>
<p id="sourceNote"></p>
<fieldset id="zipOptions" hidden disabled>
<legend>Private native project</legend>
<label>Native project ZIP<input type="file" required id="projectZip" accept=".zip"></label>
<label>Purpose from ontology.yaml<input id="zipPurpose" required value="local" maxlength="128"></label>
<p>Optional source connections · selected data is available to all SQL in this project.</p>
<div id="zipSources"></div>
</fieldset>
<fieldset id="sqlOptions" hidden disabled>
<legend>Materialize a query</legend>
<label>Read-only SQL<textarea id="transformSql" rows="5" maxlength="16384" required placeholder="SELECT id, CAST(amount AS BIGINT) * 2 AS total FROM Orders"></textarea></label>
<label>Output object<input id="outputObject" required value="Results" maxlength="64"></label>
<label>Unique key column<input id="outputKey" required value="id" maxlength="64"></label>
</fieldset>
<div id="fileOptions">
<label>Data files<input type="file" multiple required id="files" accept=".csv,.json,.parquet,.xlsx"></label>
<p>Up to 10 CSV, JSON or Parquet files, or one Excel workbook. 8 MiB total. Excel includes hidden rows and columns.</p>
<label>Optional native model<input type="file" id="nativeModel" accept=".yaml,.yml"></label>
<p>Use ontology.yaml with matching ./data files and full local read access. Its keys replace manual choices.</p>
<details id="advanced"><summary>Choose keys manually</summary>
<label>Object and unique column<input id="keys" placeholder="Orders=id Customers=code"></label>
<p>Use file names without extensions or Excel sheet names. Separate pairs with spaces.</p></details>
</div>
<p>Imported data stays on this server until you delete the project. Your private workspace includes all discovered fields. You choose what to publish.</p>
<button class="primary" id="saveProject">Import files</button> <button type="button" id="cancelUpload">Cancel</button>
</form>
<div id="projectList"></div>
</section>
<dialog id="builder" aria-labelledby="builderTitle">
<div class="bar"><div><small id="pipeOrigin"></small><h2 id="builderTitle">Build a pipeline</h2></div><button id="pipeClose">Close</button></div>
<div class="pipeGrid">
<div>
<div id="steps"></div>
<div class="bar" id="addStep"></div>
</div>
<div id="pipePanel">
<small>INSPECT</small>
<label id="whyLabel">Reason for reading identifiers<input id="pipeWhy" maxlength="512"></label>
<p id="pipeStatus" role="status">Preview a step to check up to ten rows.</p>
<div id="pipeRows"></div>
<details id="pipeDetails" hidden><summary>Generated SQL</summary><pre id="pipeSql"></pre></details>
<hr>
<small>OUTPUT</small>
<label>New project name<input id="pipeName" maxlength="64"></label>
<div class="pipeFields"><label>Object<input id="pipeObject" maxlength="64"></label>
<label>Unique key<input id="pipeKey" maxlength="64" list="outputFields"></label></div>
<datalist id="outputFields"></datalist>
<p>A private snapshot persists after source access ends. Publish up to 8 MiB, then schedule refreshes or build a file.</p>
<button class="primary" id="pipeSave">Publish snapshot</button>
</div></div>
</dialog>
<dialog id="editor" aria-labelledby="editTitle">
<form id="publish">
<div class="bar"><small>WORKSPACE EDITOR</small><button type="button" id="closeEditor">Close</button></div>
<h2 id="editTitle"></h2>
<label>Published workspace<select id="editions"></select></label>
<div class="pair"><label>Workspace name<input id="spaceName" required maxlength="64"></label>
<label>Purpose<input id="spacePurpose" placeholder="sales" required maxlength="64"></label></div>
<label>Existing usernames<input id="members" placeholder="alice, sam" required autocomplete="off"></label>
<p>Only these accounts can open this read-only view. Remove a name to revoke access when you publish.</p>
<h2>Objects and permissions</h2>
<p>Select readable fields. Include each object's key. Identifier fields require a reason to read.</p>
<div id="columns"></div>
<h2>Metrics</h2>
<p>Document how a value was calculated. Members see these definitions alongside the fields. Select readable, non-identifier fields above for the measure and its grain.</p>
<div id="metricDefinitions"></div>
<div class="bar"><label>Measure<select id="metricField"></select></label>
<button type="button" id="addMetric">Define metric</button></div>
<p role="status" id="metricHint"></p>
<h2>Relationships</h2>
<p>Link a field to another object's key. Both must be readable.</p>
<div id="relationships"></div>
<button type="button" id="addLink">Add relationship</button>
<details id="modelMap"><summary>Workspace relationship map</summary>
<p>Select an object to edit its fields or a link to edit its definition.</p>
<div id="draftGraph"></div></details>
<h2>Data quality</h2>
<p>Check readable, non-identifier fields before publication and snapshot refresh. A failed check keeps the previous snapshot.</p>
<div id="qualityRules"></div>
<button type="button" id="addRule">Add quality rule</button>
<h2>Tenant filter</h2>
<p>Use the same column on every included object. Leave both blank to share all rows.</p>
<div class="pair"><label>Column<input id="tenantColumn" placeholder="region"></label>
<label>Keep rows equal to<input id="tenantValue" placeholder="north"></label></div>
<h2>Reconciliation</h2>
<label>Reference check SQL (optional)<textarea id="reconcile" rows="4" maxlength="16384" placeholder="SELECT SUM(amount) AS actual, CAST(500 AS BIGINT) AS expected FROM Orders"></textarea></label>
<p>Return one row with two equal integers or decimals of the same type. Use an independent reference for the same population. This check runs with the workspace permissions and tenant filter before publication and every refresh. A mismatch keeps the previous project data for all workspaces.</p>
<section id="review" aria-live="polite"></section>
<button type="button" id="validateWorkspace">Validate draft</button>
<p role="status" id="draftStatus"></p>
<p role="alert" id="editError"></p>
<div class="bar"><button class="primary" id="publishButton">Publish workspace</button>
<button type="button" id="unpublish" hidden>Unpublish</button></div>
</form></dialog>
<section id="signin" hidden><small>ONTO EXPLORER</small><h1>Sign in to Explorer</h1>
<p>Use your organization’s account to open a private workspace.</p>
<a class="primary" href="/explore/login">Sign in →</a></section>
<details id="connection" hidden><summary>Connect an MCP client</summary><p id="instructions"></p><pre id="config"></pre></details>`);
writeFileSync('index.html',html);
writeFileSync('app.js',['graph.js','explorer.js','identities.js','hosted.mjs','editor.mjs','pipeline.mjs','operations.mjs'].map(read).join('\n'));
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
#projectList button:last-child,#projectList .stale,#projectStatus.error {color:#923415}
#sqlOptions {border:0;padding:0;margin:16px 0;min-width:0}
#projectList pre {white-space:pre-wrap;overflow-wrap:anywhere}
#liveDialog {color:inherit;width:min(540px,94%);max-height:90vh;border:0;border-radius:16px;padding:24px}
#liveDialog::backdrop {background:#102a2480}
#liveDialog fieldset {min-width:0;margin:14px 0;border:1px solid #d7dfd8;border-radius:10px}
#liveDialog p {font-size:14px}
#liveObjects label {display:block;margin:0}
#liveObjects input {display:inline;width:auto;margin-right:8px}
#liveObjects article {border-bottom:1px solid #d7dfd8;padding:12px 0}
#sample {max-height:220px;overflow:auto;white-space:pre}
#liveStatus.error {color:#923415}
#upload {margin:12px 0 20px}
#advanced {margin:16px 0}
`);
appendFileSync('app.css',`
#editor {color:inherit;width:min(720px,94%);max-height:90vh;border:0;border-radius:18px;padding:clamp(18px,4vw,34px)}
#editor::backdrop {background:#102a2480}
#editor p {font-size:14px;margin:8px 0}
#editor .bar {justify-content:space-between}
#editor .pair {display:grid;grid-template-columns:repeat(auto-fit,minmax(185px,1fr));gap:12px}
#editor fieldset {min-width:0;border:1px solid #d7dfd8;border-radius:10px;margin:12px 0}
#editor legend {font-weight:650;overflow-wrap:anywhere}
#editor fieldset label {margin:5px 0;font-weight:400;overflow-wrap:anywhere}
#editor input[type=checkbox] {display:inline;width:auto;margin-right:8px;accent-color:#174c40}
#relationships .bar {padding-bottom:14px;align-items:end}
#relationships label {flex:1 1 130px;margin-top:0}
#review {background:#eff6f1;padding:16px;border-radius:12px;margin:22px 0;overflow-wrap:anywhere}
#editError,#unpublish {color:#923415}
#editor .primary {margin-top:0}
#projectList button:only-child {color:#174c40}
`);
appendFileSync('app.css',`
#builder {color:inherit;width:min(1040px,96%);max-height:94vh;border:0;border-radius:18px;padding:clamp(16px,3vw,30px)}
#builder::backdrop {background:#102a2480}
#builder h2 {margin:4px 0 0;font-size:24px}
.pipeGrid {margin-top:18px;display:grid;grid-template-columns:minmax(0,1.2fr) minmax(0,1fr);gap:24px}
#steps article {position:relative;padding:16px;margin-bottom:22px;border-radius:12px}
#steps article:after {position:absolute;content:'↓';left:22px;bottom:-22px;color:#256a56}
#steps article:first-child {background:#eff6f1}
#builder button,.pipelineFiles button {font-size:14px;padding:8px 12px}
#steps button:last-child {margin-left:auto}
.pipeFields {display:grid;grid-template-columns:repeat(auto-fit,minmax(135px,1fr));gap:0 12px}
.pipeFields label,#pipePanel label {margin-top:12px;min-width:0}
#pipePanel {border-radius:14px;background:#f5f6f1;padding:18px;min-width:0;position:sticky;top:0;align-self:start}
#pipeRows,#pipeSql {overflow:auto;max-height:230px;background:white}
#pipePanel hr {margin:20px 0;border:0;border-top:1px solid #d7dfd8}
#pipeStatus.error {color:#923415}
.pipelineFiles {padding:12px;background:#eff6f1;border-radius:10px;margin:10px 0}
.pipelineFiles select {width:auto;margin:0}
@media(max-width:760px){.pipeGrid{grid-template-columns:minmax(0,1fr)}#pipePanel{position:static}}
`);
appendFileSync('app.css',`
#operations {margin:16px 0 0;width:100%;text-align:left}
#ops {color:inherit;width:min(1010px,96%);max-height:94vh;border:0;border-radius:18px;padding:clamp(16px,3vw,30px)}
#ops::backdrop {background:#102a2480}
#opsTitle {margin-right:auto}
.opsGrid {display:grid;grid-template-columns:minmax(0,2fr) minmax(0,3fr);gap:22px}
#lineage,#lineage ul {list-style:none;padding:0;margin:0}
#lineage {max-height:65vh;overflow:auto}
#lineage ul {padding-left:20px}
#lineage li {position:relative;min-width:155px;padding-top:10px}
#lineage ul>li:before {content:'';position:absolute;top:0;left:-12px;width:11px;height:38px;border:solid #98ada4;border-width:0 0 1px 1px}
#lineage ul>li:not(:last-child):after {content:'';position:absolute;top:38px;bottom:0;left:-12px;border-left:1px solid #98ada4}
#lineage button {width:100%;text-align:left}
#lineage button span {display:block;font-weight:400;font-size:13px}
#lineage button[aria-pressed=true] {box-shadow:inset 4px 0 #174c40;border-color:#174c40;background:#eff6f1}
#runInfo {min-width:0;background:#f5f6f1;padding:18px;border-radius:12px}
#runInfo h2 {margin:0}
#runInfo h3 {font-size:16px;margin:20px 0 6px}
#runInfo .bar {justify-content:flex-start;align-items:end}
#runInfo input {max-width:160px}
#runInfo ol {padding-left:20px;font-size:14px}
#runInfo li {margin-bottom:8px}
#operations.stale,#ops .stale {color:#95370f;border-color:#c68458}
@media(max-width:720px){.opsGrid{grid-template-columns:minmax(0,1fr)}#lineage{max-height:34vh}}
`);
