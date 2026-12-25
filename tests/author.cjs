const {chromium} = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const [url,out,scenario] = process.argv.slice(2);
const token = fs.readFileSync(0,"utf8");
async function check(browser,width) {
  const page = await browser.newPage({viewport:{width,height:850}});
  page.setDefaultTimeout(6000);
  const errors = [];
  page.on("pageerror",e => errors.push(e.message));
  page.on("request",r => { if (!r.url().startsWith(url)) errors.push(r.url()); });
  const enter = label => page.getByRole("button",{name:label,exact:true}).press("Enter");
  const input = label => page.getByLabel(label,{exact:true});
  const create = async (kind,key) => {
    const box = input(kind+" name");
    await box.fill(key);
    await box.press("Enter");
  };
  await page.goto(url);
  await input("Operator token").fill(token);
  await enter("Open project");
  if (scenario === "drift") {
    await enter("Dismiss");
    await enter("Undo dismissal");
    for (let i = 0; i < 2; ++i) {
      assert(await page.getByRole("button",{name:"Accept rename"}).isDisabled());
      await input("Approve sales reads orders.client_id").press("Space");
      await enter("Accept rename");
      if (!i) await enter("Undo rename");
    }
    await enter("Review & export");
    await page.getByText("Configuration valid",{exact:false}).waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const download = page.waitForEvent("download");
    await enter("Download ontology.yaml");
    await (await download).saveAs(out);
    assert.deepEqual(errors,[]);
    await page.close();
    console.log("Schema repair",width,"passed");
    return;
  }
  if (scenario === "links") {
    await page.getByText("orders.buyer_id → buyers.id",{exact:true}).waitFor();
    await enter("Dismiss");
    await enter("Undo dismissal");
    const link = input("Link name");
    assert.equal(await link.inputValue(),"buyer");
    await link.fill("id");
    await enter("Accept");
    assert.equal(await link.evaluate(e => e.validity.valid),false);
    await link.fill("buyer");
    await enter("Accept");
    await enter("Suggested relationships");
    await enter("View buyer");
    await enter("Review & export");
    await page.getByText("Configuration valid",{exact:false}).waitFor();
    const access = page.locator("#access details").filter({hasText:"support"});
    assert((await access.textContent()).includes("denied"));
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const download = page.waitForEvent("download");
    await enter("Download ontology.yaml");
    await (await download).saveAs(out);
    await enter("orders");
    await page.getByLabel("Source ·").fill("missing.csv");
    await enter("Suggested relationships");
    await page.getByText("Evidence expired.",{exact:false}).waitFor();
    page.once("dialog",d => d.accept());
    await enter("Disconnect");
    assert.deepEqual(errors,[]);
    await page.close();
    console.log("Relationship review",width,"passed");
    return;
  }
  if (scenario) {
    await page.locator("#sidebar").getByText("orders",{exact:true}).press("Enter");
    if (scenario === "rest") {
      assert.equal(await page.getByRole("combobox",{name:"Authentication"}).inputValue(),"bearer");
      assert.equal(await input("Array field").inputValue(),"data");
      await page.getByRole("combobox",{name:"Pagination"}).selectOption("offset");
      assert.equal(await input("Page size").inputValue(),"100");
      await page.getByRole("combobox",{name:"Pagination"}).selectOption("cursor");
      assert.equal(await input("Continuation field").inputValue(),"next_cursor");
      await input("Cache seconds").fill("301");
      await page.locator("#message.error").waitFor();
      await input("Cache seconds").fill("30");
    }
    if (scenario === "sheet") {
      const select = name => page.getByRole("combobox",{name,exact:true});
      assert.equal(await select("id · type").inputValue(),"text");
      assert.equal(await select("amount · type").inputValue(),"integer");
      await select("id · type").selectOption("boolean");
      await page.locator("#message.error").waitFor();
      await select("id · type").selectOption("text");
      await create("Relationship","buyer");
      await select("buyer · via").selectOption("buyer_id");
      await select("buyer · to").selectOption("customers");
    }
    await enter("Open customers · key id");
    await enter("orders.buyer → customers");
    await enter("local");
    for (const key of ["orders.id","orders.amount","orders.buyer_id","customers.id","customers.name"]) {
      await input(key).press("Space");
    }
  } else {
    await create("Object","Visit");
    await page.locator("#message.error").waitFor();
    await page.getByLabel("Source ·").fill("data/visits.csv");
    for (const key of ["visit_id","listing_id","contact"]) await create("Property",key);
    await page.getByRole("combobox",{name:"Key",exact:true}).selectOption("visit_id");
    await input("contact · identifier").press("Space");
    await create("Relationship","listing");
    await page.getByRole("combobox",{name:"listing · via"}).selectOption("listing_id");
    await page.getByRole("combobox",{name:"listing · to"}).selectOption("Listing");
    await enter("Open Listing · key listing_id");
    await enter("Visit.listing → Listing");
    await enter("listing-maintenance");
    for (const key of ["visit_id","listing_id"]) await input("Visit."+key).press("Space");
  }
  await enter("Review & export");
  await page.getByText("Configuration valid",{exact:false}).waitFor();
  if (!scenario) await page.locator(".impactReview").getByText("Visit.listing → Listing",{exact:false}).waitFor();
  const row = page.locator("#access details").filter({hasText:scenario ? "local" : "listing-maintenance"}).locator("tr").filter({hasText:scenario ? "field customers.email" : "field Visit.contact"});
  assert.equal(await row.locator("td").last().innerText(),"denied");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const download = page.waitForEvent("download");
  await enter("Download ontology.yaml");
  await (await download).saveAs(out);
  if (!scenario) {
    await input("Reason for the change").fill("Review <Visit>");
    const proposal = page.waitForEvent("download");
    await enter("Download proposal");
    const file = await (await proposal).path();
    page.once("dialog",dialog => dialog.accept());
    await enter("Discard changes");
    await enter("Review & export");
    await page.locator("#proposalFile").setInputFiles(file);
    await page.locator("#incomingDraft").getByText("Review <Visit>",{exact:true}).waitFor();
    assert.equal(await page.locator("#sidebar").getByText("Visit",{exact:true}).count(),0);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await enter("Use as draft");
    await page.getByText("Configuration valid",{exact:false}).waitFor();
  }
  // Hold a successful validation until a later invalid edit has been rejected.
  await enter(scenario ? "orders" : "Visit");
  const held = new Promise(resolve => page.route("**/author",async route => {
    const response = await route.fetch();
    resolve(() => route.fulfill({response}));
  },{times:1}));
  const source = page.getByLabel("Source ·");
  await source.fill("data/new.csv");
  const release = await held;
  await source.fill("invalid");
  await page.locator("#message.error").waitFor();
  await release();
  await enter("Review & export");
  assert(await page.locator("#download").isDisabled());
  page.once("dialog",dialog => dialog.accept());
  await enter("Discard changes");
  await page.getByText("Configuration valid",{exact:false}).waitFor();
  assert.equal(await page.locator("#sidebar").getByText("Visit",{exact:true}).count(),0);
  await enter("Disconnect");
  assert.equal(await page.locator("#workspace").textContent().then(s => s.includes("Visit")),false);
  assert.deepEqual(errors,[]);
  await page.close();
  console.log("Author",scenario || "listings",width,"passed");
}
(async () => {
  const browser = await chromium.launch({channel:"chrome"});
  try { for (const width of [1200,390]) await check(browser,width); }
  finally { await browser.close(); }
})().catch(e => {console.error(e);process.exitCode=1;});
