// NODE_PATH=$PWD/node_modules node check.cjs http://localhost:8080
const { chromium } = require('@playwright/test');
const assert = require('node:assert/strict');

const origin = new URL(process.argv[2]).origin;
const repo = 'https://github.com/andreyka/hotend';
const sizes = [[360, 800], [390, 844], [768, 1024], [1024, 768], [1440, 900], [1920, 1080]];

async function check(browser, [width, height]) {
  const reducedMotion = width === 360 || width === 1440 ? 'reduce' : 'no-preference';
  const page = await browser.newPage({ viewport: { width, height }, reducedMotion });
  const errors = new Set(), warnings = new Set();
  page.setDefaultTimeout(12000);
  page.on('pageerror', e => errors.add(e.message));
  page.on('console', m => {
    if (m.type() === 'error' || /content security policy/i.test(m.text())) errors.add(m.text());
    else if (m.type() === 'warning') warnings.add(m.text());
  });
  page.on('response', r => { if (r.status() >= 400) errors.add(r.status() + ' ' + r.url()); });
  page.on('requestfailed', r => errors.add(r.failure()?.errorText + ' ' + r.url()));
  // Inspect external hrefs only. Do not follow them or permit unexpected network access.
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin || url.protocol === 'data:') return route.continue();
    errors.add('Unexpected external request ' + url.origin);
    return route.abort();
  });
  try {
    await page.goto(origin + '/');
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    assert.equal(await page.locator('h1:visible').count(), 1, 'Expected one visible h1');
    for (const path of ['/releases/tag/v0.1.3', '/blob/v0.1.3/docs/INSTALL.md']) {
      assert.ok(await page.locator(`a[href="${repo}${path}"]:visible`).count(), 'Missing visible ' + path);
    }
    await page.keyboard.press('Tab');
    const focus = page.locator(':focus');
    assert.ok(await focus.isVisible(), 'No visible keyboard focus');
    const first = await focus.elementHandle();
    await page.keyboard.press('Tab');
    assert.ok(await focus.isVisible(), 'Keyboard focus lost');
    assert.ok(!await first.evaluate(el => document.activeElement === el), 'Tab did not advance');
    const result = await page.evaluate(async reduced => {
      const issues = [], root = document.documentElement;
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      if (matchMedia('(prefers-reduced-motion: reduce)').matches !== reduced) issues.push('Motion preference mismatch');
      for (let y = 0; y < root.scrollHeight; y += Math.floor(innerHeight * 0.85)) {
        scrollTo({ top: y, behavior: 'instant' });
        await frame();
        if (root.scrollWidth > root.clientWidth) issues.push(`Overflow ${root.scrollWidth - root.clientWidth}px at y=${y}`);
      }
      const images = [...document.images].filter(img => img.getClientRects().length);
      for (const img of images) {
        if (!img.hasAttribute('alt')) issues.push('Missing alt on ' + img.src);
        try { await img.decode(); } catch { issues.push('Broken image ' + img.src); }
      }
      for (const font of document.fonts) if (font.status === 'error') issues.push('Broken font ' + font.family);
      for (const a of document.links) {
        if (a.origin === location.origin && a.hash && !document.getElementById(decodeURIComponent(a.hash.slice(1)))) {
          issues.push('Missing anchor ' + a.hash);
        }
      }
      const ids = [...document.querySelectorAll('[id]')].map(el => el.id);
      if (new Set(ids).size !== ids.length) issues.push('Duplicate IDs');
      for (const attr of ['aria-controls', 'aria-labelledby', 'aria-describedby']) {
        for (const el of document.querySelectorAll('[' + attr + ']')) {
          for (const id of el.getAttribute(attr).trim().split(/\s+/)) if (!ids.includes(id)) issues.push(attr + ' missing ' + id);
        }
      }
      if (reduced && document.getAnimations().some(a => a.playState === 'running' && a.effect?.getTiming().iterations === Infinity)) {
        issues.push('Continuous animation under reduced motion');
      }
      return { issues, images: images.length, links: document.links.length };
    }, reducedMotion === 'reduce');
    for (const issue of result.issues) errors.add(issue);
    for (const role of ['link', 'button', 'tab', 'slider', 'checkbox', 'textbox', 'combobox', 'switch']) {
      if (await page.getByRole(role, { name: '', exact: true }).count()) errors.add('Unnamed ' + role);
    }
    console.log(`${width}×${height} motion=${reducedMotion} links=${result.links} images=${result.images}`);
  } catch (e) {
    errors.add(e.message);
  } finally {
    for (const warning of warnings) console.warn(width, 'warning', warning);
    for (const error of errors) console.error(width, 'FAIL', error);
    if (errors.size) process.exitCode = 1;
    await page.close();
  }
}

(async () => {
  const browser = await chromium.launch();
  try { for (const size of sizes) await check(browser, size); }
  finally { await browser.close(); }
  if (!process.exitCode) console.log('All six homepage checks passed.');
})().catch(e => { console.error(e); process.exitCode = 1; });
