// Build the public report from the sanitized result file. There are no browser
// scripts on this page, so the page and download must always ship together.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {createHash} = require('node:crypto');
const path = require('node:path');
const {execFileSync} = require('node:child_process');
const {renderCadHistory} = require('./cad-history.cjs');
const {renderManufacturingDec19} = require('./manufacturing-dec19.cjs');
const {renderWorkflowsDec19} = require('./workflows-dec19.cjs');
const {renderVerification,renderExperiments} = require('./verification-dec19.cjs');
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
function verifyWeightedScore(r) {
  assert.deepEqual(Object.keys(r.tiers).sort(),Object.keys(weights).sort());
  assert.ok(Object.values(r.tiers).every(numeric));
  const score = Object.entries(weights).reduce((s,[tier,w]) => s+w*r.tiers[tier]/10,0);
  assert.ok(numeric(r.score) && Math.abs(r.score-score)<1e-12);
}

// The December 17 pairs and December 15 comparison are separate experiments.
// Keep the newer aggregate file free of prompts, files and task-level results.
const pairedFile = 'cad-bench-2026-12-17.json';
const paired = JSON.parse(read(pairedFile));
const [baseline, candidate] = paired.builds;
const allRuns = paired.builds.flatMap(b => b.runs);
const attempts = sum(candidate.runs, 'submitted');
const delta = candidate.mean - baseline.mean;
const concentration = Math.round(100 * paired.largest_task_contribution / delta);
const {earlier_fresh_runs: earlier, local_checks: local} = paired;
const commitLink = sha => `<a href="${hotend}/commit/${sha}">${sha.slice(0,7)}</a>`;
const shaRE = /^[a-f0-9]{40}$/;
assert.equal(pairedFile, `cad-bench-${paired.date}.json`);
assert.equal(paired.revision, study.revision);
assert.equal(paired.metric, study.metric);
assert.equal(paired.automatic_review, true);
assert.equal(paired.official_submission, false);
assert.deepEqual(paired.builds.map(b => b.role), ['Control','Candidate']);
assert.notEqual(baseline.commit, candidate.commit);
for (const b of paired.builds) {
  assert.match(b.commit,shaRE);
  assert.deepEqual(b.runs.map(r => r.round), ['A','B']);
  for (const r of b.runs) {
    verifyWeightedScore(r);
    for (const key of ['submitted','built','reviewed']) assert.equal(r[key],study.tasks);
    for (const n of [r.full_credit,r.first_cad,r.first_all_checks,r.revision_requests])
      assert.ok(Number.isInteger(n) && n>=0 && n<=r.submitted);
    assert.ok(r.first_all_checks<=r.first_cad);
  }
  assert.ok(Math.abs(b.mean-mean(b.runs.map(r=>r.score)))<1e-12);
}
assert.equal(sum(baseline.runs,'full_credit'),sum(candidate.runs,'full_credit'));
assert.equal(sum(allRuns,'revision_requests'),1);
assert.ok(delta>0 && concentration===72);
for (const sha of [earlier.tree,earlier.commit,local.commit]) assert.match(sha,shaRE);
assert.equal(earlier.commit,local.commit);
assert.equal(earlier.scores.length,2);
assert.ok([...earlier.scores,earlier.single_score].every(numeric));
assert.equal(local.benchcad.core_score,null);
for (const [n,total] of [[local.cadgenbench.valid_step,local.cadgenbench.total],
                         [local.internal.passed,local.internal.total]]) {
  assert.ok(Number.isInteger(n) && n>=0 && Number.isInteger(total) && n<=total);
}
const pairRows = paired.builds.map(b => `<tr>
<th scope="row"><a href="${hotend}/commit/${b.commit}">${b.role} <span>${b.commit.slice(0,7)}</span></a></th>
<td data-round="First pass">${sum(b.runs,'first_cad')}/${attempts}</td>
${b.runs.map(r=>`<td data-round="Run ${r.round}">${score4(r.score)}</td>`).join('')}
<td data-round="Mean">${score4(b.mean)}</td></tr>`).join('\n');
// Review was off for all three December 18 runs. Compare only within this group.
const bridgeFile = 'cad-bench-2026-12-18.json';
const bridge = JSON.parse(read(bridgeFile));
const {previous, current, local_checks: exportsChecked} = bridge;
const bridgeRuns = [...previous, current];
assert.equal(bridgeFile, `cad-bench-${bridge.date}.json`);
assert.equal(bridge.benchmark, 'CAD-bench');
assert.equal(bridge.revision, study.revision);
assert.equal(bridge.metric, study.metric);
assert.equal(bridge.tasks, study.tasks);
assert.equal(bridge.development_snapshot, true);
assert.equal(bridge.official_submission, false);
assert.equal(bridge.automatic_review, false);
assert.deepEqual(bridgeRuns.map(r => r.prompt_revision), ['2026-12-18.2','2026-12-18.2','2026-12-18.3']);
assert.equal(previous[0].source_sha256, previous[1].source_sha256);
assert.notEqual(previous[0].source_sha256, current.source_sha256);
assert.ok(Math.abs(bridge.previous_mean-mean(previous.map(r => r.score))) < 1e-12);
assert.equal(bridge.recurring_zero, 1);
for (const r of bridgeRuns) {
  verifyWeightedScore(r);
  assert.match(r.source_sha256, /^[a-f0-9]{64}$/);
  assert.equal(r.built, bridge.tasks);
  assert.equal(r.full_credit, 9);
  assert.equal(r.zero, bridge.recurring_zero);
}
assert.equal(exportsChecked.valid_step, bridge.tasks);
assert.equal(exportsChecked.minimum_wall_flags, 2);
const bridgeRows = bridgeRuns.map((r,i) => `<tr>
<th scope="row">${['Prompt .2 A','Prompt .2 B','Prompt .3'][i]}</th>
<td data-round="Built">${r.built}/${bridge.tasks}</td><td data-round="Full credit">${r.full_credit}</td>
<td data-round="Zero">${r.zero}</td><td data-round="Score">${score4(r.score)}</td></tr>`).join('\n');
// December 19. The fresh CAD-bench comparison predates the local runtime
// changes. Keep its scores separate from scripted release checks and replays.
const freshFile = 'cad-bench-2026-12-19.json';
const engineeringFile = 'engineering-2026-12-19.json';
const fresh = JSON.parse(read(freshFile));
const engineering = JSON.parse(read(engineeringFile));
const {control: original, development, comparison: change, diagnostics} = fresh;
const {recording_A_under_load: loaded, recording_A_reduced_concurrency: lighter,
  recording_B: second, cadgenbench: gen} = diagnostics;
assert.equal(freshFile, `cad-bench-${fresh.date}.json`);
assert.equal(engineering.date, fresh.date);
assert.equal(fresh.benchmark, 'CAD-bench');
assert.equal(fresh.revision, study.revision);
assert.equal(fresh.metric, study.metric);
assert.equal(fresh.tasks, study.tasks);
assert.equal(fresh.development_snapshot, true);
assert.equal(fresh.official_submission, false);
assert.equal(fresh.automatic_review, false);
assert.equal(fresh.prompt_revision, current.prompt_revision);
assert.notEqual(original.source_sha256, development.source_sha256);
for (const run of [original, development]) {
  verifyWeightedScore(run);
  assert.match(run.source_sha256, /^[a-f0-9]{64}$/);
  assert.equal(run.submissions, fresh.tasks);
  assert.equal(run.built, fresh.tasks);
  assert.equal(run.full_credit, 9);
  assert.equal(run.timeout_cases, 0);
}
assert.deepEqual([original.minimum_wall_flags,development.minimum_wall_flags], [3,2]);
assert.deepEqual([original.design_requests,development.design_requests],[88,90]);
assert.deepEqual([change.higher_1e6,change.lower_1e6,change.equal_1e6],[3,2,12]);
assert.ok(development.tiers.insane < original.tiers.insane);
assert.ok(['easy','medium','hard'].every(k => development.tiers[k] >= original.tiers[k]));
assert.ok(change.change < 0 && Math.abs(development.score-original.score-change.change) < 1e-12);
assert.equal(change.higher_1e6 + change.lower_1e6 + change.equal_1e6, fresh.tasks);
assert.equal(diagnostics.cross_replay_cases, 2 * (fresh.tasks-change.equal_1e6));
assert.equal(diagnostics.cross_replay_matches, diagnostics.cross_replay_cases);
for (const run of [loaded, lighter, second]) verifyWeightedScore(run);
near(lighter.score, previous[0].score, 'First archived run');
near(second.score, previous[1].score, 'Second archived run');
assert.deepEqual([loaded.built,lighter.built,second.built], [15,17,17]);
assert.deepEqual([gen.valid,gen.previous_valid,gen.previous_including_retry,gen.total], [71,76,77,81]);

assert.equal(gen.import_timeouts,7);
assert.deepEqual([diagnostics.internal.passed,diagnostics.internal.done],[2,11]);
assert.deepEqual([diagnostics.multi_turn.passing,diagnostics.multi_turn.complete],[7,8]);
const {step_imports: imports, checks: offline, functional, review_pilot: review} = engineering;
assert.equal(imports.runs.length, 2);
for (const run of imports.runs) {
  for (const [side, expected] of [['before', [true, false]], ['updated', [true, true]]]) {
    assert.deepEqual(run[side].map(f => f.imported), expected);
    for (const f of run[side]) {
      assert.ok(Number.isFinite(f.seconds) && f.seconds > 0);
      assert.equal(f.timeout, !f.imported);
    }
  }
  assert.ok(run.updated[1].seconds > 120);
}
const countImports = side => imports.runs.flatMap(r => r[side]).filter(f => f.imported).length;
const profile = functional.profile_check;
const verified = sum(Object.values(profile),'correct_decisions');
const openChecks = sum(Object.values(profile),'abstentions');
for (const checker of [profile, functional.hotend_check]) {
  assert.deepEqual([checker.development.total_decisions,checker.heldout.total_decisions],[32,28]);
  for (const split of Object.values(checker)) {
    assert.deepEqual([split.false_passes,split.false_failures,split.errors],[0,0,0]);
    assert.equal(split.correct_decisions+split.abstentions,split.total_decisions);
  }
}
assert.deepEqual([verified,openChecks],[23,37]);
assert.deepEqual(offline,{product:[39,39],original_step:[4,4],edited_step:[4,4],
  incorrect_patterns_rejected:[4,4],camera_fit:[7,7],plates_sliced:[9,9]});
assert.equal(engineering.slicer.name,'Bambu Studio');
assert.equal(engineering.slicer.version,'02.09.01.70');
assert.deepEqual(review.before,review.updated);
const policies = ['off','always','selective'];
assert.deepEqual(policies.map(mode => review.updated[mode].cases),[9,9,9]);
assert.deepEqual(policies.map(mode => review.updated[mode].pass),[4,6,7]);
assert.deepEqual(policies.map(mode => review.updated[mode].property_regressed),[0,1,0]);
assert.deepEqual(policies.map(mode => review.updated[mode].review_requests),[0,14,6]);
const pilotRows = policies.map((mode, i) => {
  const run = review.updated[mode];
  return `<tr><th scope="row">${['Off','Always on','Selective'][i]}</th>
<td data-round="Reviews">${run.review_requests}</td><td data-round="Regressed">${run.property_regressed}</td>
<td data-round="Passed">${run.pass}/${run.cases}</td></tr>`;
}).join('\n');
const freshRows = [original,development].map((run,i) => `<tr>
<th scope="row">${['0.1.5 source','Development'][i]}</th>
<td data-round="Built">${run.built}/${fresh.tasks}</td><td data-round="Full credit">${run.full_credit}</td>
<td data-round="Requests">${run.design_requests}</td><td data-round="Score">${score4(run.score)}</td></tr>`).join('\n');

const content = `<section class="run-intro" id="results" aria-labelledby="headline">
<div class="stamp"><i></i> Development comparison &nbsp; / &nbsp; <time datetime="${fresh.date}">19 Dec 2026</time></div>
<div class="intro-line"><h1 id="headline">CAD benchmarks<span>.</span></h1>
<p>We ran all ${fresh.tasks} public CAD-bench tasks once on each of two builds with review off. Both runs predate the <a href="/#release">0.1.6 installer</a>. We haven&rsquo;t scored that release on CAD-bench.</p></div>
<nav class="report-nav" aria-label="Benchmark sections">
<a href="#engineering">Engineering</a><a href="#verification">Verification</a><a href="#workflow-replays">Workflows</a><a href="#manufacturing-dec19">Slicing</a><a href="#cad-history">Run history</a><a href="#experiments">Other studies</a><a href="#data">Downloads ↓</a>
</nav>
<div class="comparison">
<div class="control-score"><h2>Development build</h2>
<strong>${score4(development.score)}<small> / 1</small></strong>
<p>This run scored ${score4(-change.change)} below the 0.1.5 control. One run per build is too little evidence to establish a trend.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">Fresh CAD-bench runs, including designer requests and difficulty-weighted score</caption>
<thead><tr><th scope="col">Build</th><th scope="col">Built</th><th scope="col">Full credit</th><th scope="col">Requests</th><th scope="col">Score</th></tr></thead>
<tbody>${freshRows}</tbody></table>
<p>Of the ${fresh.tasks} task scores, ${change.higher_1e6} rose, ${change.lower_1e6} fell and ${change.equal_1e6} tied. Only the hardest tier lost ground. It accounts for 40% of the total and fell from ${score4(original.tiers.insane)} to ${score4(development.tiers.insane)}.</p></div>
</div>
<div class="rowend"><a href="${freshFile}" download>Download the comparison (JSON) ↓</a><a href="#engineering">See the 0.1.6 development checks ↓</a></div>
<details class="explain" id="fresh-method"><summary>How we scored the builds and checked the difference</summary>
<p>We rebuilt the 0.1.5 source for the control. The development build added engineering checks before the later changes to time limits and editing. Three designers used Hotend&rsquo;s local tools with the same task assignments and prompt revision <code>${fresh.prompt_revision}</code>. We could not verify the exact model version.</p>
<p>The designers received no grader feedback before we sealed the submissions. The team had seen these tasks before, and the coordinator knew the development score before running the control. These local results carry no official ranking.</p>
<p>The <a href="${upstream}/dataset/metric.py">upstream metric</a> scores Python programs and weights the four difficulty averages by 10%, 20%, 30% and 40%, from easiest to hardest. Separately, Hotend flagged thin walls in ${original.minimum_wall_flags} control models and ${development.minimum_wall_flags} development models.</p>
<p>For each task whose score changed, we replayed each build&rsquo;s answers on the other. All ${diagnostics.cross_replay_matches} replays reproduced the program from the original answers. The scores tracked the generated solutions. Changes in tool feedback could still influence future answers.</p>
<p>In a separate replay under heavy load, the development build produced ${loaded.built}/${fresh.tasks} programs and scored ${score4(loaded.score)}. With fewer simultaneous jobs, it reproduced all ${lighter.built} archived programs and scored ${score4(lighter.score)}. Neither replay counts toward the fresh scores above.</p></details>
</section>
<section class="run-intro history" id="engineering" aria-labelledby="engineering-title">
<div class="stamp">0.1.6 development checks &nbsp; / &nbsp; <time datetime="${engineering.date}">19 Dec 2026</time></div>
<h2 id="engineering-title">What changed for slow imports?</h2>
<p class="lede">We gave Hotend two STEP files that had timed out. Each build tried each file twice with only 30% of one CPU and 6 GiB of memory. The previous two-minute limit stopped the larger file both times.</p>
<dl class="scoreboard">
${stat('STEP imports before',countImports('before')+'<span>/4</span>')}
${stat('STEP imports after',countImports('updated')+'<span>/4</span>')}
${stat('Product checks passed',offline.product[0]+'<span>/39</span>')}
${stat('Plates sliced',offline.plates_sliced[0]+'<span>/9</span>')}
</dl>
<p class="lede">With the longer time limit, the larger file finished in ${imports.runs.map(r=>r.updated[1].seconds).join(' and ')} seconds. This small test shows that both imports could finish. It cannot establish a speed gain or predict success on other files.</p>
<div class="comparison">
<div class="control-score"><h3>Functional checks resolved</h3>
<strong>${verified}<small> / ${verified+openChecks}</small></strong>
<p>On 30 working assemblies and 30 faulty ones, Hotend made ${verified} correct decisions and left ${openChecks} unresolved. We saw no false passes or false failures.</p></div>
<div class="rounds"><h3>Does automatic review help?</h3><table class="run-matrix">
<caption class="sr">Review requests, designs losing a working property and final passes on the same nine scripted trials</caption>
<thead><tr><th scope="col">Review policy</th><th scope="col">Reviews</th><th scope="col">Regressed</th><th scope="col">Passed</th></tr></thead>
<tbody>${pilotRows}</tbody></table>
<p>Selective review did best on these nine scripted designs. Always-on review lost a working property in one case. Every outcome matched the previous run. Review remains optional.</p></div>
</div>
<div class="rowend"><a href="${engineeringFile}" download>Download the engineering checks (JSON) ↓</a><a href="#verification">Engineering decisions ↓</a></div>
<details class="explain"><summary>What these local checks can tell us</summary>
<p>We ran the import tests in isolated containers with the same geometry worker. We ran the two builds in sequence, then together. These tests and the review pilot preceded a final cancellation fix. No live model or physical printer took part.</p>
<p>The product checks covered modeling, edits, motion and fit. Four original STEP files and four edited files matched their references. All four deliberately wrong edits were rejected. Bambu Studio ${engineering.slicer.version} generated layers and positive estimates of material and time for all nine plates. Physical fit, strength and print success remain untested.</p>
<p>Coverage stayed the same. The profile checker correctly resolved ${profile.development.correct_decisions}/${profile.development.total_decisions} decisions on the development split and ${profile.heldout.correct_decisions}/${profile.heldout.total_decisions} on a previously used held-out split. All remaining decisions lacked enough evidence.</p>
<p>We replayed the same initial designs and scripted responses for each policy. Hotend built real solids and we compared the exported STEP geometry. The review column counts reviewer requests. With only nine scripts, this result cannot predict how a live model will perform.</p></details>
</section>
${renderVerification()}
${renderWorkflowsDec19()}
${renderManufacturingDec19()}
${renderCadHistory()}
${renderExperiments()}
<section class="run-intro history" id="december-18" aria-labelledby="december-18-title">
<div class="stamp">Earlier development snapshot &nbsp; / &nbsp; <time datetime="${bridge.date}">18 Dec 2026</time></div>
<h2 id="december-18-title">Three runs with review off</h2>
<p class="lede">We used the same ${bridge.tasks} public CAD-bench tasks in all three runs. These builds predate the 0.1.5 installer.</p>
<div class="comparison">
<div class="control-score"><h3>December 18 run .3</h3>
<strong>${score4(current.score)}<small> / 1</small></strong>
<p>The previous two runs averaged ${score4(bridge.previous_mean)}. One new run is too little evidence to tell whether the change will hold.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">CAD-bench results for three development runs with automatic review off</caption>
<thead><tr><th scope="col">Run</th><th scope="col">Built</th><th scope="col">Full credit</th><th scope="col">Zero</th><th scope="col">Score</th></tr></thead>
<tbody>${bridgeRows}</tbody></table>
<p>The same task scored zero in all three runs. In run .3, all ${exportsChecked.valid_step} saved STEP files reopened with valid geometry. Hotend separately flagged ${exportsChecked.minimum_wall_flags} models for walls below the minimum thickness.</p></div>
</div>
<div class="rowend"><a href="${bridgeFile}" download>Download the scores (JSON) ↓</a><a href="#december-17">Earlier runs with review on ↓</a></div>
<details class="explain" id="bridge-method"><summary>How we ran and scored the tests</summary>
<p>Three design agents used Hotend&rsquo;s local product bridge. The third run used prompt revision <code>${current.prompt_revision}</code>. Both earlier runs used <code>${previous[0].prompt_revision}</code>. We used the same tasks and grading scripts each time and sealed each set of submissions before grading.</p>
<p>CAD-bench graded the exported Python programs. Its <a href="${upstream}/dataset/metric.py">weighted score</a> combines the four difficulty averages with weights of 10%, 20%, 30% and 40%, from easiest to hardest. Hotend checked the STEP files and wall thickness separately.</p>
<p>We had seen these public tasks before. This local test carries no official ranking. It cannot establish physical fit or print quality.</p></details>
</section>
<section class="run-intro history" id="december-17" aria-labelledby="paired-title">
<div class="stamp">Supervised ChatGPT runs &nbsp; / &nbsp; <time datetime="${paired.date}">17 Dec 2026</time></div>
<h2 id="paired-title">Paired runs with automatic review</h2>
<p class="lede">We tested two development builds twice on the same ${study.tasks} tasks with automatic review. The 0.1.4 installer includes later changes.</p>
<div class="comparison">
<div class="control-score"><h3>CAD-bench candidate</h3>
<strong>${score4(candidate.mean)}<small> / 1</small></strong>
<p>The two-run average was ${score4(delta)} higher than the control. One task accounted for ${concentration}% of that gain.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">First CAD passes and final weighted CAD-bench scores for both pairs. Build links open the tested source.</caption>
<thead><tr><th scope="col">Build</th><th scope="col">First pass</th><th scope="col">Run A</th><th scope="col">Run B</th><th scope="col">Mean</th></tr></thead>
<tbody>${pairRows}</tbody></table>
<p>&ldquo;First pass&rdquo; counts models that cleared Hotend&rsquo;s CAD checks on the first try. For each build, all ${attempts} programs ran and ${sum(candidate.runs,'full_credit')} earned full credit.</p></div>
</div>
<div class="rowend"><a href="${pairedFile}" download>Download the paired scores (JSON) ↓</a><a href="#history">Compare earlier runs ↓</a></div>
<details class="explain" id="paired-method"><summary>How we scored ${sum(allRuns,'submitted')} submissions</summary>
<p>Each run used two ChatGPT design agents and a separate reviewer through Hotend&rsquo;s local tools. We matched task order within each pair, then changed task order and reversed which build ran first in pair B. We locked all submissions before grading. We corrected one truncated response during transfer and kept that attempt in the results.</p>
<p>The <a href="${upstream}/dataset/metric.py">CAD-bench metric</a> weights the average score for each difficulty group by 10%, 20%, 30% and 40%, from easiest to hardest. The table shows the two final scores and their mean. The candidate led by ${score4(candidate.runs[0].score-baseline.runs[0].score)} in A and ${score4(candidate.runs[1].score-baseline.runs[1].score)} in B.</p>
<p>A saved model can pass the CAD checks even when it fails a printer check. Requiring the printer checks too gives ${sum(baseline.runs,'first_all_checks')}/${attempts} for the control and ${sum(candidate.runs,'first_all_checks')}/${attempts} for the candidate. All ${sum(allRuns,'reviewed')} submissions received a review. The reviewer requested one correction.</p>
<p>The team had seen the public suite before. Four tasks had appeared in development tests. These local runs repeat the same tasks, so the difference may change on another run. They do not measure physical print quality. The 0.1.4 release has no separate CAD-bench score.</p></details>
</section>
${require("./render-placement.cjs")(read)}
<section class="run-intro history" id="history" aria-labelledby="history-title">
<div class="stamp">Previous experiments</div>
<h2 id="history-title">Earlier CAD-bench runs</h2>
<p class="lede">A separate pair of runs on source tree <code>${earlier.tree.slice(0,7)}</code> averaged <strong>${score4(mean(earlier.scores))}</strong> (${earlier.scores.map(score4).join(' and ')}). Build ${commitLink(earlier.commit)} scored ${score4(earlier.single_score)} in a single run. We keep these results separate because the builds changed.</p>
<div id="december-15"><div class="stamp"><time datetime="${comparison.date}">15 Dec 2026</time> &nbsp; / &nbsp; Three builds, three runs each</div>
<div class="comparison">
<div class="control-score"><h3>December 15 control</h3>
<strong>${score4(control.mean)}<small> / 1</small></strong>
<p>Build .8 scored between ${score4(Math.min(...control.runs.map(r => r.score)))} and ${score4(Math.max(...control.runs.map(r => r.score)))}.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">CAD-bench scores by Hotend build, with links to the source for each build</caption>
<thead><tr><th scope="col">Build</th><th scope="col">Run 1</th><th scope="col">Run 2</th><th scope="col">Run 3</th><th scope="col">Mean</th></tr></thead>
<tbody>${compareRows}</tbody></table>
<p>Build .8 had the narrowest range. Its average was ${score4(Math.abs(control.mean-builds[1].mean))} above .7. No build won all three rounds.</p></div>
</div>
<div class="rowend"><a href="comparison.json" download>Download the nine earlier scores (JSON) ↓</a><a href="#release">See the 0.1.2 release tests and models ↓</a></div>
<details class="explain" id="comparison-method"><summary>What we learned from ${total} reviews</summary>
<p>All ${total} submissions built and received a review. Of the ${partial} that scored below full credit, ${clear} had no reviewer finding. The reviewer checks the maker&rsquo;s request. The verifier assigns partial credit using its own criteria. A score deduction alone does not prove a missed defect.</p>
<p>Each run used a fresh ChatGPT designer through Hotend&rsquo;s local tools. A separate reviewer handled each group of runs. Each task had one conversation, including any repairs. We locked all submissions before running the <a href="${upstream}/dataset/metric.py">upstream weighted metric</a>. No paid model API was used.</p>
<p>Build labels use the last digit of the December 15 prompt revision. Each links to the full source snapshot. We added .7 after the first pair started, before any grading, and matched its task orders to .8. Build .9 ran in a different order. The shared tasks and reviewers limit what three runs can tell us about a consistent advantage.</p>
<p>Four tasks appeared in our development tests. The JSON file also reports scores excluding those four. The team had already evaluated the other 13, so that breakdown is diagnostic only.</p></details>
</div>
</section>
<section class="run-intro diagnostics" id="benchcad" aria-labelledby="diagnostics-title">
<div class="stamp">Separate evaluations</div>
<h2 id="diagnostics-title">Beyond CAD-bench</h2>
<div class="sample-note"><h3>CADGenBench</h3>
<p>Before the runtime update, the December 19 development build produced <strong>${gen.valid}/${gen.total} valid STEP files</strong> in a <a href="https://huggingface.co/datasets/HuggingAI4Engineering/cadgenbench-data">CADGenBench</a> replay. ${gen.import_timeouts} imports timed out before the first design request. The December 18 run produced ${gen.previous_valid}/${gen.total} valid files on the first attempt and ${gen.previous_including_retry}/${gen.total} STEP files after a retry. This checks file integrity only. The full suite has yet to run with the new time limits.</p></div>
<div class="sample-note"><h3>Hotend workflows</h3>
<p>On December 19, <strong>${diagnostics.internal.passed}/${diagnostics.internal.done} briefs</strong> passed every required check on both builds with recorded conversations and a simulated slicer. In a separate test, ${diagnostics.multi_turn.passing}/${diagnostics.multi_turn.complete} multi-turn workflows passed. Both tests preceded the 0.1.6 editing changes.</p></div>
<div class="sample-note"><h3>BenchCAD</h3>
<p>We ran all ${local.benchcad.public_cases_checked} <a href="https://huggingface.co/datasets/BenchCAD/benchcad-2.0-public">BenchCAD Public</a> cases locally to test the integration. Official scoring requires the separate Core set. We have no Core score.</p></div>
<div class="sample-note" id="benchcad-samples"><h3>BenchCAD 2.1 samples</h3>
<p>In the December 15 experiment, build .7 averaged <strong>${score4(sample.mean)}</strong> on the <a href="https://github.com/BenchCAD-org/benchcad-2-main/tree/${sample.revision}/examples">nine bundled examples</a>. The adapter accepted more images than the desktop app allows. Hotend saved ${sample.saved_step} STEP models and reviewed ${sample.reviewed} projects. Two circuit examples use an older scoring method.</p></div>
</section>
<section class="run-intro history" id="data" aria-labelledby="data-title">
<div class="stamp">Public data &nbsp; / &nbsp; 19 Dec 2026</div>
<h2 id="data-title">Download the results</h2>
<p class="lede">The ZIP contains 20 data files, a reading guide and SHA-256 checksums. It includes earlier reports, model indexes and placement records. Some runs appear in several comparisons. Count each run once.</p>
<div class="data-grid">
<a href="cad-bench-2026-12-19.json" download>CAD-bench comparison</a>
<a href="engineering-2026-12-19.json" download>Engineering checks</a>
<a href="verification-2026-12-19.json" download>Verification and release tests</a>
<a href="workflows-2026-12-19.json" download>Workflows and diagnostics</a>
<a href="manufacturing-2026-12-19.json" download>Placement and slicing</a>
<a href="cad-history-2026-12-19.json" download>CAD-bench run history</a>
<a href="experiments-2026-12-19.json" download>Review and API studies</a>
</div>
<div class="rowend"><a href="hotend-benchmarks-2026-12-19.zip" download>Download all public data (ZIP) ↓</a><a href="models/">Browse archived STEP files →</a></div>
<p class="bundle-note">Model files are separate downloads. We keep private conversations, reference solutions and restricted dataset results out of these reports.</p>
</section>
<section class="release-tests" id="release" aria-labelledby="release-title">
<div class="stamp">Hotend 0.1.2 &nbsp; / &nbsp; <time datetime="${date}">${fmtDate}</time></div>
<div class="intro-line"><h2 id="release-title">0.1.2 release tests</h2>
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
execFileSync('python3', [path.join(__dirname, 'benchmark_archive.py'),
  ...(process.argv.includes('--check') ? ['--check'] : [])], {stdio:'inherit'});
render('index.html', content);
render('models/index.html', library('internal', internal, 'Hotend workflow') + '\n' +
       library('cad_bench', cad, 'CAD-bench'));
console.log(`Verified ${fresh.date} comparison. CAD-bench ${score4(development.score)} vs ${score4(original.score)}. STEP imports ${countImports('before')} to ${countImports('updated')} of 4.`);
console.log(`Verified ${bridge.date} development run. CAD-bench ${score4(current.score)}, prior mean ${score4(bridge.previous_mean)}.`);
console.log(`Verified ${paired.date} paired CAD-bench. Control ${score4(baseline.mean)}, candidate ${score4(candidate.mean)}. ${sum(allRuns,"submitted")} submissions.`);
console.log(`Verified ${comparison.date} comparison. ${trials.length} runs, ${total} submissions. Control ${score4(control.mean)}.`);
console.log(`Verified ${date} results. Workflow ${workflows}/11. CAD-bench ${shown(cad.benchmark_score)}/1.`);
