// Exercise the published score, viewer navigation and byte-exact exports.
const {chromium} = require('@playwright/test');
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');
const base = new URL('/benchmarks/', process.argv[2]);

(async () => {
  const browser = await chromium.launch({args:['--use-angle=swiftshader','--enable-unsafe-swiftshader']});
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => {if (m.type() === 'error') errors.push(m.text())});
    const get = async name => {
      const response = await page.request.get(new URL(name,base).href);
      assert.equal(response.status(),200,name);
      return response;
    };
    const data = await (await get('results.json')).json();
    const manifest = await (await get('baseline-step/index.json')).json();
    assert.equal(data.cases.length,11);
    assert.equal(manifest.length,11);
    assert.equal(data.cases.filter(c=>c.criteria.task_shape).length,10);
    assert.equal(data.cases.filter(c=>c.all_passed).length,0);
    assert.equal(data.cases.reduce((total,c) => total+c.requests,0),data.provider_calls);
    const price = n => '$'+n.toFixed(2);
    assert.equal(price(data.cases.reduce((total,c) => total+c.estimated_usd,0)),price(data.estimated_usd));
    assert.deepEqual(manifest.map(m => m.id).sort(),data.cases.map(c => c.id).sort());
    for (const item of manifest) {
      const score = data.cases.find(c => c.id===item.id);
      assert.equal(item.shape,score.criteria.task_shape);
      assert.equal(item.contract,score.criteria.contract_kept);
      assert.equal(price(item.cost),price(score.estimated_usd));
      const blob = await (await get('baseline-step/'+item.id+'.step')).body();
      assert.equal(createHash('sha256').update(blob).digest('hex'),item.sha256);
    }
    for (const width of [390,1366]) {
      await page.setViewportSize({width,height:860});
      await page.goto(base.href);
      assert.equal(await page.locator('tbody tr').count(),data.cases.length);
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
      for (const {id,model,criteria,estimated_usd,all_passed} of data.cases) {
        const row = page.locator('tbody tr#'+id);
        const link = row.locator('a');
        assert.ok((await link.textContent()).endsWith(model),id);
        assert.equal(await link.getAttribute('href'),'gallery/#'+id);
        assert.equal(Object.values(criteria).every(v=>v===true || v===null),all_passed);
        assert.deepEqual(await row.locator('td').allTextContents(),[
          criteria.task_shape?'Pass':'Fail',criteria.contract_kept?'Pass':'Fail',
          criteria.proposed_not_started?'Yes':'No',price(estimated_usd)
        ],id);
      }
      await page.locator('#phone_case a').click();
      await page.waitForSelector('#name:not(:empty)');
      assert.equal(await page.locator('#name').innerText(),'Phone case');
      assert.match(await page.locator('#dl').getAttribute('href'),/phone_case[.]step$/);
      await page.locator('#models button').first().click();
      assert.equal(await page.locator('#name').innerText(),'Mug coaster');
      await page.goto(new URL('parameters/',base).href);
      await page.locator('#models button').last().click();
      assert.match(await page.locator('#dl').getAttribute('href'),/ring_50/);
      await page.goto(new URL('clearance/',base).href);
      await page.locator('button[data-key="6"]').click();
      assert.match(await page.locator('body').innerText(),/427[.]52/);
    }
    assert.deepEqual(errors,[]);
    console.log("11 downloads, result summaries and three viewers passed on phone and desktop.");
  } finally { await browser.close() }
})().catch(error=>{console.error(error);process.exitCode=1});
