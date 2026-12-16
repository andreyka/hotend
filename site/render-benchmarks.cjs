// Build the public report from the sanitized result file. There are no browser
// scripts on this page, so the page and download must always ship together.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {createHash} = require('node:crypto');
const path = require('node:path');
const dir = path.join(__dirname, 'public/benchmarks');
const read = name => fs.readFileSync(path.join(dir, name), 'utf8');
const {date, internal, cad_bench: cad} = JSON.parse(read('latest.json'));
const archive = JSON.parse(read('results.json'));
const hotend = 'https://github.com/andreyka/hotend';
const upstream = 'https://github.com/CAD-bench/cad-bench/blob/f1084c3d345f859ba48a4bd9d5c95bccca7dcb46';
const checks = {
  builds: 'Model builds',
  task_shape: 'Shape matches',
  contract_kept: 'Requirements verified',
  guesses_flagged: 'Assumptions flagged',
  asks_few: 'Up to three questions per reply',
  questions_closed: 'No unresolved dimensions',
  joints_verified: 'Joints verified',
  parts: 'Correct part count',
  plate_ok: 'Plate layout valid',
  proposed_not_started: 'Proposal queued safely',
  gauge_suggested: 'Fit gauge suggested',
  within_budget: 'Run and review completed',
};
const weights = {easy: 1, medium: 2, hard: 3, insane: 4};
// Follow dataset/dataset.toml, including tasks with no reward.
const parts = {
  cube_20mm_z_minus: ['Cube below the XY plane', 'easy'],
  box_30x20x10_z_plus: ['Rectangular box', 'easy'],
  ring_30_20_h10_z_plus: ['Ring spacer', 'easy'],
  l_bracket_40x40x6_2_hole: ['Two-hole L-bracket', 'medium'],
  aluminum_extrusion_20x20x60_5_bore: ['Aluminum extrusion', 'medium'],
  plate_80x40x8_slot_4_hole: ['Four-hole slotted plate', 'medium'],
  hex_nut_af17_h8_bore10: ['Hex nut blank', 'medium'],
  flange_40_24_h20_bolt4: ['Stepped flange', 'hard', true],
  ring_50_30_h12_6_bolt4_pcd40: ['Six-hole ring', 'hard', true],
  step_block_60_40_30_4_hole: ['Stepped block', 'hard', true],
  plate_100x60x12_slot_8_hole: ['Eight-hole slotted plate', 'hard', true],
  spur_gear_m1_z16_t6_bore5: ['Spur gear', 'hard'],
  m3x6_socket_head_zminus: ['M3 socket screw', 'hard'],
  gearbox_functional_collision_trim: ['Two-shaft transmission', 'insane'],
  custom_threaded_pair_nonstandard: ['Threaded bolt and nut', 'insane'],
  compound_gearbox_functional: ['Three-shaft gearbox', 'insane'],
  compound_right_angle_gearbox_reverse: ['Reversing right-angle gearbox', 'insane'],
};
const group = tier => cad.cases.filter(c => c.difficulty === tier);
const sum = (cases, key) => cases.reduce((a,c) => a + Number(c[key]), 0);
const numeric = n => Number.isFinite(n) && n >= 0 && n <= 1;
function near(a,b,what) {
  assert.ok(numeric(a) && Math.abs(a-b) < 1e-6, `${what} expected ${b}, got ${a}`);
}
function verify() {
  assert.match(date, /^\d{4}-\d\d-\d\d$/);
  assert.equal(new Date(date).toISOString().slice(0,10), date);
  for (const suite of [internal, cad]) {
    if (suite.estimated_usd != null) assert.ok(Number.isFinite(suite.estimated_usd) && suite.estimated_usd >= 0);
    for (const c of suite.cases) {
      for (const n of [c.reviews, c.fixes]) assert.ok(Number.isInteger(n) && n >= 0, c.id);
      if (c.error != null) assert.equal(typeof c.error, 'string');
    }
  }
  assert.deepEqual(internal.cases.map(c => c.id), archive.cases.map(c => c.id));
  for (const {id, criteria, passed} of internal.cases) {
    assert.deepEqual(Object.keys(criteria).sort(), Object.keys(checks).sort(), id);
    assert.ok(Object.values(criteria).every(v => [true, false, null].includes(v)), id);
    assert.equal(passed, !Object.values(criteria).includes(false), id);
  }
  assert.deepEqual(cad.cases.map(c => c.id), Object.keys(parts));
  for (const c of cad.cases) {
    assert.equal(c.difficulty, parts[c.id][1], c.id);
    for (const v of [c.overall_score, c.task_score]) assert.ok(v === null || numeric(v), c.id);
    assert.ok([0, 1, true, false, null].includes(c.build_success), c.id);
  }
  let score = 0;
  for (const [tier, weight] of Object.entries(weights)) {
    const cases = group(tier);
    const mean = sum(cases, 'overall_score') / cases.length;
    near(cad[tier + '_score'], mean, tier);
    score += mean * weight / 10;
  }
  near(cad.benchmark_score, score, 'CAD-bench');
  const diagnostic = cad.excluding_four_development_examples;
  let subtotal = 0;
  for (const [tier, weight] of Object.entries(weights)) {
    const other = group(tier).filter(item => !parts[item.id][2]);
    const mean = sum(other, 'overall_score') / other.length;
    near(diagnostic[tier + '_score'], mean, tier + ' excluding examples');
    subtotal += weight * mean / 10;
  }
  near(diagnostic.benchmark_score, subtotal, 'Other 13 cases');
  for (const suite of [internal, cad]) {
    assert.equal(suite.requests, sum(suite.cases, 'requests'));
    assert.ok(Math.abs(suite.estimated_usd - sum(suite.cases, 'estimated_usd')) < 1e-6);
  }
  const unpriced = cad.cases.filter(c => c.estimated_usd == null);
  assert.equal(cad.requests_in_unpriced_cases, sum(unpriced, 'requests'));
  assert.equal(cad.unmetered_requests, unpriced.reduce((total,c) =>
    total + c.requests - (c.partial_usage?.calls ?? 0), 0));
  for (const c of cad.cases) assert.equal(c.known_development_case, Boolean(parts[c.id][2]), c.id);
}
verify();

const esc = s => String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const index = i => String(i + 1).padStart(2,'0');
const title = t => t[0].toUpperCase() + t.slice(1);
const shown = score => score == null ? 'Missing' : score.toFixed(3);
const fmtDate = new Date(date).toLocaleDateString('en-GB', {day:'numeric', month:'short', year:'numeric', timeZone:'UTC'});
const count = key => internal.cases.filter(c => c.criteria[key]).length;
const workflows = sum(internal.cases, 'passed');
const flag = (v, na = 'N/A') => v == null ? `<span class="absent">${na}</span>` :
  v ? '<span class="yes">Pass</span>' : '<span class="no">Fail</span>';
const cell = (label, value) => `<span class="cell"><span class="field">${label}</span>${value}</span>`;
const label = (i, name) => `<span class="case-name"><span class="case-number">${index(i)}</span><span>${name}</span></span>`;
const note = msg => msg ? `<p class="run-note">${esc(msg)}</p>` : '';
const reviews = c => `${c.reviews} review${c.reviews === 1 ? '' : 's'} &nbsp;·&nbsp; ${c.fixes} ${c.fixes === 1 ? 'fix' : 'fixes'}`;
function usage(suite, file, text) {
  const partial = suite.unmetered_requests ? " for recorded usage" : "";
  const cost = suite.estimated_usd == null ? '' : ` &nbsp;·&nbsp; $${suite.estimated_usd.toFixed(2)} estimated${partial}`;
  return `<div class="rowend"><a href="${file}">${text} ↗</a>
<span>${reviews({reviews:sum(suite.cases,'reviews'), fixes:sum(suite.cases,'fixes')})}${cost}</span></div>`;
}

// A saved Hotend STEP is design evidence. The external verifier instead
// evaluated Python source and may have failed even when this file exists.
const files = new Set();
const manifest = fs.existsSync(path.join(dir,'latest-step/index.json')) ?
  JSON.parse(read('latest-step/index.json')) : [];
const models = new Map();
for (const item of manifest) {
  const {suite, id, sha256, mesh_sha256, solid_triangles} = item;
  const key = suite + '/' + id;
  const cases = {internal, cad_bench:cad}[suite]?.cases;
  assert.ok(cases?.some(c => c.id === id) && !models.has(key), key);
  assert.equal(cases.find(c => c.id === id).step_sha256, sha256, key);
  models.set(key, item);
  for (const [ext, expected] of [['step', sha256], ['bin', mesh_sha256]]) {
    const file = key + '.' + ext;
    const bytes = fs.readFileSync(path.join(dir,'latest-step',file));
    assert.equal(createHash('sha256').update(bytes).digest('hex'), expected, file);
    if (ext === 'bin') assert.equal(bytes.length, 36 * solid_triangles.reduce((a,b)=>a+b,0), file);
    files.add(file);
  }
}
for (const suite of ['internal','cad_bench']) {
  for (const c of (suite === 'internal' ? internal : cad).cases) {
    assert.equal(Boolean(c.step_sha256), models.has(suite + '/' + c.id), c.id);
  }
  const folder = path.join(dir,'latest-step',suite);
  if (fs.existsSync(folder)) {
    for (const file of fs.readdirSync(folder)) {
      assert.ok(files.has(suite+'/'+file), 'Unexpected or unindexed design file '+file);
    }
  }
}
function designLinks(key) {
  if (!models.has(key)) return '';
  return `<p class="model-links"><a href="models/#${key}">Inspect in 3D ↗</a>
<a href="latest-step/${key}.step" download>Download STEP ↓</a></p>`;
}
function library(suite, collection, name) {
  const links = collection.cases.map((c,i) => {
    const key = suite + '/' + c.id;
    if (!models.has(key)) return '';
    const local = suite === 'internal';
    const design = esc(local ? archive.cases[i].model : parts[c.id][0]);
    const result = local ? `Workflow ${c.passed ? 'passed' : 'failed'}` :
      `CAD-bench score ${c.overall_score == null ? 'missing' : shown(c.overall_score)}`;
    return `<li><a href="#${key}" data-result="${result}"><small>${index(i)}</small><span>${design}</span></a>
<a href="../latest-step/${key}.step" download aria-label="Download ${design} STEP">↓</a></li>`;
  }).filter(Boolean);
  return links.length ? `<section><h2>${name}</h2><ul>${links.join('\n')}</ul></section>` : '';
}
function workflow(c, i) {
  const {criteria: q} = c;
  const checksList = Object.entries(checks).map(([key,name]) =>
    `<div><dt>${name}</dt><dd>${flag(q[key])}</dd></div>`).join('\n');
  const reasons = Object.keys(checks).filter(key => q[key] === false && c.reasons?.[key])
    .map(key => `<p><strong>${checks[key]}</strong> &nbsp; ${esc(c.reasons[key])}</p>`).join('\n');
  return `<details id="workflow-${c.id}">
<summary>${label(i, esc(archive.cases[i].model))}
${cell('Shape', flag(q.task_shape))}${cell('Requirements', flag(q.contract_kept))}
${cell('Proposal', flag(q.proposed_not_started))}${cell('Workflow', flag(c.passed))}</summary>
<div class="evidence">
<p class="trace">${reviews(c)} &nbsp;·&nbsp; ${Object.values(q).filter(Boolean).length} of ${Object.values(q).filter(v => v != null).length} applicable checks passed</p>
<dl class="criteria">${checksList}</dl>
${note(c.error)}${reasons}${designLinks('internal/'+c.id)}</div></details>`;
}

function cadCase(c, i) {
  const [name, tier, known] = parts[c.id];
  const mark = known ? ' <span class="seen">Dev</span>' : '';
  const report = c.overall_score == null ? 'Missing reward, counted as zero.' : '';
  return `<details id="cad-${c.id}">
<summary>${label(i, name + mark)}${cell('Difficulty', title(tier))}
${cell('Build', flag(c.build_success,'Missing'))}
${cell('Overall', `<strong>${shown(c.overall_score)}</strong>`)}</summary>
<div class="evidence">
<p class="trace">${reviews(c)}</p>
<dl class="channels"><div><dt>Build success</dt><dd>${shown(c.build_success == null ? null : Number(c.build_success))}</dd></div>
<div><dt>Task score</dt><dd>${shown(c.task_score)}</dd></div>
<div><dt>Overall score</dt><dd>${shown(c.overall_score)}</dd></div></dl>
${note(c.error)}${note(report)}${designLinks('cad_bench/'+c.id)}
<p><a href="${upstream}/dataset/${c.id}/instruction.md">Read the original task ↗</a></p>
</div></details>`;
}

// Each column is one task. Scores are also available as text in the rows.
function plot(series) {
  const span = 1000 / series.length;
  return `<svg class="distribution" aria-hidden="true" viewBox="0 0 1000 100" preserveAspectRatio="none">
${series.map((v,i) => {
    const x = Math.round(i * span);
    const w = Math.round(span) - 8;
    const h = Math.round(100 * v);
    return `<rect x="${x}" width="${w}" height="100" rx="4" class="empty"/><rect x="${x}" y="${100-h}" width="${w}" height="${h}" rx="4"/>`;
  }).join('')}</svg>`;
}

const stat = (name, value) => `<div><dt>${name}</dt><dd>${value}</dd></div>`;
const tierStats = Object.entries(weights).map(([tier,weight]) =>
  stat(`${title(tier)} · ${group(tier).length} tasks · ${weight}×`, shown(cad[tier+'_score']))).join('\n');

// December 15 is a separate experiment. Never reuse the release gallery or
// its case scores for these supervised runs.
const comparison = JSON.parse(read('comparison.json'));
const {cad_bench: study, benchcad_samples: sample} = comparison;
const labels = new Map([
  ['2026-12-15.8', 'Control'],
  ['2026-12-15.7', 'Earlier'],
  ['2026-12-15.9', 'Development'],
]);
const mean = values => values.reduce((total,x) => total+x,0)/values.length;
const score4 = n => n.toFixed(4);
const builds = study.builds;
const control = builds[0];
const trials = builds.flatMap(b => b.runs);
const total = sum(trials, 'submitted');
const partial = total - sum(trials,'full_credit');
const clear = sum(trials,'partial_without_finding');
assert.equal(comparison.date, '2026-12-15');
assert.equal(study.revision, upstream.split('/').at(-1));
assert.equal(study.metric, 'benchmark_score');
assert.equal(study.automatic_review, true);
assert.equal(study.attempts_per_task, 1);
assert.equal(study.tasks, 17);
assert.deepEqual(builds.map(b => b.prompt_revision), [...labels.keys()]);
assert.equal(control.prompt_revision, study.control);
assert.equal(new Set(builds.map(b => b.commit)).size, builds.length);
for (const b of builds) {
  assert.match(b.commit,/^[a-f0-9]{40}$/);
  assert.equal(b.runs.length, 3);
  for (const r of b.runs) {
    assert.ok(numeric(r.score) && numeric(r.excluding_four_development_examples));
    for (const key of ['submitted','reviewed','built']) assert.equal(r[key],study.tasks);
    for (const n of [r.full_credit,r.partial_without_finding]) assert.ok(Number.isInteger(n) && n>=0);
    assert.ok(r.full_credit+r.partial_without_finding<=r.built);
  }
  assert.ok(Math.abs(mean(b.runs.map(r => r.score))-b.mean)<1e-12);
}
assert.ok(builds.every(b => b.runs.some((r,i) => builds.some(other => other.runs[i].score>r.score))));
assert.equal(sample.release,'v2.1');
assert.equal(sample.prompt_revision, builds[1].prompt_revision);
assert.match(sample.revision,/^[a-f0-9]{40}$/);
assert.ok(numeric(sample.mean));
assert.equal(sample.examples,9);
assert.equal(sample.core_score,null);
assert.equal(sample.public_score,null);
assert.ok(sample.reviewed <= sample.saved_step && sample.saved_step <= sample.examples);
const spread = b => Math.max(...b.runs.map(r => r.score))-Math.min(...b.runs.map(r => r.score));
assert.ok(builds.slice(1).every(b => control.mean > b.mean && spread(control) < spread(b)));
assert.equal(sample.legacy_circuit_metric,2);
const compareRows = builds.map(b => `<tr>
<th scope="row"><a href="${hotend}/commit/${b.commit}">${labels.get(b.prompt_revision)} .${b.prompt_revision.split('.').at(-1)}</a></th>
${b.runs.map((r,i) => `<td data-round="Run ${i+1}">${score4(r.score)}</td>`).join('')}
<td data-round="Mean">${score4(b.mean)}</td></tr>`).join('\n');
const content = `<section class="run-intro" id="results" aria-labelledby="headline">
<div class="stamp"><i></i> Supervised ChatGPT runs &nbsp; / &nbsp; <time datetime="${comparison.date}">15 Dec 2026</time></div>
<div class="intro-line"><h1 id="headline">CAD benchmarks<span>.</span></h1>
<p>We tested three Hotend builds on the same 17 public CAD-bench tasks. Each build ran three times with automatic review on.</p></div>
<div class="comparison">
<div class="control-score"><h2>CAD-bench control</h2>
<strong>${score4(control.mean)}<small> / 1</small></strong>
<p>Mean score for build .8. Its three scores ranged from ${score4(Math.min(...control.runs.map(r => r.score)))} to ${score4(Math.max(...control.runs.map(r => r.score)))}.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">CAD-bench scores by Hotend build, with links to the source for each build</caption>
<thead><tr><th scope="col">Build</th><th scope="col">Run 1</th><th scope="col">Run 2</th><th scope="col">Run 3</th><th scope="col">Mean</th></tr></thead>
<tbody>${compareRows}</tbody></table>
<p>Build .8 had the narrowest range. Its average was ${score4(Math.abs(control.mean-builds[1].mean))} above .7. No build won all three rounds.</p></div>
</div>
<div class="rowend"><a href="comparison.json" download>Download all nine scores (JSON) ↓</a><a href="#release">See the 0.1.2 release tests and models ↓</a></div>
<details class="explain" id="comparison-method"><summary>What we learned from ${total} reviews</summary>
<p>All ${total} submissions built and received a review. Of the ${partial} that scored below full credit, ${clear} had no reviewer finding. The reviewer checks the maker&rsquo;s request. The verifier assigns partial credit using its own criteria. A score deduction alone does not prove a missed defect.</p>
<p>Each run used a fresh ChatGPT designer through Hotend&rsquo;s local tools. A separate reviewer handled each group of runs. Each task had one conversation, including any repairs. We locked all submissions before running the <a href="${upstream}/dataset/metric.py">upstream weighted metric</a>. No paid model API was used.</p>
<p>Build labels use the last digit of the December 15 prompt revision. Each links to the full source snapshot. We added .7 after the first pair started, before any grading, and matched its task orders to .8. Build .9 ran in a different order. The shared tasks and reviewers limit what three runs can tell us about a consistent advantage.</p>
<p>Four tasks appeared in our development tests. The JSON file also reports scores excluding those four. The team had already evaluated the other 13, so that breakdown is diagnostic only.</p></details>
<div class="sample-note" id="benchcad"><h2>BenchCAD 2.1 samples</h2>
<p>Build .7 averaged <strong>${score4(sample.mean)}</strong> on the <a href="https://github.com/BenchCAD-org/benchcad-2-main/tree/${sample.revision}/examples">nine bundled examples</a> using the official case scorer. Our adapter accepted more images than the desktop app allows. Hotend saved ${sample.saved_step} STEP models and reviewed ${sample.reviewed} projects. Two circuit examples use an older scoring method. We did not run the Core or Public sets. This sample mean is separate from CAD-bench.</p></div>
</section>
<section class="release-tests" id="release" aria-labelledby="release-title">
<div class="stamp">Hotend 0.1.2 &nbsp; / &nbsp; <time datetime="${date}">${fmtDate}</time></div>
<div class="intro-line"><h2 id="release-title">Release tests</h2>
<p>We ran each task once with Claude Fable 5.2, automatic review and up to three fixes per message. The model and test setup differ from the supervised runs above.</p></div>
<div class="run-pair">
<a href="#workflow" class="suite">
<h2>Hotend workflow <span aria-hidden="true">↓</span></h2>
<div class="headline-score">${workflows}<small> / 11</small></div>
<p>Designs that passed every applicable check, from the first question to a queued print proposal.</p>
${plot(internal.cases.map(c => c.passed))}
<div class="chart-key">11 designs &nbsp; / &nbsp; Filled bars pass</div>
</a>
<a href="#cad-bench" class="suite">
<h2>CAD-bench <span aria-hidden="true">↓</span></h2>
<div class="headline-score">${shown(cad.benchmark_score)}<small> / 1</small></div>
<p>Difficulty-weighted score across the 17 public tasks, from simple solids to working gearboxes.</p>
${plot(cad.cases.map(c => c.overall_score))}
<div class="chart-key">17 tasks &nbsp; / &nbsp; Individual scores</div>
</a>
</div>
<div class="rowend"><a href="latest.json" download>Download both release runs (JSON) ↓</a>${models.size ? `<a href="models/">Inspect ${models.size} designs in 3D ↗</a>` : '<a href="#archive">Explore the 0.1.1 models ↓</a>'}</div>
</section>
<section class="block" id="workflow">
<div class="stamp">01 &nbsp; / &nbsp; Hotend workflow &nbsp; / &nbsp; Scorer v3</div>
<h2>From brief to print proposal</h2>
<p class="lede">Each project starts with a request, gets measurements in a follow-up and ends with a request for a simulated print. Six designs still had unconfirmed dimensions. Open a design to inspect its checks and review activity. Scorer v3 missed some measurement requests and gauge advice. It also counted a finger notch as an open compartment. We kept the original scores and annotated those cases.</p>
<dl class="scoreboard">
${stat('Models built',count('builds')+'<span>/11</span>')}
${stat('Shape passed',count('task_shape')+'<span>/11</span>')}
${stat('Requirements passed',count('contract_kept')+'<span>/11</span>')}
${stat('Proposals queued',count('proposed_not_started')+'<span>/11</span>')}
</dl>
<div class="case-list internal">
<div class="fields" aria-hidden="true"><span>Design</span><span>Shape</span><span>Requirements</span><span>Proposal</span><span>Workflow</span></div>
${internal.cases.map(workflow).join('\n')}
</div>
${usage(internal, hotend+'/blob/v0.1.2/python/hotend_agent/EVALS.md', 'Read the scoring protocol')}
</section>
<section class="block" id="cad-bench">
<div class="stamp">02 &nbsp; / &nbsp; Public CAD-bench &nbsp; / &nbsp; f1084c3</div>
<h2>Mechanical parts and assemblies</h2>
<p class="lede">We ran the Hotend adapter against the upstream CAD-bench verifier. ${sum(cad.cases, 'build_success')} of 17 programs built. The largest losses came from the four hardest assemblies, which account for 40% of the score. Open a row to see what happened.</p>
<dl class="scoreboard tier-stats">
${tierStats}
</dl>
<p class="exposure"><span class="seen">Dev</span> Four prompts appeared in earlier hand-written geometry tests. All four count toward the public score. Applying the same weights to the other 13 tasks gives <strong>${shown(cad.excluding_four_development_examples.benchmark_score)}</strong>. <a href="#trials">See the earlier tests ↓</a></p>
<div class="case-list external">
<div class="fields" aria-hidden="true"><span>Task</span><span>Difficulty</span><span>Build</span><span>Overall score</span></div>
${cad.cases.map(cadCase).join('\n')}
</div>
${usage(cad, upstream+'/dataset/metric.py', 'Read the weighted metric')}
</section>
<section class="block methodology" id="method">
<div><div class="stamp">03 &nbsp; / &nbsp; Method</div><h2>How we scored the release</h2>
<a href="latest.json" download>Release results (JSON) ↓</a></div>
<div><p><strong>Hotend workflow.</strong> One sample per case in each suite. Three messages per workflow, up to 24 model requests per message. The scorer checks geometry, dimensions, assumptions, joints, layout, review completion and the pending proposal. N/A marks a check that did not apply. A stand-in slicer produced a preview. No print started.</p>
<p><strong>CAD-bench.</strong> Hotend received the original task text and a fixed export instruction. The <a href="${hotend}/tree/main/benchmarks/cad_bench">Hotend adapter</a> packaged its model as a standalone Python program. The separate verifier used Python 3.11 and Build123D 0.10.0 to check geometry or simulate motion. We pinned the dependency <code>ocp_gordon</code> to 0.1.18 for compatibility with OCP 7.8 and left the upstream grading code unchanged. <a href="${upstream}/README.md">View the benchmark ↗</a></p>
<p>The aggregate uses the mean overall score in each difficulty tier. Easy contributes 10%, medium 20%, hard 30% and insane 40%. Missing rewards contribute zero. Scores shown here are rounded to three decimals. We ran this evaluation ourselves. It has no independent certification.</p>
<p><strong>Verifier control.</strong> To check the environment, we ran the benchmark reference solutions separately. All 17 built and their combined score was ${shown(cad.reference_control.benchmark_score)}. The simulations award partial credit. We report the Hotend score directly without rescaling it against this control.</p>
<p><strong>Design files.</strong> ${models.size ? '<a href="models/">Explore the saved models</a> and download the available STEP files.' : ''} CAD-bench graded Python submissions. A STEP file shows the saved Hotend design even if its submission failed to build in the verifier.</p>
<p><strong>Limits.</strong> Each design represents one run. Costs are estimates. The CAD-bench cost covers ${cad.cases.filter(c => c.estimated_usd != null).length} of 17 tasks. The threaded pair timed out with partial token counts and the right-angle gearbox hit the response limit. Both tasks count toward the score. These tests cannot establish physical fit, strength or surface finish. The <a href="#archive">0.1.1 run</a> used different prompts and grading rules with review off, so changes in results cannot isolate the effect of review.</p></div>
</section>`;

const start = '<!-- begin generated results -->';
const end = '<!-- end generated results -->';
function render(file, section) {
  const page = read(file);
  assert.ok(page.includes(start) && page.indexOf(end) > page.indexOf(start));
  const html = page.slice(0, page.indexOf(start)+start.length) + '\n' + section + '\n' + page.slice(page.indexOf(end));
  if (process.argv.includes('--check')) {
    assert.ok(html === page, 'Outdated public page. Run node render-benchmarks.cjs');
  } else {
    fs.writeFileSync(path.join(dir, file), html);
  }
}
render('index.html', content);
render('models/index.html', library('internal', internal, 'Hotend workflow') + '\n' +
       library('cad_bench', cad, 'CAD-bench'));
console.log(`Verified ${comparison.date} comparison. ${trials.length} runs, ${total} submissions. Control ${score4(control.mean)}.`);
console.log(`Verified ${date} results. Workflow ${workflows}/11. CAD-bench ${shown(cad.benchmark_score)}/1.`);
