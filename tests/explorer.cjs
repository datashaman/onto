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
  if (purpose === "limited") {
    await wait("#notice:has-text('result_rows')");
    await click("#retry");
    await wait("#notice:has-text('result_rows')");
    await click("#query");
    await page.fill("#sql","SELECT price FROM listing LIMIT 1");
    await click("#run");
    await wait("pre:has-text('120000')");
  } else if (purpose === "empty") {
    await wait("#status:has-text('No visible fields')");
    assert(!calls.some(c => c.name === "query"));
  } else {
    await wait("tbody tr");
    await fits();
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
    await click("#next");
    await wait("#range:has-text('11–20')");
    await click("#next");
    await wait("#range:has-text('21–23')");
    await click("#row-0");
    await wait("#link-next");
    await click("#link-next");
    await wait("#title:has-text('9007199254740993')");
    await click("#back");
    await wait("#link-next");
    await click("#back");
    await wait("#range:has-text('21–23')");
    await click("th button:has-text('amount')");
    await wait("th[aria-sort=ascending]:has-text('amount')");
    await click("th button:has-text('amount')");
    await wait("th[aria-sort=descending]");
    assert.equal(await page.textContent("#row-0"),"9007199254741014");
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
  await click("#disconnect");
  assert(await page.evaluate(() => !sessionStorage.length));
  assert(calls.every(c => ["describe","query","get"].includes(c.name)));
  assert.deepEqual(errors,[]);
  await page.close();
  console.log(purpose, width, "passed");
}

(async () => {
  const browser = await chromium.launch({channel:"chrome"});
  try {
    await check(browser,1200);
    if (purpose === "local") await check(browser,390);
  } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exitCode = 1; });
