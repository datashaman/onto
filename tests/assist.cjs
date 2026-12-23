const {chromium}=require("playwright-core");
const assert=require("node:assert/strict");
const token=require("node:fs").readFileSync(0,"utf8");
(async()=>{
  const browser=await chromium.launch({channel:"chrome"});
  try {
    for(const width of [1200,390]){
      const page=await browser.newPage({viewport:{width,height:850}});
      page.setDefaultTimeout(5000);
      const errors=[];
      page.on("pageerror",e=>errors.push(e.message));
      await page.goto(process.argv[2]);
      await page.fill("#token",token);
      await page.press("#token","Enter");
      const send=async text=>{
        await page.getByLabel("Request or follow-up").fill(text);
        await page.press("#prepareTurn:enabled","Enter");
        await page.press("#sendTurn:visible","Enter");
      };
      await send("wait");
      await page.press("#stopTurn:visible","Enter");
      await page.getByText("Cancelled.",{exact:true}).waitFor();
      await send("ask");
      await page.getByText(/question · Which/).waitFor();
      assert.equal(await page.locator("img").count(),0);
      await send("dispatch");
      await page.locator("#proposal h2").first().waitFor();
      await page.getByText("Choose schema and expressions to share").click();
      await page.getByLabel("actions/SetDispatchPrice/rules",{exact:true}).check();
      await send("revise");
      await page.locator("#proposal pre").filter({hasText:"450000"}).first().waitFor();
      assert.equal(await page.locator("#download").isDisabled(),true);
      await page.locator("#proposal input").check();
      await page.getByRole("button",{name:"Accept into draft"}).press("Enter");
      await page.locator("#download:enabled").waitFor();
      assert.match(await page.innerText("#changes"),/450000/);
      page.once("dialog",dialog=>dialog.accept());
      const downloading=page.waitForEvent("download");
      await page.press("#download","Enter");
      const file=await downloading;
      assert.equal(file.suggestedFilename(),"ontology.yaml");
      assert.match(require("node:fs").readFileSync(await file.path(),"utf8"),/450000/);
      await page.press("#undoTurn:visible","Enter");
      await page.locator("#download:enabled").waitFor();
      assert.doesNotMatch(await page.innerText("#changes"),/SetDispatchPrice/);
      assert.deepEqual(errors,[]);
      await page.close();
      console.log("Assisted Author",width,"passed");
    }
  } finally {await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
