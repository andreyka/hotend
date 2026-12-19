'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const read = name => JSON.parse(fs.readFileSync(path.join(__dirname, 'public/benchmarks', name), 'utf8'));
const file = 'cad-history-2026-12-19.json';
const fixed = value => value.toFixed(4);
const close = (a, b) => assert.ok(Math.abs(a - b) < 1e-12, `${a} differs from ${b}`);
const hash = value => assert.match(value, /^[a-f0-9]{64}$/);
const total = (runs, key) => runs.reduce((sum, run) => sum + run[key], 0);
const labels = {
  'earlier observations': 'Observation',
  'matched confirmation': 'Matched',
  'independent campaign': 'Independent',
  audit: 'Audit',
  paired: 'Paired',
  'prompt update': 'Prompt update',
  development: 'Development',
  control: '0.1.5 source',
};

// The same observations also appear in the dated reports. Cross-check the
// matched runs and later updates without counting them as extra rounds.
function verifyOverlap(runs, revision) {
  const dec15 = read('comparison.json').cad_bench;
  const dec17 = read('cad-bench-2026-12-17.json');
  const dec18 = read('cad-bench-2026-12-18.json');
  const dec19 = read('cad-bench-2026-12-19.json');
  for (const report of [dec15, dec17, dec18, dec19]) {
    assert.equal(report.revision, revision);
    const expected = report.builds ? report.builds.flatMap(b => b.runs)
      : report.previous ? [...report.previous, report.current] : [report.control, report.development];
    for (const row of expected) {
      const hits = runs.filter(r => Math.abs(r.score - row.score) < 1e-12);
      assert.equal(hits.length, 1);
      const actual = hits[0];
      assert.equal(actual.automatic_review, report.automatic_review);
      assert.equal(actual.built, row.built);
      assert.equal(actual.full_credit, row.full_credit);
      if (row.tiers) assert.deepEqual(actual.tiers, row.tiers);
      if (row.source_sha256) assert.equal(actual.snapshot, row.source_sha256);
    }
  }
}

function validate(data) {
  const {bridge_runs: bridge, repeatability: study, weights, tasks} = data;
  const {original, repeats, summary, reconstruction} = study;
  assert.equal(file, `cad-history-${data.date}.json`);
  assert.equal(data.benchmark, 'CAD-bench');
  assert.equal(data.official_submission, false);
  assert.equal(data.metric, 'benchmark_score');
  assert.deepEqual(weights, {easy: 0.1, medium: 0.2, hard: 0.3, insane: 0.4});
  assert.equal(tasks, 17);
  assert.equal(bridge.length, 32);
  assert.deepEqual(repeats.map(r => r.round), ['A', 'B', 'C', 'D', 'E']);
  const {manual, supervised} = data.earlier_diagnostics;
  const generated = [...bridge, ...repeats, manual, supervised];
  assert.equal(new Set(generated.map(r => r.submission_digest)).size, generated.length);
  for (const r of generated) hash(r.submission_digest);
  for (const r of [...generated, original]) {
    assert.match(r.date, /^2026-12-1[5-9]$/);
    assert.equal(r.built, r === supervised ? tasks - supervised.portability.failed_builds : tasks);
    assert.ok(Number.isInteger(r.full_credit) && r.full_credit >= 0 && r.full_credit <= tasks);
    for (const tier of Object.keys(weights)) assert.ok(r.tiers[tier] >= 0 && r.tiers[tier] <= 1);
    close(r.score, Object.keys(weights).reduce((sum, k) => sum + weights[k] * r.tiers[k], 0));
  }
  for (const r of bridge) {
    assert.match(r.snapshot, /^[a-f0-9]{40}(?:[a-f0-9]{24})?$/);
    assert.match(r.prompt_revision, /^2026-12-1[5-8]\.\d$/);
    assert.ok(Object.hasOwn(labels, r.campaign));
    assert.equal(typeof r.automatic_review, 'boolean');
    hash(r.binary_sha256);
  }
  assert.equal(manual.automatic_review, false);
  assert.equal(supervised.automatic_review, true);
  assert.equal(supervised.portability.failed_builds, 2);
  assert.equal(supervised.portability.copies_retested, 2);
  assert.equal(supervised.portability.copies_built, 2);
  const {multi_turn, internal, component} = supervised.other_checks;
  assert.equal(multi_turn[1] + internal[1] + tasks, 36);
  assert.deepEqual(component, [0, 1]);
  verifyOverlap(bridge, data.revision);

  // The original score set the threshold. It must stay outside the sample.
  const scores = repeats.map(r => r.score).sort((a, b) => a - b);
  const mean = total(repeats, 'score') / scores.length;
  const threshold = original.score - 0.01;
  const reached = scores.filter(v => v >= threshold).length;
  for (const key of ['full_credit', 'built', 'drafts', 'reviewed', 'validated', 'step']) {
    assert.equal(summary[key], total(repeats, key));
  }
  assert.equal(reconstruction.matching_geometric_entities, tasks);
  assert.equal(summary.rounds, scores.length);
  assert.equal(summary.at_original_or_higher, scores.filter(v => v >= original.score).length);
  assert.equal(reached, 0);
  assert.equal(summary.at_080_or_higher, 0);
  assert.equal(summary.failed_local_checks_by_model.min_wall, 1);
  assert.equal(reconstruction.identical_step_files, 14);
  for (const r of repeats) assert.equal(r.reviewed, 3);
  for (const digest of [study.registration_sha256, study.sealed_manifest_sha256,
    study.scoring_manifest_sha256, original.score_file_sha256, ...repeats.map(r => r.score_file_sha256)]) hash(digest);
  for (const [tier, weight] of Object.entries(weights)) {
    const stats = study.tiers[tier];
    const values = repeats.map(r => r.tiers[tier]);
    close(stats.weight, weight);
    close(stats.mean, values.reduce((a, b) => a + b) / values.length);
    close(stats.historical, original.tiers[tier]);
    close(stats.low, Math.min(...values));
    close(stats.high, Math.max(...values));
    close(stats.weighted_shift, weight * (stats.mean - stats.historical));
  }
  assert.equal(total(Object.values(study.tiers), 'tasks'), tasks);
  assert.equal(summary.at_threshold_or_higher, reached);
  assert.equal(summary.at_080_or_higher, scores.filter(v => v >= 0.8).length);
  assert.equal(summary.passed, mean >= threshold && reached >= 4);
  assert.equal(summary.failed_local_checks_by_model.min_wall, total(repeats, 'minimum_wall_flags'));
  close(summary.threshold, threshold);
  close(summary.mean, mean);
  close(summary.median, scores[2]);
  close(summary.minimum, scores[0]);
  close(summary.maximum, scores.at(-1));
  close(summary.spread, scores.at(-1) - scores[0]);
  close(summary.mean_minus_historical, mean - original.score);
  close(summary.sample_sd, Math.sqrt(scores.reduce((sum, v) => sum + (v - mean) ** 2, 0) / (scores.length - 1)));
}

function renderCadHistory() {
  const data = read(file);
  validate(data);
  const {bridge_runs: bridge, repeatability: {original, repeats, summary, reconstruction}} = data;
  const {manual, supervised} = data.earlier_diagnostics;
  const checks = supervised.other_checks;
  const repeatRows = [original, ...repeats].map(r => `<tr>
<th scope="row">${r.round ? 'Repeat ' + r.round : 'Original'}</th>
<td data-round="Full">${r.full_credit}</td><td data-round="Hard">${fixed(r.tiers.hard)}</td><td data-round="Insane">${fixed(r.tiers.insane)}</td><td data-round="Score">${fixed(r.score)}</td></tr>`);
  const archiveRows = bridge.map((r, i) => `<tr>
<th scope="row">${i+1}. ${r.date.slice(-2)} Dec · ${labels[r.campaign]} · ${r.prompt_revision.slice(8)}</th>
<td data-round="Source">${r.snapshot.slice(0,7)}</td><td data-round="Review">${r.automatic_review ? 'On' : 'Off'}</td><td data-round="Full">${r.full_credit}</td><td data-round="Score">${fixed(r.score)}</td></tr>`);
  return `<section class="run-intro history" id="cad-history" aria-labelledby="cad-history-title">
<div class="stamp">CAD-bench &nbsp; / &nbsp; 15–19 Dec 2026</div>
<h2 id="cad-history-title">Did the ${fixed(original.score)} score hold up?</h2>
<p class="lede">Five fresh runs with the reconstructed build averaged <strong>${fixed(summary.mean)}</strong>. Scores ranged from ${fixed(summary.minimum)} to ${fixed(summary.maximum)}. None came within 0.01 of the original score or reached 0.8.</p>
<details class="explain" id="cad-repeatability"><summary>One high score and five attempts to repeat it</summary>
<p>On December 15, a supervised command-line run scored ${fixed(original.score)}. We reconstructed that development build and replayed the saved designs. All ${reconstruction.matching_geometric_entities} matched geometrically and ${reconstruction.identical_step_files} STEP files matched byte for byte. We could not recover the original model version or conversations.</p>
<p>On December 18, designers made fresh attempts on the same 17 tasks. They could make four drafts per task. A reviewer observed three designs per round without requesting repairs. We sealed all five rounds before scoring. The grader adapter first rejected missing usage data. We filled those fields with null values and kept the programs unchanged.</p>
<table class="run-matrix">
<caption class="sr">Full credit counts out of 17, two hardest difficulty averages and overall weighted score</caption>
<thead><tr><th scope="col">Round</th><th scope="col">Full credit</th><th scope="col">Hard</th><th scope="col">Insane</th><th scope="col">Score</th></tr></thead>
<tbody>${repeatRows.join('\n')}</tbody></table>
<p>Our target was a mean of at least ${fixed(summary.threshold)}, with four of five runs reaching that mark. The median was ${fixed(summary.median)}. The largest drop came from the hardest tier. All ${summary.built} submissions built, ${summary.full_credit} earned full credit and one triggered a minimum-wall warning.</p></details>
<details class="explain" id="cad-bridge-archive"><summary>${bridge.length} separate runs through the Hotend bridge</summary>
<p>These rows include the dated comparisons on this page. Each run used the same 17 public tasks. All ${total(bridge,'built')} submissions built and ${total(bridge,'full_credit')} earned full credit. We excluded fixed-response replays and the separate command-line study above.</p>
<p>The last number in each row label gives the prompt revision, such as 18.3 for December 18, revision 3. The source column shows the first seven characters of the snapshot ID. Review settings, instructions and source code varied. The team had seen these tasks before. These local runs cannot isolate the effect of review or establish an installer score.</p>
<table class="run-matrix">
<caption class="sr">Bridge scores by run date, campaign, prompt revision, source, automatic review and full credit count out of 17</caption>
<thead><tr><th scope="col">Run · Date · Group · Prompt</th><th scope="col">Source</th><th scope="col">Review</th><th scope="col">Full credit</th><th scope="col">Score</th></tr></thead>
<tbody>${archiveRows.join('\n')}</tbody></table>
</details>
<details class="explain" id="cad-early-diagnostics"><summary>Two other December 15 trials with different supervision</summary>
<p><strong>Manual review · ${fixed(manual.score)}.</strong> The supervising conversation supplied designs and directed revisions with prior knowledge of the tasks and grading. All ${manual.built} built and ${manual.full_credit} earned full credit.</p>
<p><strong>Automatic review · ${fixed(supervised.score)}.</strong> Fresh designers used product examples and the supervising conversation supplied reviewer replies when Hotend requested them. The grader built ${supervised.built}/${data.tasks} submissions and gave ${supervised.full_credit} full credit. Two programs used an operation the grading environment did not support. Both built after a change to separate copies. The original failures still count.</p>
<p>The same supervised suite passed ${checks.multi_turn.join('/')} multi-turn workflows and ${checks.internal.join('/')} internal briefs. A separate component check failed. These outcomes do not affect CAD-bench. Different design and review procedures prevent a direct comparison of the two scores.</p></details>
<div class="rowend"><a href="${file}" download>Download the ${bridge.length + repeatRows.length + 2} runs in this section (JSON) ↓</a></div>
</section>`;
}

module.exports = {renderCadHistory};
