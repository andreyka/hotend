const {chromium} = require('@playwright/test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const origin = new URL(process.argv[2]).origin;
const path = require('node:path');
const local = name => path.join(__dirname,'public',name);
const digest = 'bae44569308aff227d48c94998e632e2b31d0bbfb551c9a11a95934973a4ef89';

(async() => {
  await fs.mkdir(path.join(__dirname, 'proofs'), {recursive:true});
  const browser = await chromium.launch({args:['--use-angle=swiftshader','--enable-unsafe-swiftshader']});
  try {
    for (const width of [1366,390]) {
      const mobile = width===390;
      const p=await browser.newPage({viewport:{width,height:mobile?844:900},isMobile:mobile,hasTouch:mobile,reducedMotion:'reduce',permissions:['clipboard-read','clipboard-write']});
      p.setDefaultTimeout(8500);
      const errors=[], requests=[];
      p.on('pageerror',e=>errors.push(e.message));
      p.on('console',m=>{if(m.type()==='error' || /content security policy/i.test(m.text())) errors.push(m.text())});
      p.on('request',req=>requests.push(req.url()));
      p.on('response',r=>{if(r.status()>=400) errors.push([r.status(),r.url()])});
      await p.goto(origin+'/');
      await p.evaluate(()=>document.fonts.ready.then(()=>{}));
      assert(!requests.some(u=>u.endsWith('orbit.js')||u.endsWith('.stl')),'3D is meant to be on demand');
      if (mobile) {
        await p.tap('.menu');
        await p.waitForSelector('nav a:visible');
        await p.tap('nav a[href="#faq"]');
        assert.equal(new URL(p.url()).hash,'#faq');
        await p.waitForSelector('nav',{state:'hidden'});
        await p.click('.foot a[href="#top"]');
      }
      for(const mode of ['drawing','section','solid']){
        await p.click('[data-view='+mode+']');
        await p.waitForSelector('[data-view='+mode+'][aria-pressed=true]');
        await p.evaluate(()=>document.querySelector('#part').decode());
        assert((await p.getAttribute('#part','src')).includes(mode));
      }
      // Hold the first model download. A visible toolbar must have a scene to control.
      let resume;
      const release = new Promise(resolve => { resume = resolve });
      const requested = p.waitForRequest('**/assets/block.stl');
      await p.route('**/assets/block.stl', async route => {
        await release;
        await route.continue();
      }, { times: 1 });
      try {
        await p.click('.exhibit .orbit');
        await requested;
        assert.equal(await p.isVisible('.tools'),false,'controls during loading');
        assert.match(await p.innerText('#viewer-status'),/Loading/);
      } finally { resume() }
      await p.waitForSelector('.tools:visible');
      assert.equal(await p.innerText('#viewer-status'),'');
      await p.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(()=>done()))));
      const model=p.locator('canvas');
      await model.evaluate(el=>el.blur());
      const initial=await model.screenshot({animations:'disabled'});
      await fs.writeFile(path.join(__dirname, 'proofs/initial.png'),initial);
      const {x,y,width:w,height:h}=await model.boundingBox();
      if(mobile) {
        const dev=await p.context().newCDPSession(p);
        const touch=(type,pts)=>dev.send('Input.dispatchTouchEvent',{type,touchPoints:pts});
        await touch("touchStart",[{x:x+w/2,y:y+h/2}]);
        await touch("touchMove",[{x:x+w*.7,y:y+h*.55}]);
        await touch("touchEnd",[]);
      } else {
        await model.press('ArrowLeft');
        await p.mouse.move(x+w/2,y+h/2);
        await p.mouse.down();await p.mouse.move(x+w*.7,y+h*.55,{steps:3});await p.mouse.up();
      }
      await p.waitForTimeout(145);
      assert(!initial.equals(await model.screenshot()),"rotation");
      await p.click('[aria-label="Zoom in"]');
      await p.click('[aria-label="Zoom out"]');
      await p.click('[aria-label="Reset view"]');
      await p.waitForTimeout(145);
      const reset=await model.screenshot({animations:'disabled'});
      await fs.writeFile(path.join(__dirname,'proofs/reset.png'),reset);
      assert(initial.equals(reset),"reset");
      await p.keyboard.press('Escape');
      assert.equal(await p.locator('dialog[open]').count(),0);
      await p.click('.cutaway .orbit');
      await p.waitForSelector('.tools:visible');
      await p.click('#viewer .close');
      for(const image of ['inspect','prepare','review','design']) {
        await p.click('[data-image='+image+'] summary');
        await p.waitForSelector('#screen[src*="'+image+'"]');
        await p.evaluate(()=>document.querySelector('#screen').decode());
        assert.equal(await p.locator('.steps details[open]').count(),1);
      }
      await p.click('#screen-link');
      await p.waitForSelector('#image-dialog[open]');
      await p.click('#image-dialog .close');
      await p.click('.checks summary');
      assert(await p.locator('.checks[open]').isVisible());
      for(const summary of await p.locator('.questions summary').all()) {
        await summary.click();
        assert(await summary.evaluate(el=>el.parentElement.open));
        await summary.click();
      }
      await p.click('.intro .primary');
      assert.equal(new URL(p.url()).hash,'#release');
      await p.click('#copy');
      await p.waitForSelector('#copy:has-text("Copied")');
      assert.equal(await p.evaluate(()=>navigator.clipboard.readText()),digest);
      assert.equal(await p.getAttribute('.installer','href'),'https://github.com/andreyka/hotend/releases/download/v0.1.5/Hotend-Setup-0.1.5.exe');
      assert.equal(await p.getAttribute('.checksum-link','href'),'https://github.com/andreyka/hotend/releases/download/v0.1.5/SHA256SUMS');
      assert.equal(await p.locator('.file span').first().textContent(),'Hotend-Setup-0.1.5.exe');
      assert.match(await p.locator('.package p').textContent(),/381 MB installer is unsigned/);
      for (const file of ['bearing-mount.step','bearing.py']){
        const [download]=await Promise.all([p.waitForEvent('download'),p.click('.downloads a[download][href$="'+file+'"]')]);
        assert.equal(download.suggestedFilename(),file);
        const bytes=await fs.readFile(await download.path());
        assert(bytes.equals(await fs.readFile(local('assets/'+file))));
      }
      assert.deepEqual(errors,[]);
      assert(requests.every(u=>new URL(u).origin===origin),'unexpected third-party request');
      console.log(width,'passed view changes, 3D rotation, zoom, reset, reopen, tour, FAQ, copy SHA, download integrity');
      await p.close();
    }
    const off=await browser.newPage({javaScriptEnabled:false,viewport:{width:360,height:782}});
    await off.goto(origin);
    assert(await off.isVisible('.installer'));
    assert(await off.isVisible('.checksum-link'));
    assert(await off.isVisible('nav'));
    assert(!await off.isVisible('.exhibit .orbit'));
    await off.close();
    const fallback=await browser.newPage({viewport:{width:375,height:800}});
    await fallback.addInitScript(()=>{HTMLCanvasElement.prototype.getContext=()=>null});
    await fallback.goto(origin);
    await fallback.click('.exhibit .orbit');
    await fallback.waitForSelector('.viewport img:visible',{timeout:7000});
    assert(await fallback.isVisible('#viewer .step'));
    assert.equal(await fallback.isVisible('.tools'),false,'controls on the still fallback');
    await fallback.close();
    console.log('No-JS download and navigation, WebGL fallback passed');
  } finally {await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
