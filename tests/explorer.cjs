const {chromium} = require("playwright-core");
const assert = require("node:assert/strict");
const [purpose, url] = process.argv.slice(2);
const token = require("node:fs").readFileSync(0,"utf8");

async function check(browser, width) {
  const page = await browser.newPage({viewport:{width,height:850}});
  page.setDefaultTimeout(5000);
  const errors = [], calls = [];
  page.on("pageerror", e => errors.push(e.message));
  page.on("request", r => {
    if (!r.url().startsWith(url)) errors.push("External request");
    if (r.method() === "POST" && r.postDataJSON().method === "tools/call") calls.push(r.postDataJSON().params);
  });
  const wait = selector => page.locator(selector).first().waitFor();
  const click = selector => page.locator(selector).first().click();
  const result = value => page.locator("#result").getByText(value,{exact:true}).first().waitFor();
  const fits = async () => assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const focus = async selector => {
    for (let i=0; i<40; i++) {
      if (await page.locator(selector).first().evaluate(el => document.activeElement === el)) {
        return;
      }
      await page.keyboard.press("Tab");
    }
    throw Error("Cannot reach " + selector);
  };
  const enter = async selector => {
    await focus(selector);
    await page.keyboard.press("Enter");
  };
  await page.goto(url);
  await page.fill("#token",token);
  await page.keyboard.press("Enter");
  await wait("#workspace");
  if (purpose === "identities") {
    await page.selectOption("#object","Customer");
    await click("#identities");
    await click("summary:has-text('CRM C1')");
    await page.getByLabel("Select Billing B7").check();
    await page.getByLabel("Select Contacts S4").check();
    await page.locator("#result details[open] input[required]").fill("Reviewed");
    await click("button:has-text('Preview selected matches')");
    await wait("button:has-text('Confirm decision')");
    await fits();
    await click("button:has-text('Cancel')");
    await wait("summary:has-text('CRM C1')");
    await fits();
    await click("summary:has-text('CRM C2')");
    const c2=page.locator("#result details").filter({has:page.locator("summary:has-text('CRM C2')")});
    await c2.locator("input[required]").fill("Checked competing contact");
    await c2.getByText("Reject S6",{exact:true}).press("Enter");
    await page.getByText("Confirm decision",{exact:true}).press("Enter");
    await wait("#receipt:has-text('Recorded decision')");
    await click("summary:has-text('CRM C2 · proposed')");
    await c2.locator("input[required]").fill("Restore for review");
    await c2.locator("summary:has-text('Decision history')").press("Enter");
    await c2.getByText("Reverse last decision",{exact:true}).press("Enter");
    await page.getByText("Confirm decision",{exact:true}).press("Enter");
    await wait("summary:has-text('CRM C2 · ambiguous')");
    await fits();
  } else if (purpose === "quality") {
    await wait("#observation:has-text('Quality fail')");
    await click("#refreshStatus");
    await wait("#observation:has-text('Quality fail')");
    await fits();
  } else if (purpose === "freshness") {
    await wait("tbody tr");
    const update = async stamp => {
      const fs = require("node:fs");
      fs.writeFileSync("inventory.csv","sku,available,updated_at\nA12,9,"+stamp+"\n");
      require("node:child_process").execFileSync(process.argv[4],["status","--refresh"],{env:{PATH:process.env.PATH}});
      await page.locator("#refreshStatus").press("Enter");
    };
    await page.fill("#search","A12");
    await update("2020-01-01T00:00:00Z");
    await wait("#observation:has-text('Stale')");
    await update(new Date().toISOString());
    await wait("#observation:has-text('Fresh')");
    assert.equal(await page.inputValue("#search"),"A12");
    assert((await page.locator("#object option").first().textContent()).includes("Fresh"));
    await fits();
    await click("tbody button");
    await wait("#observation:has-text('Fresh')");
    await fits();
  } else if (purpose === "preview") {
    await wait("tbody tr");
    assert.equal(await page.locator("tbody tr").count(),10);
    assert(await page.locator("#query").isHidden());
    for (let i=0;i<3;i++) await click("#next");
    assert.equal(await page.locator("tbody tr").count(),9);
    await click("#sort-0");
    await page.fill("#search","002");
    await page.keyboard.press("Enter");
    assert.equal(await page.locator("tbody tr").count(),1);
    await result("002");
    assert(!calls.length);
  } else if (purpose === "limited" || purpose === "impact-limit") {
    await wait("#notice:has-text('result_rows')");
    await click("#retry");
    await wait("#notice:has-text('result_rows')");
    if (purpose === "limited") {
      await click("#query");
      await page.fill("#sql","SELECT price FROM listing LIMIT 1");
      await click("#run");
      await wait("pre:has-text('120000')");
    } else {
      await page.fill("#search","54");
      await page.keyboard.press("Enter");
      await wait("#row-0");
    }
  } else if (purpose === "empty") {
    await wait("#status:has-text('No visible fields')");
    assert(!calls.some(c => c.name === "query"));
  } else {
    await wait("tbody tr");
    await fits();
  }
  if (purpose === "files") {
    await page.fill("#search","Ana");
    await page.keyboard.press("Enter");
    await wait("#range:has-text('1–1')");
    await enter("#row-0");
    await wait("#title:has-text('Customer 001')");
    await result("Ana");
    assert(!(await page.content()).includes("5550101"));
    await enter("#back");
    await wait("#range:has-text('1–1')");
    assert.equal(await page.inputValue("#search"),"Ana");
    assert.equal(await page.evaluate(() => document.activeElement.id),"row-0");
    await fits();
  }
  if (purpose === "links") {
    await page.selectOption("#object","orders");
    await enter("#row-0");
    await result("001");
    await enter("#link-buyer");
    await result("Ana");
    await enter("#incoming-orders-buyer");
    await result("001");
    await result("002");
  }
  if (purpose === "database" || purpose === "sheet") {
    await page.selectOption("#object","orders");
    await enter("#row-0");
    if (purpose === "sheet") await result("001");
    await enter("#link-buyer");
    await result("Ana");
    await enter("#incoming-orders-buyer");
    await result("150");
    await result("120");
    assert(!(await page.content()).includes("ana@example.test"));
    await fits();
  }
  if (purpose === "authored") {
    await page.selectOption("#object","Listing");
    await click("#get");
    await page.fill("#key","1");
    await click("#run");
    await click("#incoming-Visit-listing");
    await result("V1");
    await click("#row-0");
    await wait("#link-listing");
    assert(!(await page.content()).includes("visitor@example.test"));
    assert(!(await page.locator("#result").innerText()).includes("contact"));
  }
  if (purpose.startsWith("impact")) {
    await click("#row-0");
    await click("#timeline-open");
    await click("#impact");
    if (purpose === "impact-limit") {
      await wait("#notice:has-text('result_rows')");
      assert(!await page.locator("#result table").count());
    } else {
      await result("StreetStats depends on Listing");
      await result("330000");
      await result("335000");
      assert(!(await page.content()).includes("phone"));
    }
  }
  if (purpose === "reconcile") {
    if (width === 1200) {
      await enter("#row-0");
      await wait("#review-record");
      await enter("#review-record");
      await result("120000");
      await result("130000");
    } else {
      await enter("#conflicts");
      await result("Baseline unknown · incomplete history");
    }
    await wait(".conflicts button");
    await enter(".conflicts button");
    const form = page.locator(".conflicts form");
    await form.getByLabel("Decision").selectOption("accept");
    await form.getByLabel("Reason").fill("Supplier verified");
    await page.keyboard.press("Enter");
    await wait("button:has-text('Confirm decision')");
    await fits();
    await form.getByLabel("Reason").fill("Revised explanation");
    assert.equal(await form.getByText("Confirm decision").count(),0);
    await page.keyboard.press("Enter");
    await wait("button:has-text('Confirm decision')");
    if (width === 390) {
      await page.route("**/mcp",async route => { await route.fetch(); await route.abort(); },{times:1});
    } else {
      await page.route("**/mcp",route => route.request().postDataJSON().params.name === "conflicts" ?
        route.abort() : route.continue(),{times:2});
    }
    await enter("button:has-text('Confirm decision')");
    if (width === 390) await wait("#receipt:has-text('Outcome unknown')");
    else {
      await wait("#receipt:has-text('recorded')");
      await wait("#notice:has-text('Could not refresh')");
      await click("#retry");
      await wait("#result:has-text('0 pending')");
      await wait("#receipt:has-text('recorded')");
    }
    assert.equal(calls.filter(c => c.name === "reconcile_confirm").length,1);
    assert(!await page.evaluate(() => JSON.stringify(sessionStorage).includes("explanation")));
  }
  if (purpose === "timeline") {
    await enter("#row-0");
    await wait("#timeline-open");
    await enter("#timeline-open");
    await wait("#compare");
    await fits();
    await enter("#compare");
    await result("120000");
    await result(width === 390 ? "125000" : "126000");
    await enter("#back");
    await wait("#timeline");
    await enter("#timeline li:last-child button");
    await result("120000");
    assert.equal(await page.locator("#playground").count(),0);
    await enter("#link-agent");
    await result("Ana Pop");
    await wait("#current");
    await enter("#incoming-Listing-agent");
    await wait("#row-0");
    const version = calls.at(-1).arguments.version;
    assert(version);
    await enter("#row-0");
    await wait("#current");
    assert.equal(calls.at(-1).arguments.version,version);
    assert.equal(await page.locator("#playground").count(),0);
    await enter("#back");
    await wait("#row-0");
    await enter("#back");
    await wait("#current");
    await enter("#back");
    await wait("#current");
    await enter("#current");
    await wait("#timeline-open");
    await enter("#timeline-open");
    await wait("#playground");
    await enter("#playground button");
    await page.fill("#playground input","Reverse last correction");
    await page.keyboard.press("Enter");
    await wait("#review button");
    await fits();
    await enter("#review button");
    await wait("#receipt:has-text('Version')");
    await result(width === 390 ? "126000" : "125000");
    assert(!calls.some(c => c.name.startsWith("act_")));
    assert(!await page.evaluate(() => JSON.stringify(sessionStorage).includes("Reverse last")));
  }
  if (purpose === "playground") {
    const price = "#playground input:first-of-type";
    const reason = "#playground input";
    const confirm = "#review button";
    await enter("#row-0");
    await wait("#playground");
    await enter("#playground button");
    await page.locator(price).first().fill("-1");
    await page.locator(reason).last().fill("Correct advertised price");
    await page.keyboard.press("Enter");
    await wait("#review .failed");
    assert.equal(await page.locator(confirm).count(),0);
    const target = width === 390 ? "126000" : "125000";
    await page.locator(price).first().fill(target);
    await page.keyboard.press("Enter");
    await wait(confirm);
    await fits();
    await page.locator(reason).last().fill("Changed reason");
    assert.equal(await page.locator(confirm).count(),0);
    await enter("#playground form button:has-text('Cancel')");
    assert(!await page.locator("#review").count());
    await enter("#playground button");
    await page.locator(price).first().fill(target);
    await page.locator(reason).last().fill("Verified price");
    await page.keyboard.press("Enter");
    await wait(confirm);
    assert.equal(calls.filter(c => c.name.startsWith("confirm_")).length,0);
    if (width === 390) {
      await page.route("**/mcp",async route => {
        await route.fetch();
        await route.abort();
      },{times:1});
    } else {
      await page.route("**/mcp", route => route.request().postDataJSON().params.name === "get" ?
        route.abort() : route.continue(), {times:2});
    }
    await enter(confirm);
    if (width === 390) await wait("#review:has-text('Outcome unknown')");
    else {
      await wait("#notice:has-text('Could not refresh')");
      await wait("#receipt:has-text('recorded')");
      await click("#retry");
      await result(target);
      await click("#back");
      await result(target);
    }
    assert.equal(calls.filter(c => c.name === "confirm_CorrectPrice").length,1);
    assert(!calls.some(c => c.name.startsWith("act_")));
    assert(await page.evaluate(() => !JSON.stringify(sessionStorage).includes("Verified price")));
  }
  if (purpose === "local") {
    await focus("#search");
    await page.keyboard.type("120000");
    await page.keyboard.press("Enter");
    await wait("#range:has-text('1–1')");
    await enter("#row-0");
    await wait("#link-agent");
    await enter("#link-agent");
    await result("Ana Pop");
    await enter("#incoming-Listing-agent");
    await wait("#row-1");
    await result("150000");
    await fits();
    await enter("#row-1");
    await wait("#link-agent");
    await enter("#back");
    await wait("#row-1");
    assert.equal(await page.evaluate(() => document.activeElement.id),"row-1");
    await enter("#back");
    await wait("#incoming-Listing-agent");
    await enter("#back");
    await wait("#link-agent");
    await enter("#back");
    await wait("#row-0");
    assert.equal(await page.inputValue("#search"),"120000");
    assert.equal(await page.locator("tbody tr").count(),1);
    assert.equal(await page.evaluate(() => document.activeElement.id),"row-0");
    await enter("#clear");
    await wait("#range:has-text('1–2')");
    await enter("#graph");
    await wait("#map");
    const count = calls.length;
    await enter('[id="Outgoing-Listing.agent"]');
    await wait("#title:has-text('Agent')");
    await enter('[id="Incoming-Listing.agent"]');
    await wait("#title:has-text('Listing')");
    await click("#map .edge");
    await wait("#title:has-text('Agent')");
    assert.equal(calls.length,count);
    await fits();
    assert(!(await page.content()).includes("private-555"));
    await page.reload();
    await wait("#row-0");
    assert(await page.evaluate(() => !localStorage.length && sessionStorage.length === 1));
    await click("#query");
    await page.fill("#sql","SELECT '<script>throw 1</script>' AS x");
    await click("#run");
    await wait("pre:has-text('throw 1')");
    await click("#get");
    await page.fill("#key","missing");
    await click("#run");
    await wait("#notice:has-text('unavailable')");
    assert(!await page.locator("#result pre").count());

    // Hold a response until the object has changed.
    let release;
    const held = new Promise(resolve => { release = resolve; });
    await page.route("**/mcp", async route => {
      const response = await route.fetch();
      await held;
      await route.fulfill({response});
    }, {times:1});
    const requested = page.waitForRequest("**/mcp");
    await click("#records");
    const late = await requested;
    await page.selectOption("#object","Agent");
    await result("Ana Pop");
    const finished = page.waitForResponse(r => r.request() === late);
    release();
    await (await finished).finished();
    await result("Ana Pop");
  }
  if (purpose === "items") {
    // Simulate the source changing between requests without changing the shared fixture.
    const changeRows = transform => page.route("**/mcp", async route => {
      const response = await route.fetch();
      const body = await response.json();
      const content = body.result.content[0];
      content.text = JSON.stringify(transform(JSON.parse(content.text)));
      await route.fulfill({response, json:body});
    }, {times:1});
    await enter("#row-0");
    await wait("#link-next");
    await changeRows(rows => [...rows.slice(1), {...rows[0], c0:"replacement"}]);
    await enter("#back");
    await wait("#row-0");
    assert.equal(await page.evaluate(() => document.activeElement.id),"title");
    await changeRows(() => []);
    await enter("#next");
    await wait("#notice button:has-text('First page')");
    await enter("#notice button");
    await wait("#range:has-text('1–10')");
    await changeRows(() => []);
    await enter("#records");
    await wait("#notice button:has-text('Reload')");
    await page.route("**/mcp", route => route.abort(), {times:1});
    await enter("#notice button");
    await wait("#retry");
    assert.equal(await page.locator("tbody tr").count(),0);
    await enter("#retry");
    await wait("#range:has-text('1–10')");
    await fits();
    await click("#next");
    await wait("#range:has-text('11–20')");
    await click("#next");
    await wait("#range:has-text('21–23')");
    await click("#row-0");
    await wait("#link-next");
    await click("#link-next");
    await wait("#title:has-text('9007199254740993')");
    await click("#incoming-Item-other");
    const keys = [];
    for (const range of ["1–10","11–20","21–23"]) {
      await wait("#range:has-text('" + range + "')");
      keys.push(...await page.locator("tbody button").allTextContents());
      if (keys.length < 23) await click("#next");
    }
    assert.deepEqual(keys,Array.from({length:23},(_,i)=>String(9007199254740993n+BigInt(i))));
    await click("#row-0");
    await wait("#link-next");
    await click("#back");
    await wait("#range:has-text('21–23')");
    await click("#back");
    await wait("#incoming-Item-other");
    await click("#back");
    await wait("#link-next");
    await click("#back");
    await wait("#range:has-text('21–23')");
    await click("th button:has-text('amount')");
    await wait("th[aria-sort=ascending]:has-text('amount')");
    await click("th button:has-text('amount')");
    await wait("th[aria-sort=descending]");
    assert.equal(await page.textContent("#row-0"),"9007199254741014");
    await page.fill("#search","no match");
    await page.keyboard.press("Enter");
    await wait("#notice button:has-text('Clear filters')");
    await enter("#notice button");
    await wait("th[aria-sort=descending]");
    assert.equal(await page.inputValue("#search"),"");
    await page.fill("#search","CAFÉ '%_\\<script>");
    await page.selectOption("#field","amount");
    await page.fill("#value","11");
    await click("#criteria .primary");
    await wait("#range:has-text('1–1')");
    assert.equal(await page.textContent("#row-0"),"9007199254741015");
    assert.equal(await page.locator("td script").count(),0);
    await click("#clear");
    await page.selectOption("#field","label");
    for (const [op,id] of [["empty","9007199254740993"],["null","9007199254740994"]]) {
      await page.selectOption("#op",op);
      await click("#criteria .primary");
      await wait("#range:has-text('1–1')");
      assert.equal(await page.textContent("#row-0"),id);
    }
  }
  if (purpose === "protected") {
    assert(!await page.locator("td button").count());
    assert(!calls.find(c => c.name === "query").arguments.sql.includes('"id"'));
    await click("#get");
    await page.fill("#key","9007199254740993");
    assert(await page.locator("#reason").evaluate(el => el.required));
    await page.fill("#reason","identify");
    await click("#run");
    await wait("#link-next");
    await click("#link-next");
    assert.equal(await page.inputValue("#reason"),"");
    assert.equal(await page.inputValue("#key"),"9007199254740993");
    await click("#back");
    assert.equal(await page.inputValue("#key"),"");
    assert.equal(calls.filter(c => c.name === "get").length,1);
  }
  if (purpose === "masked") {
    await wait("#notice:has-text('hidden or protected')");
    await page.fill("#search","9007199254740993");
    await page.keyboard.press("Enter");
    await wait("#notice:has-text('No matches')");
    assert.equal(await page.locator("tbody tr").count(),0);
    assert(!await page.locator("td button").count());
    assert(!calls.find(c => c.name === "query").arguments.sql.includes('"id"'));
  }
  if (purpose === "listing-maintenance" || purpose === "agent-outreach" || purpose === "items") {
    const before = calls.length;
    await click("#graph");
    await wait("#map");
    assert.equal(calls.length,before);
    const [nodes, edges] = {"listing-maintenance":[4,3], "agent-outreach":[1,0], items:[1,2]}[purpose];
    assert.equal(await page.locator("#map g").count(),nodes);
    assert.equal(await page.locator("#map .edge").count(),edges);
    if (purpose === "listing-maintenance") assert(!(await page.content()).includes("phone"));
    if (purpose === "listing-maintenance") {
      await click("#map .selected");
      await click("#row-0");
      await click("#playground button");
      await page.locator("#playground input").first().fill("125000");
      await page.locator("#playground input").last().fill("Numeric correction");
      await click("#playground .primary");
      await wait("#review button");
      assert.equal(calls.at(-1).arguments.price,125000);
      await click("#playground form button:has-text('Cancel')");
      await click("#link-agent");
      await result("Ana Pop");
      assert(!(await page.content()).includes("phone"));
      await click("#back");
      await wait("#link-agent");
      await click("#back");
      await wait("#row-0");
      await click("#back");
      await wait("#map");
      assert.equal(await page.evaluate(() => document.activeElement.id),"node-1");
    }
    await click("#node-0");
    await wait("tbody tr");
    if (purpose === "agent-outreach") {
      assert(!calls.some(c => c.arguments.sql?.includes("phone")));
      await click("#get");
      await page.fill("#key","100");
      await page.fill("#reason","contact");
      await click("#run");
      await result("+40700000001");
      await click("#back");
      await wait("tbody tr");
      assert(!(await page.content()).includes("+40700000001"));
    }
  }
  if (purpose === "playground") {
    await page.evaluate(async () => {
      const {run_id} = JSON.parse(await call("start_run", {objective:"Review <prices>"}));
      await call("query", {sql:"SELECT 1 AS example", run_id});
      await call("complete_run", {run_id,status:"completed",conclusion:"Reviewed"});
    });
    await click("#activity > summary");
    await click("#journal button:has-text('Review <prices>')");
    await click("#journal summary:has-text('1 row')");
    await wait("#journal dt:has-text('request id')");
    await fits();
  }
  await click("#disconnect");
  assert.equal(await page.locator("#journal").textContent(), "");
  assert(await page.evaluate(() => !sessionStorage.length));
  assert(calls.every(c => ["describe","query","get","incoming"].includes(c.name) ||
    purpose.startsWith("impact") && ["timeline","impact"].includes(c.name) ||
    purpose === "reconcile" && ["conflicts","reconcile_preview","reconcile_confirm","cancel_preview"].includes(c.name) ||
    purpose === "timeline" && ["timeline","get_at","changes","undo_preview","confirm_CorrectPrice"].includes(c.name) ||
    purpose === "listing-maintenance" && c.name === "preview_CorrectPrice" ||
    purpose === "playground" && ["preview_CorrectPrice","confirm_CorrectPrice","start_run","complete_run","list_runs","get_run"].includes(c.name)));
  assert.deepEqual(errors,[]);
  await page.close();
  console.log(purpose, width, "passed");
}

(async () => {
  const browser = await chromium.launch({channel:"chrome"});
  try {
    await check(browser,1200);
    if (["files","items","masked","empty","local","playground","timeline","reconcile","database","sheet","preview","freshness","quality","identities"].includes(purpose)) await check(browser,390);
  } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exitCode = 1; });
