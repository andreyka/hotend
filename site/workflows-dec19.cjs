// Recorded replies exercise the local runtime. Keep them separate from fresh CAD scores.
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');

const read = name => JSON.parse(readFileSync(join(__dirname, 'public/benchmarks', name), 'utf8'));
const sum = rows => rows.reduce((total, value) => total + value, 0);

function renderWorkflowsDec19() {
  const file = 'workflows-2026-12-19.json';
  const report = read(file);
  const cad = read('cad-bench-2026-12-19.json');
  const {paired, cadgenbench: gen, benchcad_developer_examples: examples} = report;
  const {internal, component, multi_turn: multi} = paired;
  const {diagnostics: earlier} = cad;
  assert.equal(report.date, '2026-12-19');
  assert.equal(report.automatic_review, false);
  assert.equal(report.official_submission, false);
  assert.deepEqual(report.source_sha256, {
    control: cad.control.source_sha256, development: cad.development.source_sha256
  });
  assert.deepEqual(paired.changed_outcomes, {internal: 0, component: 0, multi_turn_checks: 0});
  assert.deepEqual(internal.stages, {
    cad: earlier.internal.stages.cad, print: {...earlier.internal.stages.print, fail: 0}
  });
  for (const stage of Object.values(internal.stages)) {
    assert.equal(sum(Object.values(stage)), internal.cases);
  }
  assert.deepEqual([internal.passed, internal.cases, component.passed, component.cases],
    [earlier.internal.passed, earlier.internal.done, 0, 1]);
  assert.deepEqual([multi.passed, multi.cases, multi.checks_passed, multi.checks],
    [earlier.multi_turn.passing, earlier.multi_turn.complete, earlier.multi_turn.checks_passed, earlier.multi_turn.checks]);
  assert.equal(multi.mean_case_fraction_passed, 0.9);
  assert.deepEqual([internal.responses, component.responses, multi.responses], [248, 16, 97]);
  function checks(run) {
    const rows = Object.values(run.checks);
    for (const {passed, failed, not_applicable} of rows) {
      assert.ok([passed, failed, not_applicable].every(x => Number.isInteger(x) && x >= 0));
      assert.equal(passed + failed + not_applicable, run.cases);
    }
    return [sum(rows.map(r => r.passed)), sum(rows.map(r => r.passed + r.failed))];
  }
  const briefChecks = checks(internal);
  const componentChecks = checks(component);
  assert.deepEqual(briefChecks, [110, 124]);
  assert.deepEqual(componentChecks, [5, 6]);
  assert.equal(component.checks.unverified_named.failed, 1);
  assert.equal(internal.checks.gauge_suggested.not_applicable, 8);
  const c = internal.checks;
  assert.deepEqual([c.questions_closed, c.task_shape, c.contract_kept, c.guesses_flagged,
    c.joints_verified, c.parts, c.gauge_suggested].map(v => v.failed), [5, 3, 2, 1, 1, 1, 1]);

  const prior = gen.previous_first_attempt;
  const retry = gen.previous_including_one_retry;
  const replay = gen.development_first_attempt;
  const {drawing, native, fallback} = replay.by_input;
  const {timeouts} = gen;
  const repeat = timeouts.paired_recheck;
  const reference = earlier.cadgenbench;
  assert.deepEqual([prior.valid, retry.valid, replay.valid, timeouts.imports_before_first_request],
    [reference.previous_valid, reference.previous_including_retry, reference.valid, reference.import_timeouts]);
  for (const run of [prior, retry, replay]) {
    const groups = Object.values(run.by_input);
    assert.deepEqual(['drawing', 'native', 'fallback'].map(k => run.by_input[k].total), [49, 29, 3]);
    for (const g of groups) {
      assert.equal(g.valid + g.invalid + g.error + g.missing, g.total);
    }
    assert.equal(sum(groups.map(g => g.total)), run.total);
    assert.equal(run.total, reference.total);
    assert.equal(sum(groups.map(g => g.valid)), run.valid);
  }
  assert.deepEqual([drawing.invalid, native.invalid, drawing.missing, native.error], [1, 1, 1, 7]);
  assert.equal(prior.valid - gen.lost_valid + gen.new_valid, replay.valid);
  assert.equal(timeouts.cases, timeouts.imports_before_first_request +
    timeouts.build_without_output + timeouts.valid_despite_timeout);
  const traces = gen.replay_traces;
  assert.equal(traces.matched_action_sequences + traces.changed_action_sequences +
    traces.stopped_before_first_request, replay.total);
  assert.equal(traces.stopped_before_first_request, timeouts.imports_before_first_request);
  const lost = timeouts.first_attempt_changes.filter(t => t.previous === 'valid' && t.development !== 'valid');
  assert.equal(sum(lost.map(t => t.cases)), gen.lost_valid);
  assert.equal(sum(timeouts.first_attempt_changes.map(t => t.cases)), timeouts.cases);
  assert.equal(sum(repeat.changes_per_build.map(t => t.cases)), timeouts.cases);
  assert.equal(repeat.matched_outcomes, timeouts.cases);
  assert.equal(repeat.valid + repeat.invalid + repeat.error + repeat.missing, timeouts.cases);
  assert.equal(repeat.valid - timeouts.valid_despite_timeout, repeat.recovered_valid);
  assert.deepEqual([repeat.valid, repeat.invalid, repeat.error, repeat.timeouts], [5, 2, 2, 3]);
  const {host_seconds: host, development_container: container} = timeouts.isolated_imports;
  const hostTimes = [...host.control, ...host.development];
  const containerTimes = [...container.seconds_with_affinity_3, ...container.seconds_with_affinity_32];
  for (const times of [hostTimes, containerTimes]) {
    assert.equal(times.length, 4);
    assert.ok(times.every(t => t > 0 && t < 120));
  }
  assert.equal(examples.revision, 'b3e96f65c015d5d83e5163eaf0bfa15197a6db2b');
  assert.deepEqual([examples.examples, examples.identical_submissions_reusing_grade, examples.missing, examples.mean],
    [9, 8, 1, 0.5705562929326292]);
  const range = values => Math.min(...values) + '&ndash;' + Math.max(...values);
  const rows = [
    ['Design briefs', internal, briefChecks],
    ['Multi-turn edits', multi, [multi.checks_passed, multi.checks]],
    ['Component advice', component, componentChecks]
  ].map(([name, run, counts]) => {
    const passed = run.passed + '/' + run.cases;
    return `<tr><th scope="row">${name}</th>
<td data-round="Replies">${run.responses}</td><td data-round="Checks">${counts.join('/')}</td>
<td data-round="Control">${passed}</td><td data-round="Dev">${passed}</td></tr>`;
  }).join('\n');

  return `<section class="run-intro history" id="workflow-replays" aria-labelledby="workflow-replays-title">
<div class="stamp"><time datetime="${report.date}">19 Dec 2026</time> &nbsp; / &nbsp; Recorded conversations</div>
<h2 id="workflow-replays-title">Which conversations passed?</h2>
<p class="lede">Both builds produced the same results with recorded replies and automatic review off. All ${internal.cases} designs built, fit the plate and reached a pending print proposal. Only ${internal.passed} passed every applicable check.</p>
<div class="rounds"><table class="run-matrix">
<caption class="sr">Recorded replies and checks passed per build, followed by conversations passed on each build</caption>
<thead><tr><th scope="col">Test</th><th scope="col">Replies</th><th scope="col">Checks passed</th><th scope="col">Control passed</th><th scope="col">Development passed</th></tr></thead>
<tbody>${rows}</tbody></table>
<p>Replies and checks are per build. The last two columns count whole conversations. We compared a rebuild of 0.1.5 with the development build before the 0.1.6 editing and time limit changes. The print proposals used a simulated slicer.</p></div>
<div class="rowend"><a href="${file}" download>Download the workflow and replay results (JSON) ↓</a></div>
<details class="explain" id="workflow-failures"><summary>Which checks failed?</summary>
<p>Of ${internal.cases} briefs, ${c.questions_closed.failed} left estimated dimensions unresolved, ${c.task_shape.failed} missed shape requirements and ${c.contract_kept.failed} missed stated constraints. The checks for flagging guesses, verifying joints and counting parts each failed once. Hotend suggested a fit gauge in ${c.gauge_suggested.passed} of the ${internal.cases - c.gauge_suggested.not_applicable} relevant briefs. A brief can fail several checks.</p>
<p>The separate CAD assessment recorded ${internal.stages.cad.pass} passes, ${internal.stages.cad.fail} failures and ${internal.stages.cad.unverified} unverified designs. The print assessment passed ${internal.stages.print.pass} designs and left ${internal.stages.print.unverified} unverified. A conversation can meet its requirements and still lack enough evidence to verify a design.</p>
<p>One editing conversation accounted for all ${multi.checks - multi.checks_passed} missed checks. It failed to resize a pair, retain a width control, preserve the unaffected part and limit an edit to its label. In the separate component test, the answer named its sources but failed the requirement to identify unverified sizes and explain how to check them.</p>
</details>
<div class="sample-note"><h3>CADGenBench file validity</h3>
<p>The development build produced <strong>${replay.valid}/${replay.total} valid STEP files</strong>, down from ${prior.valid}/${prior.total} on December 18. The ${gen.lost_valid} lost files all involved a timeout. The <a href="https://huggingface.co/datasets/HuggingAI4Engineering/cadgenbench-data">CADGenBench</a> validity check cannot establish whether the design matches the target.</p></div>
<details class="explain" id="replay-diagnostics"><summary>What happened when we repeated the timed-out cases?</summary>
<p>The first replay produced ${drawing.valid}/${drawing.total} valid files from drawings, ${native.valid}/${native.total} from native edits and ${fallback.valid}/${fallback.total} from edits reconstructed from measurements and views. ${timeouts.imports_before_first_request} imports timed out before the first design request. One drawing timed out with no output and another case produced a valid file despite a timeout. Two other files failed validation.</p>
<p>We reran just those ${timeouts.cases} timeout cases on both builds with the same replies and 120-second limit. Both produced ${repeat.valid} valid files, ${repeat.invalid} invalid files and ${repeat.error} errors. The retries recovered ${repeat.recovered_valid} valid files. We kept the first-attempt result of ${replay.valid}/${replay.total}.</p>
<p>Both remaining blocked files imported successfully in isolation. All four host runs took ${range(hostTimes)} seconds. Four development runs in a container limited to ${container.cpu_quota} CPUs took ${range(containerTimes)} seconds. These trials stopped after import, before the requested edit.</p></details>
<div class="sample-note"><h3>BenchCAD developer examples</h3>
<p>The <a href="https://github.com/BenchCAD-org/benchcad-2-main/tree/${examples.revision}/examples">nine bundled examples</a> averaged <strong>${examples.mean.toFixed(4)}</strong>, unchanged from the December 18 recording. We reused verified grades for ${examples.identical_submissions_reusing_grade} identical submissions. One missing answer scored zero. These examples test the adapter and use an older circuit scoring method. They carry no leaderboard standing.</p></div>
</section>`;
}

module.exports = {renderWorkflowsDec19};
