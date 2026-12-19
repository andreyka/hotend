// A separate report keeps release checks distinct from development comparisons.
const assert = require('node:assert/strict');
const root = './public/benchmarks/';
const data = require(root + 'verification-2026-12-19.json');
const experiments = require(root + 'experiments-2026-12-19.json');
const engineering = require(root + 'engineering-2026-12-19.json');
const fresh = require(root + 'cad-bench-2026-12-19.json');
const history = require(root + 'cad-history-2026-12-19.json');
const sum = values => values.reduce((n,v) => n+v, 0);
const four = n => n.toFixed(4);
const tiers = ['easy','medium','hard','insane'];
function checkScore(r) {
  const scores = tiers.map(t=>r[t+'_score']);
  assert.ok(scores.every(n=>Number.isFinite(n) && n>=0 && n<=1));
  assert.ok(Math.abs(sum(scores.map((v,i)=>v*(i+1)/10))-r.benchmark_score)<1e-9);
}
function verify() {
  assert.equal(data.date, engineering.date);
  assert.equal(data.product.passed, sum(Object.values(data.product.groups)));
  assert.equal(data.product.passed, engineering.checks.product[0]);
  const g = data.geometry;
  assert.equal(g.camera.valid_passed+g.camera.faults_rejected, engineering.checks.camera_fit[0]);
  assert.equal(g.reference.step_matches, engineering.checks.original_step[0]+engineering.checks.edited_step[0]);
  assert.equal(g.slices.passed, engineering.checks.plates_sliced[0]);
  for (const id of ['hotend_check','profile_check']) {
    for (const [split,r] of Object.entries(data.functional[id])) {
      const {valid,faulty} = r.outcomes;
      for (const s of [valid,faulty]) assert.equal(sum(Object.values(s)), r.briefs);
      assert.equal(r.total_decisions, 2*r.briefs);
      assert.equal(valid.pass+faulty.fail, r.correct_decisions);
      assert.equal(valid.unverified+faulty.unverified, r.abstentions);
      assert.deepEqual([valid.fail,faulty.pass,valid.error+faulty.error],[r.false_failures,r.false_passes,r.errors]);
      for (const [key,v] of Object.entries(engineering.functional[id][split])) assert.equal(r[key],v);
    }
  }
  const earlier = data.review.earlier_attempt;
  assert.equal(earlier.completed+earlier.retries, earlier.planned);
  for (const [policy,r] of Object.entries(data.review.updated)) {
    assert.equal(r.pass, r.initial_pass+r.corrected-r.property_regressed);
    assert.ok(r.retained_change <= r.proposal && r.review_requests <= r.requests);
    for (const [key,v] of Object.entries(earlier.recovered[policy])) assert.equal(r[key],v);
    for (const [key,v] of Object.entries(engineering.review_pilot.updated[policy])) assert.equal(r[key],v);
  }
  const {runs,swapped_replies} = data.cad_replay;
  for (const run of Object.values(runs)) {
    checkScore(run);
    assert.equal(run.complete_traces, fresh.tasks);
    assert.ok(run.full<=run.built && run.built<=run.complete_traces);
  }
  for (const [run,d] of [[runs.development_A_heavy_load,'recording_A_under_load'],
    [runs.development_A_reduced_load,'recording_A_reduced_concurrency'],[runs.development_B,'recording_B']]) {
    assert.equal(run.benchmark_score,fresh.diagnostics[d].score);
    assert.equal(run.timeout_cases,fresh.diagnostics[d].timeout_cases);
  }
  assert.equal(sum(Object.values(swapped_replies).map(r=>r.same_portable)), fresh.diagnostics.cross_replay_matches);
  assert.deepEqual(data.deadlines.checks.map(r=>[r.wall_seconds,r.versions]),[[900,1],[1800,1],[7200,1],[1,0]]);
  const home = require('node:fs').readFileSync(require('node:path').join(__dirname,'public/index.html'),'utf8');
  assert.match(data.package.installer_sha256,/^[0-9a-f]{64}$/);
  if (home.includes('Hotend-Setup-'+data.package.version+'.exe')) assert.ok(home.includes(data.package.installer_sha256));
  for (const run of experiments.provider_runs.runs) {
    assert.match(run.model_label,/^[a-z0-9.-]+$/);
    assert.match(run.source,/^[0-9a-f]{40}$/);
    assert.equal(run.cad_bench.graded,fresh.tasks);
    assert.equal(run.cad_bench.revision,fresh.revision);
    assert.ok(run.cad_bench.full_credit <= run.cad_bench.built && run.cad_bench.built <= fresh.tasks);
    checkScore(run.cad_bench);
    for(const s of [run.briefs,run.workflows]) assert.ok(s.passed<=s.graded && s.graded<=s.planned);
  }
  const {enabled,disabled}=experiments.review_comparison;
  for (const side of [enabled, disabled]) {
    const r=side.cad_bench;
    assert.ok(Math.abs(sum(r.scores)/2-r.mean)<1e-12);
    for (const score of r.scores) assert.ok(history.bridge_runs.some(b=>b.score===score && b.automatic_review===(side===enabled)));
  }
  for (const b of experiments.earlier_fit_study.builds) {
    for (const r of [b.focused,b.variations]) assert.equal(r.correct+r.false_accepts+r.false_rejections, r.total);
  }
}

function renderVerification() {
  verify();
  const {source_015:old,updated:now}=data.user_checks;
  const g=data.geometry, p=data.package;
  const functionalRows = ['hotend_check','profile_check'].flatMap((id,i) =>
    ['development','heldout'].map(split=>{
      const r=data.functional[id][split];
      return `<tr><th scope="row">${i?'Profile':'Original'} · ${split==='heldout'?'Held out':'Development'}</th>
<td data-round="Accepted">${r.outcomes.valid.pass}/${r.briefs}</td><td data-round="Rejected">${r.outcomes.faulty.fail}/${r.briefs}</td>
<td data-round="Open">${r.abstentions}/${r.total_decisions}</td><td data-round="Correct">${r.correct_decisions}/${r.total_decisions}</td></tr>`;
    })).join('\n');
  const rows = [['control_A','A · Control'],['development_A_heavy_load','A · Development, heavy load'],
    ['development_A_reduced_load','A · Development, fewer jobs'],['control_B','B · Control'],['development_B','B · Development']]
    .map(([key,name])=>{
      const r=data.cad_replay.runs[key];
      return `<tr><th scope="row">${name}</th><td data-round="Built">${r.built}/17</td><td data-round="Timeouts">${r.timeout_cases}</td>
<td data-round="Matched">${r.hash_matches}/17</td><td data-round="Score">${four(r.benchmark_score)}</td></tr>`;
    }).join('\n');
  return `<section id="verification" class="run-intro history diagnostics" aria-labelledby="verification-title">
<div class="stamp">Engineering decisions &nbsp; / &nbsp; 19 Dec 2026</div>
<h2 id="verification-title">What did the checks catch?</h2>
<p class="lede">A 1 mm wall passed the printer check but fell short of the user&rsquo;s 1.5 mm requirement. The 0.1.5 source caught ${old.thin_faults_caught} of three thin pocket floors. The updated build caught <strong>all ${now.thin_faults_caught}</strong>. Both accepted the 2 mm control. All four samples passed the printer&rsquo;s 0.8 mm minimum.</p>
<div class="sample-note"><h3>Keeping previous work</h3>
<p>Two projects exported to the same folder. The old build replaced all three original files. The new build kept ${now.files_retained}/3 originals and wrote numbered STEP, STL and 3MF files. A simulated switch from PETG to PLA marked the earlier heat estimate as outdated. Rebuilding for PLA raised a warning. We did no physical heat test.</p></div>
<details class="explain" id="functional-outcomes"><summary>Where the checker still cannot decide</summary>
<p>We paired each working assembly with a faulty one. The profile checker rejected four of 14 faults on the held-out set. It left all 14 valid designs unresolved. Neither checker made a false pass or rejection. Both sets had been tested before.</p>
<table class="run-matrix"><caption class="sr">Working designs accepted, faulty designs rejected, open and correct decisions</caption>
<thead><tr><th scope="col">Checker · Set</th><th scope="col">Valid accepted</th><th scope="col">Faults rejected</th><th scope="col">Open</th><th scope="col">Correct</th></tr></thead>
<tbody>${functionalRows}</tbody></table></details>
<details class="explain" id="cad-load"><summary>What happens when the machine is busy?</summary>
<p>We replayed two sets of saved replies from December 18. Running fewer jobs together restored two missing programs. A step could time out even when a later attempt saved the model. The matched column counts programs identical to the recording.</p>
<table class="run-matrix"><caption class="sr">CAD-bench replays with fixed replies, excluded from fresh scores</caption>
<thead><tr><th scope="col">Recording · Build</th><th scope="col">Built</th><th scope="col">Timeouts</th><th scope="col">Matched</th><th scope="col">Score</th></tr></thead>
<tbody>${rows}</tbody></table>
<p>The heavy-load run used the full verifier. For identical programs we reused the verified rewards and recalculated the metric. These replays preceded the runtime changes and do not count as fresh CAD-bench runs.</p></details>
<details class="explain" id="package-checks"><summary>Geometry, review retries and the 0.1.6 package</summary>
<p>Five valid camera fits passed and two deliberate faults failed. In the earlier development comparison, ${g.estimates_changed} of nine estimated slice times changed by up to ${g.largest_change_seconds} seconds. The other reported print metrics stayed the same.</p>
<p>An earlier scripted review test completed 26 of 27 trials. One selective review had no current model. It completed on retry under lighter load. The later pilot agreed with all recovered results. Both review policies corrected three designs each. Always-on review also lost one working property.</p>
<p>We tested the Linux payload inside the <a href="https://github.com/andreyka/hotend/releases/tag/v${p.version}">${p.version} installer</a>. Editing one of two 4 mm bores to 6 mm left the other unchanged. Reverting restored both. Splitting a ${p.panel_width_mm} mm panel kept the original. PLA and TPU samples each sliced into 200 layers.</p>
<p>An isolated upgrade from ${p.upgrade_from} preserved a sample project and refused a downgrade. It used simulated first-start markers. Windows installation, removal and physical printing remain untested. The package checks have no CAD-bench score.</p></details>
<div class="rowend"><a href="verification-2026-12-19.json" download>Download verification details (JSON) ↓</a><a href="#workflow-replays">Conversation tests ↓</a></div>
</section>`;
}

function renderExperiments() {
  const {enabled:on,disabled:off} = experiments.review_comparison;
  const rows=experiments.provider_runs.runs.map(({model_label,source,cad_bench:r,briefs:b,workflows:w})=>
    `<tr><th scope="row">${model_label} · ${source.slice(0,7)}</th><td data-round="Built">${r.built}/17</td>
<td data-round="Briefs">${b.passed}/${b.graded}</td><td data-round="Flows">${w.graded?w.passed+'/'+w.graded:'—'}</td>
<td data-round="Score">${four(r.benchmark_score)}</td></tr>`).join('\n');
  return `<section class="run-intro history" id="experiments" aria-labelledby="experiments-title">
<div class="stamp">Separate studies &nbsp; / &nbsp; December 2026</div>
<h2 id="experiments-title">Review and model comparisons</h2>
<p class="lede">On December 18, two runs with review on averaged <strong>${four(on.cad_bench.mean)}</strong>. Two with review off averaged <strong>${four(off.cad_bench.mean)}</strong>. Both built 34/34 parts and earned full credit on 18. The designs varied between runs, so this small difference cannot establish which policy works better.</p>
<details class="explain" id="review-comparison"><summary>Review calls and targeted fit tests</summary>
<p>These four bridge runs are in the history above. Automatic review recommended no changes in 34 reviews. With review on, the two runs used ${on.cad_bench.total_requests} requests including reviews. With review off, they used ${off.cad_bench.total_requests}. Separately, one of 11 internal briefs passed with review on and two with review off. Both settings passed seven of eight multi-turn projects.</p>
<p>In an earlier test with ten supplied assemblies, reviewers on both builds identified five faults and accepted five valid designs. A designer repaired all five faults on the newer build. Independent STEP measurements confirmed those repairs. Only that build attempted repairs.</p>
<p>In targeted fit tests, correct decisions rose from 5 to 14 out of 14 and from 67 to 128 out of 128 generated variations. These related examples exercise specific fixes. They do not predict success on unfamiliar requests.</p></details>
<details class="explain" id="provider-runs"><summary>Two API campaigns with incomplete coverage</summary>
<p>Both runs finished the 17 CAD-bench tasks. Neither completed the entire 36-case plan. Briefs and workflows show passes among graded cases only. There were 11 planned briefs and eight workflows per run. A dash means no cases were graded.</p>
<table class="run-matrix"><caption class="sr">Archived API calls with review enabled, graded subsets and CAD-bench scores</caption>
<thead><tr><th scope="col">Requested model · Build</th><th scope="col">CAD built</th><th scope="col">Briefs</th><th scope="col">Workflows</th><th scope="col">CAD score</th></tr></thead>
<tbody>${rows}</tbody></table>
<p>These December 14–15 runs used different Hotend builds. The model labels come from the requests. The comparison cannot isolate model quality.</p></details>
<div class="rowend"><a href="experiments-2026-12-19.json" download>Download the separate studies (JSON) ↓</a><a href="#december-18">Earlier results ↓</a></div>
</section>`;
}
module.exports={renderVerification,renderExperiments};
