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
    const manufacturing = await (await get('manufacturing-2026-12-17.json')).json();
    for (const build of manufacturing.builds) {
      const poses = await (await get(build.poses)).body();
      assert.equal(createHash('sha256').update(poses).digest('hex'),build.sha256);
      assert.equal(poses.toString().trim().split('\n').length,12);
    }
    const comparison = await (await get('comparison.json')).json();
    const {cad_bench: study, benchcad_samples: sample} = comparison;
    const freshFile = 'cad-bench-2026-12-19.json';
    const engineeringFile = 'engineering-2026-12-19.json';
    const names=[freshFile,engineeringFile,...['verification','workflows','manufacturing','cad-history','experiments']
      .map(stem=>stem+'-2026-12-19.json')];
    const bundleName='hotend-benchmarks-2026-12-19.zip';
    for (const name of [...names,bundleName]) {
      const body=await (await get(name)).body();
      const expected=require('node:fs').readFileSync(require('node:path').join(__dirname,'public','benchmarks',name));
      assert.ok(body.equals(expected),name);
    }
    const fresh = await (await get(freshFile)).json();
    const engineering = await (await get(engineeringFile)).json();
    assert.equal(fresh.development_snapshot, true);
    assert.equal(fresh.official_submission, false);
    assert.equal(fresh.automatic_review, false);
    assert.equal(fresh.control.score, 0.7701009408517311);
    assert.equal(fresh.development.score, 0.7631421794887615);
    assert.equal(fresh.comparison.change,fresh.development.score-fresh.control.score);
    assert.equal(fresh.date,engineering.date);
    assert.equal(engineering.step_imports.runs.length,2);
    assert.deepEqual(engineering.review_pilot.before,engineering.review_pilot.updated);
    const bridgeFile = 'cad-bench-2026-12-18.json';
    const bridge = await (await get(bridgeFile)).json();
    assert.equal(bridge.automatic_review,false);
    assert.equal(bridge.official_submission,false);
    assert.equal(bridge.development_snapshot,true);
    assert.equal(bridge.current.score,0.7155525448213501);
    assert.equal(bridge.previous_mean,0.7128793283771415);
    const pairedFile = 'cad-bench-2026-12-17.json';
    const paired = await (await get(pairedFile)).json();
    const [control,candidate] = paired.builds;
    assert.deepEqual(paired.builds.map(b=>b.mean.toFixed(4)),['0.7118','0.7296']);
    assert.deepEqual(paired.builds.map(b=>b.runs.map(r=>r.score.toFixed(4))),
      [['0.7137','0.7100'],['0.7471','0.7122']]);
    assert.equal(Math.round(paired.largest_task_contribution/(candidate.mean-control.mean)*100),72);
    const latest = await (await get('latest.json')).json();
    const files = await (await get('latest-step/index.json')).json();
    const {internal, cad_bench:cad} = latest;
    const keys = files.map(m => m.suite+'/'+m.id);
    assert.equal(internal.cases.length,11);
    assert.equal(cad.cases.length,17);
    assert.equal(new Set(keys).size,files.length);
    for (const [i,item] of files.entries()) {
      const key = keys[i];
      assert.ok(latest[item.suite].cases.some(c => c.id===item.id),key);
      for (const [ext,hash] of [['step',item.sha256],['bin',item.mesh_sha256]]) {
        const blob = await (await get('latest-step/'+key+'.'+ext)).body();
        assert.equal(createHash('sha256').update(blob).digest('hex'),hash,key);
      }
    }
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
      assert.equal(await page.locator('#release time').getAttribute('datetime'),latest.date);
      const top = page.locator('#results');
      assert.equal(await top.locator('time').getAttribute('datetime'),fresh.date);
      assert.equal(await page.locator('header a[download]').getAttribute('href'),bundleName);
      const downloads = page.locator('#data');
      assert.equal(await downloads.locator('.rowend a[download]').getAttribute('href'),bundleName);
      assert.deepEqual(await downloads.locator('.data-grid a[download]').evaluateAll(
        links=>links.map(a=>a.getAttribute('href'))), names);
      assert.deepEqual(await page.locator('.report-nav a').evaluateAll(links=>links.map(
        a=>document.querySelectorAll(a.hash).length)),[1,1,1,1,1,1,1]);
      assert.equal(await page.locator('#cad-repeatability tbody tr').count(),6);
      assert.equal(await page.locator('#cad-bridge-archive tbody tr').count(),32);
      assert.equal(await page.locator('#cad-early-diagnostics strong').count(),2);
      assert.match(await page.locator('#cad-history .lede').textContent(),/0\.7227/);
      assert.match(await page.locator('#workflow-replays tbody').textContent(),/0\/1/);
      assert.match(await page.locator('#manufacturing-dec19').textContent(),/19\/20/);
      assert.deepEqual(await page.locator('#functional-outcomes tbody tr:last-child td').allTextContents(),
        ['0/14','4/14','24/28','4/28']);
      assert.deepEqual(await page.locator('#cad-load tbody tr td:last-child').allTextContents(),
        ['0.7116','0.6316','0.7116','0.7142','0.7142']);
      assert.deepEqual(await page.locator('#provider-runs tbody tr td:last-child').allTextContents(),['0.7228','0.5786']);
      for (const id of ['functional-outcomes','cad-load','package-checks','workflow-failures','replay-diagnostics',
                         'manufacturing-dec19-method','cad-repeatability','cad-bridge-archive','cad-early-diagnostics',
                         'review-comparison','provider-runs']) {
        const panel=page.locator('#'+id);
        await panel.locator('summary').click();
        assert.ok(await panel.locator('p').first().isVisible(),id);
      }
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
      assert.equal(await top.locator('a[download]').getAttribute('href'),freshFile);
      assert.equal(await top.locator('.intro-line a').getAttribute('href'),'/#release');
      assert.match(await top.locator('.intro-line p').textContent(),/predate the 0[.]1[.]6 installer/);
      assert.equal(await top.locator('.control-score strong').textContent(),fresh.development.score.toFixed(4)+' / 1');
      assert.match(await top.locator('.control-score p').textContent(),/0[.]0070 below/);
      assert.deepEqual(await top.locator('tbody td').allTextContents(),
        [fresh.control,fresh.development].flatMap(r=>['17/17','9',String(r.design_requests),r.score.toFixed(4)]));
      await top.locator('summary').click();
      assert.ok(await top.locator('details p').first().isVisible());
      assert.equal(await top.locator('details code').textContent(),fresh.prompt_revision);
      assert.match(await top.locator('details').textContent(),/no official ranking/);
      const runtime = page.locator('#engineering');
      assert.equal(await runtime.locator('a[download]').getAttribute('href'),engineeringFile);
      assert.equal(await runtime.locator('time').getAttribute('datetime'),engineering.date);
      assert.deepEqual(await runtime.locator('dd').allTextContents(),['2/4','4/4','39/39','9/9']);
      assert.equal(await runtime.locator('.control-score strong').textContent(),'23 / 60');
      assert.match(await runtime.locator('.control-score p').textContent(),/37 unresolved/);
      assert.deepEqual(await runtime.locator('tbody td').allTextContents(),['0','0','4/9','14','1','6/9','6','0','7/9']);
      await runtime.locator('summary').click();
      assert.match(await runtime.locator('details').textContent(),/19[/]32.*4[/]28/);
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
      const snapshot = page.locator('#december-18');
      assert.equal(await snapshot.locator('time').getAttribute('datetime'),bridge.date);
      assert.equal(await snapshot.locator('a[download]').getAttribute('href'),bridgeFile);
      assert.equal(await snapshot.locator('.control-score strong').textContent(),bridge.current.score.toFixed(4)+' / 1');
      assert.ok((await snapshot.locator('.control-score p').textContent()).includes(bridge.previous_mean.toFixed(4)));
      assert.deepEqual(await snapshot.locator('tbody td').allTextContents(),
        [...bridge.previous,bridge.current].flatMap(r => ['17/17','9','1',r.score.toFixed(4)]));
      assert.match(await snapshot.locator('.rounds p').textContent(),/same task scored zero.*flagged 2 models/);
      await snapshot.locator('summary').click();
      assert.ok(await snapshot.locator('details p').first().isVisible());
      assert.deepEqual(await snapshot.locator('details code').allTextContents(),['2026-12-18.3','2026-12-18.2']);
      assert.match(await snapshot.locator('details').textContent(),/no official ranking/);
      assert.equal(await page.locator('#december-17 time').getAttribute('datetime'),paired.date);
      assert.equal(await page.locator('#december-17 a[download]').getAttribute('href'),pairedFile);
      assert.equal(await page.locator('#december-17 .control-score strong').textContent(),candidate.mean.toFixed(4)+' / 1');
      assert.equal(await page.locator('#december-17 tbody tr').count(),2);
      for (const [i,b] of paired.builds.entries()) {
        const tr = page.locator('#december-17 tbody tr').nth(i);
        assert.deepEqual(await tr.locator('td').allTextContents(),
          [i===0?'26/34':'30/34',...b.runs.map(x=>x.score.toFixed(4)),b.mean.toFixed(4)]);
        assert.equal(await tr.locator('a').getAttribute('href'),'https://github.com/andreyka/hotend/commit/'+b.commit);
      }
      assert.match(await page.locator('#december-17 .control-score p').textContent(),/0[.]0178.*72%/);
      await page.locator('#paired-method summary').click();
      assert.ok(await page.locator('#paired-method p').first().isVisible());
      assert.match(await page.locator('#paired-method').textContent(),/no separate CAD-bench score/);
      const placement = page.locator('#manufacturing');
      assert.deepEqual(await placement.locator('tbody td').allTextContents(),['6/10','2/2','8/12','9/10','2/2','11/12']);
      assert.match(await placement.textContent(), /No parts were physically printed/);
      assert.equal(await placement.locator('.rowend a').first().getAttribute('href'),'https://huggingface.co/datasets/Avkov/FDM-Placement-12');
      await placement.locator('summary').click();
      assert.equal(await placement.locator('details a[download]').count(),2);
      assert.ok(await placement.locator('details code').isVisible());
      assert.equal(await page.locator('#december-15 time').getAttribute('datetime'),comparison.date);
      assert.equal(await page.locator('#december-15 .control-score strong').textContent(),study.builds[0].mean.toFixed(4)+' / 1');
      assert.equal(await page.locator('#benchcad-samples strong').textContent(),sample.mean.toFixed(4));
      assert.match(await page.locator('#benchcad').textContent(),/71[/]81 valid STEP files/);
      assert.match(await page.locator('#benchcad').textContent(),/December 18 run produced 76[/]81 valid files on the first attempt and 77[/]81 STEP files/);
      assert.match(await page.locator('#benchcad').textContent(),/2[/]11 briefs/);
      assert.equal(await page.locator('#december-15 .run-matrix tbody tr').count(),3);
      for (const [i,b] of study.builds.entries()) {
        const tr = page.locator('#december-15 .run-matrix tbody tr').nth(i);
        assert.deepEqual(await tr.locator('td').allTextContents(),
          [...b.runs.map(x=>x.score),b.mean].map(x=>x.toFixed(4)));
        assert.equal(await tr.locator('a').getAttribute('href'),'https://github.com/andreyka/hotend/commit/'+b.commit);
      }
      await page.locator('#comparison-method summary').click();
      assert.ok(await page.locator('#comparison-method p').first().isVisible());
      assert.equal(await page.locator('#december-15 a[download]').getAttribute('href'),'comparison.json');
      assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
      assert.deepEqual(await page.locator('.headline-score').allTextContents(),[
        internal.cases.filter(c=>c.passed).length+' / 11',cad.benchmark_score.toFixed(3)+' / 1'
      ]);
      assert.equal(await page.locator('.case-list details').count(),28);
      assert.equal(await page.locator('.case-list .seen').count(),4);
      assert.equal(await page.locator('.criteria dt').count(),11*12);
      assert.equal(await page.locator('.channels dt').count(),17*3);
      assert.deepEqual(await page.locator('.external summary strong').allTextContents(),
        cad.cases.map(c=>c.overall_score==null ? 'Missing' : c.overall_score.toFixed(3)));
      assert.deepEqual(await page.locator('.model-links a[download]').evaluateAll(
        links=>links.map(a=>a.getAttribute('href'))),keys.map(key=>'latest-step/'+key+'.step'));
      for (const selector of ['.internal details', '.external details']) {
        const row = page.locator(selector).first();
        await row.locator('summary').click();
        assert.ok(await row.locator('.evidence').isVisible());
        assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
      }
      assert.equal(await page.locator('#baseline tbody tr').count(),data.cases.length);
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
      if (files.length) {
        const selected = files.find(m=>m.solid_triangles.length>1) || files[0];
        const key = selected.suite+'/'+selected.id;
        await page.goto(new URL('models/#'+key,base).href);
        const ready = id => page.waitForFunction(id =>
          document.getElementById('download').href.endsWith('/'+id+'.step') &&
          document.getElementById('notice').textContent==='',id,{timeout:12000});
        await ready(key);
        assert.equal(await page.locator('#library a[data-result]').count(),files.length);
        assert.equal(await page.locator('#count').textContent(),String(selected.solid_triangles.length));
        assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
        if (selected.solid_triangles.length>1) await page.locator('#isolate').selectOption('1');
        await page.locator('#view').press('ArrowRight');
        await page.locator('#reset').click();
        assert.equal(await page.locator('#isolate').inputValue(),'');
        const target = keys[keys.length-1]===key ? keys[0] : keys[keys.length-1];
        if (width<900) await page.locator('#switch').selectOption('#'+target);
        else await page.locator('#library a[href="#'+target+'"]').click();
        await ready(target);
        assert.equal(await page.locator('#result').getAttribute('href'),
          '../#'+target.replace('internal/','workflow-').replace('cad_bench/','cad-'));
      }
      await page.goto(new URL('parameters/',base).href);
      await page.locator('#models button').last().click();
      assert.match(await page.locator('#dl').getAttribute('href'),/ring_50/);
      await page.goto(new URL('clearance/',base).href);
      await page.locator('button[data-key="6"]').click();
      assert.match(await page.locator('body').innerText(),/427[.]52/);
    }
    assert.deepEqual(errors,[]);
    console.log('Data archive, 40 CAD-bench rounds, engineering, workflow and slicing checks, 28 release results,',files.length,'release exports, 11 archived exports and viewers verified on phone and desktop.');
  } finally { await browser.close() }
})().catch(error=>{console.error(error);process.exitCode=1});
