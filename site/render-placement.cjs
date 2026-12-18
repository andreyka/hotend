// Render a separate physical-preparation experiment. CAD scores never include these points.
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');

module.exports = function placementReport(read) {
  const file = 'manufacturing-2026-12-17.json';
  const data = JSON.parse(read(file));
  const [release, development] = data.builds;
  const ids = ['rail','rail_rotated','drilled_strip','flat_link','long_rod','ordinary_box',
    'washer','tray','arch','cross_bore','oversize_rail','oversize_cube'];
  const blocked = new Set(ids.slice(10));
  assert.equal(data.physical_prints, 0);
  assert.equal(data.official_submission, false);
  assert.equal(data.dataset, 'Avkov/FDM-Placement-12');
  assert.equal(data.revision, 'a2bca91102149aaa2b92155071cc3733e18ead04');
  assert.equal(data.date, '2026-12-17');
  assert.equal(data.slicer, 'Bambu Studio 02.09.01.70');
  assert.equal(data.printer, 'bambu-x2d');
  assert.equal(data.material, 'pla-generic');
  assert.equal(data.plate, 'textured-pei');
  assert.deepEqual(data.builds.map(b => b.label), ['0.1.4','development']);
  for (const b of data.builds) {
    assert.match(b.commit, /^[a-f0-9]{40}$/);
    assert.equal(b.poses, 'poses-' + b.label + '.jsonl');
    const poses = read(b.poses);
    assert.equal(createHash('sha256').update(poses).digest('hex'), b.sha256);
    const submissions = poses.trim().split('\n').map(line => JSON.parse(line));
    assert.deepEqual(submissions.map(r => r.task_id), ids);
    assert.deepEqual(b.cases.map(r => r.task_id), ids);
    b.cases.forEach((r,i) => {
      assert.ok(['sliced','blocked','layout_blocked'].includes(r.outcome));
      const sliced = r.outcome === 'sliced';
      assert.equal(submissions[i].status, sliced ? 'placed' : 'blocked');
      if (sliced) {
        assert.ok(!blocked.has(r.task_id) && r.layers > 0 && r.estimated_seconds > 0);
        assert.equal(r.geometry,'pass');
        if (b === development) assert.equal(r.path_assessment.pieces_compared,1);
      }
    });
    assert.equal(b.passed, b.cases.filter(r => r.geometry === 'pass').length);
    assert.equal(b.sliced, b.cases.filter(r => r.outcome === 'sliced').length);
    assert.equal(b.correct_blocks, b.cases.filter(r => blocked.has(r.task_id)
      && r.outcome === 'blocked' && r.geometry === 'pass').length);
    assert.equal(b.correct_blocks, 2);
  }
  const newSlices = development.cases.filter((r,i) => r.outcome === 'sliced' && release.cases[i].outcome !== 'sliced');
  assert.deepEqual(newSlices.map(r => r.task_id), ['rail','drilled_strip','flat_link']);
  assert.ok(newSlices.every(r => r.plate_rotation_degrees === 45));
  assert.equal(development.cases[4].outcome, 'layout_blocked');
  assert.equal(development.cases[0].layers, 40);
  assert.deepEqual(data.builds.map(b => [b.sliced,b.passed]), [[6,8],[9,11]]);
  const url = 'https://huggingface.co/datasets/' + data.dataset;
  const rows = data.builds.map((b,i) => `<tr>
<th scope="row"><a href="https://github.com/andreyka/hotend/commit/${b.commit}">${i ? 'Development' : 'v0.1.4'} <span>${b.commit.slice(0,7)}</span></a></th>
<td data-round="Sliced">${b.sliced}/10</td><td data-round="Refusals">${b.correct_blocks}/2</td>
<td data-round="Points">${b.passed}/12</td></tr>`).join('\n');
  return `<section class="run-intro history" id="manufacturing" aria-labelledby="placement-title">
<div class="stamp"><time datetime="${data.date}">17 Dec 2026</time> &nbsp; / &nbsp; FDM Placement 12 pilot</div>
<h2 id="placement-title">Three more parts sliced in one piece</h2>
<p class="lede">On the same 256 mm square plate, the development build sliced 9 of 10 designs, up from 6 in v0.1.4. Both builds correctly refused two oversized parts. We ran the slicer offline. No parts were physically printed.</p>
<div class="comparison">
<figure class="rail-figure"><svg viewBox="0 0 612 302" role="img" aria-label="A 280 mm rail extends beyond both edges of the plate at zero degrees and fits diagonally at 45 degrees.">
<defs><pattern id="bed-grid" width="32" height="32" patternUnits="userSpaceOnUse"><path d="M32 0H0V32" fill="none" stroke="#455459" stroke-width="2"/></pattern></defs>
<g transform="translate(150 151)"><rect x="-128" y="-128" width="256" height="256" fill="url(#bed-grid)" stroke="#a3b4bb" stroke-width="3"/>
<path d="M-140 0H140" stroke="#acc3ce" stroke-width="30"/><path d="M-140 0H-128M128 0H140" stroke="#ff8052" stroke-width="30"/></g>
<g transform="translate(462 151)"><rect x="-128" y="-128" width="256" height="256" fill="url(#bed-grid)" stroke="#a3b4bb" stroke-width="3"/>
<rect x="-109.6" y="-109.6" width="219.2" height="219.2" fill="none" stroke="#acc3ce" stroke-dasharray="9 6" stroke-width="2"/>
<rect x="-140" y="-15" width="280" height="30" transform="rotate(-45)" fill="#ff895c"/></g></svg>
<figcaption><span>0° · blocked</span><span>45° · 40 layers</span></figcaption></figure>
<div class="rounds"><table class="run-matrix"><caption class="sr">FDM Placement 12 scores for both Hotend builds</caption>
<thead><tr><th scope="col">Hotend</th><th scope="col">One-piece slices</th><th scope="col">Correct refusals</th><th scope="col">Points</th></tr></thead>
<tbody>${rows}</tbody></table>
<p>Hotend rotated the 280 mm rail, a drilled strip and a flat link by 45° without resizing them. The 310 mm rod fits by itself. With room reserved for its brim and supports, the planner could not place it. That costs one point.</p></div>
</div>
<div class="rowend"><a href="${url}">Get the 12 designs and checker ↗</a><a href="${file}" download>Download results (JSON) ↓</a></div>
<details class="explain" id="placement-method"><summary>Reproduce the placement scores</summary>
<p>We designed these public cases to test specific failures. They include two orientations of the same rail. This small sample cannot predict first-print success. The development changes are separate from the v0.1.4 installer.</p>
<p>We repeated the comparison and saw the same decisions and layer counts for all 12 tasks. The downloads cover one run per build. See the <a href="https://github.com/andreyka/hotend/tree/${development.commit}/benchmarks/manufacturing">runner and measurement limits</a>.</p>
<p>Each build used the X2D profile, Generic PLA, Textured PEI and ${data.slicer}. Each successful slice contributed its actual rigid placement. All refusals counted as blocked. The independent checker awards one point for a valid placement or a provably impossible part correctly refused.</p>
<p>Download the <a href="${release.poses}" download>v0.1.4 poses</a> and <a href="${development.poses}" download>development poses</a>. In the <a href="${url}/tree/${data.revision}">tested dataset revision</a>, run <code>python3 verify.py poses-development.jsonl</code> or substitute the other filename. The checker needs Python 3.10 or newer.</p>
<p>The development build also estimated first-layer contact, checked for disconnected layers and compared model bounds with the prepared design. Those diagnostics earn no points. They cannot establish physical fit, support removal or adhesion.</p>
</details></section>`;
};
