// Keep offline slicing, orientation probes and archived G-code separate from CAD scores.
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');

const file = 'manufacturing-2026-12-19.json';
const configurations = {
  stock: 'Stock auto-arrange', centered: 'Stock centered', pose: 'Orientation only',
  planned: 'First Hotend plan', selected: 'Final Hotend choice'
};

function validate(data) {
  assert.equal(data.date, '2026-12-19');
  assert.equal(data.slicer, 'Bambu Studio 02.09.01.70');
  assert.equal(data.development_snapshot, true);
  assert.equal(data.official_submission, false);
  assert.equal(data.physical_prints, 0);
  assert.match(data.before, /18 December 2026.*09053f6/);
  assert.match(data.after, /19 December 2026.*0\.1\.5/);
  const {placement: p, orientation: o, native_cad: n, geometry_slices: g,
    opengcode: m, gcode_compatibility: c} = data;
  const placements = p.both_builds;
  assert.equal(p.feasible + p.oversize, p.inputs);
  assert.equal(placements.sliced + placements.feasible_blocked_by_clearance, p.feasible);
  assert.equal(placements.sliced + placements.correct_blocks, placements.passed);
  assert.deepEqual([p.inputs, placements.passed, placements.correct_blocks, p.changed_results], [12,11,2,0]);
  assert.equal(o.face_selected + o.original_kept, o.manual_overrides_honored);
  assert.equal(o.manual_overrides_honored + o.minimum_wall_blocks, o.passed);
  assert.deepEqual([o.cases, o.passed, o.minimum_wall_blocks, o.support_probes, o.changed_decisions], [5,5,1,2,0]);
  assert.deepEqual([n.cases, n.paired, n.changed_poses, n.new_warnings, n.contact_reduced_beyond_one_pixel], [12,12,0,0,0]);
  for (const r of [n.before, n.after, n.secondary_reference.reference]) {
    assert.deepEqual([r.sliced, r.contact_assessed, r.size_assessed], [n.paired,n.paired,n.paired]);
    assert.deepEqual([r.size_warnings, r.brim_warnings, r.unsupported_islands], [0,0,0]);
    assert.ok(r.grams > r.estimated_support_g && r.estimated_support_g > 0 && r.support_mm > 0);
    assert.equal(+(r.seconds / 3600).toFixed(5), r.hours);
  }
  assert.equal(n.after.seconds - n.before.seconds, 42);
  assert.deepEqual([n.before.grams, n.after.grams], [249.16,249.32]);
  assert.deepEqual([g.cases, g.before.passed, g.after.passed, g.max_absolute_change_seconds], [9,9,9,6]);
  assert.equal(g.same_step_checks_layers_bed_and_material, true);
  assert.equal(g.before.layers, g.after.layers);
  assert.equal(g.before.estimated_grams, g.after.estimated_grams);

  assert.equal(m.corpus, 'OpenGCode MultiSlicer v1.0.0');
  assert.deepEqual([m.inputs, m.common, m.compared, m.reverted_to_original, m.changed_selections_or_outcomes], [20,19,8,1,0]);
  assert.deepEqual(m.size_flag_threshold_mm, {xy_above: 0.4, z_above: 0.2});
  for (const build of [m.before, m.after]) {
    assert.deepEqual(Object.keys(build), Object.keys(configurations));
    for (const [key, r] of Object.entries(build)) {
      const failures = Object.values(r.failures).reduce((sum, count) => sum + count, 0);
      assert.equal(r.accepted + failures, m.inputs);
      assert.equal(r.accepted, key === 'pose' ? 18 : m.common);
      assert.equal(r.generated, m.common);
      assert.equal(r.unsupported_assessed, r.generated);
      assert.equal(r.dimensions_assessed, key === 'stock' ? 0 : m.common);
      assert.ok(r.grams > 0 && r.hours > 0);
    }
    assert.equal(build.stock.failures.slicer_failed, 1);
    assert.equal(build.stock.size_flags, null);
    assert.equal(build.pose.failures.positions_not_kept, 1);
    assert.deepEqual(Object.values(build).map(r => r.unsupported_flagged), [4,4,2,0,0]);
    const r = build.selected;
    assert.equal(r.failures.placement_exceeds_reach, 1);
    assert.deepEqual([build.planned.size_flags, r.size_flags, r.brim_flags, r.brim_assessed,
      r.support_extension_advisories, r.with_support], [2,1,2,10,1,14]);
    assert.ok(r.grams > build.stock.grams && r.hours > build.stock.hours);
  }
  const totals = c.both_builds;
  const sources = Object.values(c.by_slicer);
  for (const field of ['files','markers','matching_layer_counts','centerline','spatial']) {
    const sum = sources.reduce((acc, s) => acc + s[field], 0);
    assert.equal(sum, field === 'files' ? c.files : totals[field === 'matching_layer_counts' ? 'match' : field]);
  }
  assert.deepEqual([c.files, totals.markers, totals.match, totals.centerline, totals.spatial, totals.incomplete],
    [60,30122,60,60,40,0]);
  assert.deepEqual([c.by_slicer.CuraEngine.files, c.by_slicer.CuraEngine.width_tags, c.by_slicer.CuraEngine.spatial], [20,0,0]);
  const tags = c.translated_comments, arcs = c.arc_accounting;
  assert.deepEqual([c.changed_files, tags.changed_files, arcs.changed_files], [0,0,0]);
  assert.equal(tags.files, c.files);
  assert.equal(tags.matching_layer_counts, c.files);
  assert.equal(arcs.files, c.files);
  assert.equal(arcs.outside_m83_mode + arcs.radius_limit + arcs.subdivision_limit + arcs.no_limit_hit, c.files);
}

function renderManufacturingDec19() {
  const data = JSON.parse(readFileSync(join(__dirname, 'public', 'benchmarks', file), 'utf8'));
  validate(data);
  const {placement: p, orientation: o, native_cad: n, geometry_slices: g,
    opengcode: m, gcode_compatibility: c} = data;
  const {selected, stock} = m.after;
  const support = o.support_comparison.after;
  const {both_builds: scan, translated_comments: tags, arc_accounting: arcs} = c;
  const rows = Object.entries(configurations).map(([key, label]) => {
    const r = m.after[key];
    return `<tr><th scope="row">${label}</th><td data-round="G-code">${r.generated}/${m.inputs}</td><td data-round="Flags">${r.unsupported_flagged}</td><td data-round="Hours">${r.hours.toFixed(3)}</td><td data-round="PLA (g)">${r.grams.toFixed(2)}</td></tr>`;
  }).join('\n');
  return `<section class="run-intro history diagnostics" id="manufacturing-dec19" aria-labelledby="manufacturing-dec19-title">
<div class="stamp">Offline slicing &nbsp; / &nbsp; <time datetime="${data.date}">19 Dec 2026</time></div>
<h2 id="manufacturing-dec19-title">Print preparation and slicing</h2>
<p class="lede">The December 19 development build made the same placement and slice decisions as the December 18 build. These checks predate the 0.1.6 runtime changes. We used ${data.slicer} and sent no jobs to a printer.</p>
<div class="comparison">
<div class="control-score"><h3>OpenGCode slices accepted</h3>
<strong>${selected.accepted}<small> / ${m.inputs}</small></strong>
<p>One model exceeded the available bed space in the chosen orientation. Hotend kept it blocked on both builds.</p></div>
<div class="rounds"><table class="run-matrix">
<caption class="sr">December 19 OpenGCode controls. Files generated, models with unsupported wall islands, estimated hours and estimated PLA in grams.</caption>
<thead><tr><th scope="col">Configuration</th><th scope="col">G-code</th><th scope="col">Flags</th><th scope="col">Hours</th><th scope="col">PLA (g)</th></tr></thead>
<tbody>${rows}</tbody></table>
<p>Flags count models with unsupported wall islands. Hotend used supports on ${selected.with_support} models. Compared with stock auto-arrange, the final plan cleared all ${stock.unsupported_flagged} flags at an estimated cost of ${(selected.grams - stock.grams).toFixed(2)} g more PLA and ${Math.round((selected.hours - stock.hours) * 60)} more minutes.</p></div>
</div>
<div class="sample-note"><h3>What still needs review?</h3>
<p>The final slices retained one size warning, brim gap warnings on two of the ${selected.brim_assessed} models checked for brim coverage and one warning about support extending beyond the part. Hotend compared ${m.compared} alternative orientations and returned one model to its original pose, clearing a second size warning.</p></div>
<div class="sample-note"><h3>Placement and orientation</h3>
<p>Both builds scored ${p.both_builds.passed}/${p.inputs} on FDM Placement. They sliced ${p.both_builds.sliced} of ${p.feasible} feasible designs and correctly rejected both oversized designs. A clearance check still blocked a long rod. All ${o.passed}/${o.cases} separate orientation checks passed, including four manual overrides and one rejection for a thin wall.</p></div>
<div class="sample-note"><h3>Native CAD and STEP files</h3>
<p>Both builds sliced ${n.after.sliced}/${n.cases} native CAD parts with the same orientations. We saw no new warnings or unsupported wall islands. Estimated filament rose from ${n.before.grams} to ${n.after.grams} g and total time rose by ${n.after.seconds - n.before.seconds} seconds. On ${g.after.passed}/${g.cases} separate geometry tests, STEP checks, layer counts, bed settings and material estimates stayed the same. Time estimates varied by at most ${g.max_absolute_change_seconds} seconds per file.</p></div>
<div class="sample-note"><h3>G-code compatibility</h3>
<p>Both builds matched the layer counts in ${scan.match}/${c.files} archived files, covering ${scan.markers.toLocaleString('en-US')} markers. All files yielded path centerlines. Only ${scan.spatial} yielded dimensions and contact estimates. The ${c.by_slicer.CuraEngine.files} CuraEngine files lacked line widths. This check measures reader coverage. It cannot certify a file for printing.</p></div>
<div class="rowend"><a href="${file}" download>Download slicing results (JSON) ↓</a><a href="#manufacturing">Earlier placement study ↓</a></div>
<details class="explain" id="manufacturing-dec19-method"><summary>How we compared the slices and checked G-code</summary>
<p>We compared the initial reliability changes on the 0.1.5 source line with an archived December 18 development run. We reused these inputs. Neither installer was tested. Small shifts in estimates can occur between slices. Adhesion, strength, fit and print success remain untested.</p>
<p>The table uses the ${m.corpus} meshes at their original scale with a Bambu Lab X2D profile, 0.4 mm nozzle, 0.20 mm layers and generic PLA. It includes all ${m.common} common outputs, even a file rejected for a position mismatch in the orientation-only control. That control accepted ${m.after.pose.accepted}/${m.inputs}. The other configurations each returned ${m.common}/${m.inputs} under their own checks. Stock auto-arrange skips Hotend plan verification and fixed-pose dimensions. We flagged model size errors above 0.4 mm in X or Y or 0.2 mm in Z.</p>
<p>On two specially chosen shapes, changing orientation reduced estimated support filament from ${(support.original.estimated_support_mm / 1000).toFixed(3)} to ${(support.selected.estimated_support_mm / 1000).toFixed(3)} m in total. On the broader native CAD set, estimated support rose from ${(n.before.support_mm / 1000).toFixed(3)} to ${(n.after.support_mm / 1000).toFixed(3)} m across builds. No part lost more than one pixel of estimated bed contact.</p>
<p>Separate diagnostics reused the same ${c.files} archived files. Translating comments recovered spatial estimates for ${tags.spatial} files. The arc check excluded ${arcs.outside_m83_mode} files that used absolute extrusion. Of the remaining files, ${arcs.radius_limit} hit the radius limit, ${arcs.subdivision_limit} hit the subdivision limit and ${arcs.no_limit_hit} hit neither. These counts were unchanged across builds.</p></details>
</section>`;
}

module.exports = renderManufacturingDec19;
module.exports.renderManufacturingDec19 = renderManufacturingDec19;
