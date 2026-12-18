import type { FilamentUse, ToolpathAssessment } from "@/lib/core";
import { area, plain } from "../format";
import { S } from "../strings";

const words = S.prepare.paths;
const dimensions = (axes: number[]) => axes.map((value) => plain(value)).join(" × ") + " mm";

// One material lets the slicer's own mass per metre stand in for density.
// Keep the measured length alone when the spool split is unknown.
function supportUse(mm: number, filament: FilamentUse[]) {
  const length = mm >= 1000 ? `${plain(mm / 1000, 3)} m` : `${plain(mm)} mm`;
  const spool = filament.length === 1 ? filament[0] : undefined;
  if (!spool || mm <= 0 || !Number.isFinite(spool.grams) || spool.grams <= 0) return length;
  const share = mm / (1000 * spool.metres);
  if (!(share > 0 && share <= 1)) return length;
  const grams = share * spool.grams;
  const mass = grams < 0.01 ? "<0.01" : plain(grams);
  const percent = share < 0.001 ? "<0.1" : plain(100 * share, 1);
  return `${mass} g · ${percent}% · ${length}`;
}

/** Evidence from a current real slice. Unknown quantities never read as passing checks. */
export function ToolpathDetails({ paths, comparison, filament = [] }: {
  paths: ToolpathAssessment;
  comparison?: string | undefined;
  filament?: FilamentUse[];
}) {
  const contact = paths.first_layer_contact_mm2;
  const patches = paths.first_layer_islands;
  const islands = paths.unsupported_islands;
  const support = paths.support_filament_mm;
  return (
    <details className="t-caption space-y-1 py-1 text-app-text-2" data-testid="toolpath-details">
      <summary className="t-ui-strong text-app-text">{words.title}</summary>
      {comparison ? (
        <div className="space-y-1 py-1" data-testid="orientation-comparison">
          <p className="t-ui-strong text-app-text">{words.comparison}</p>
          <p className="num">{comparison}</p>
        </div>
      ) : null}
      <p>{words.scope}</p>
      <dl className="num space-y-1">
        <div>
          <dt>{words.contact}</dt>
          <dd className="text-app-text">
            {contact !== null && patches !== null ? words.patches(area(contact), patches) : words.unknown}
          </dd>
        </div>
        {paths.smallest_island_mm2 !== null && patches !== null && patches > 1 ? (
          <div><dt>{words.smallest}</dt><dd>{area(paths.smallest_island_mm2)}</dd></div>
        ) : null}
        {paths.islands_without_brim !== null ? (
          <div><dt>{words.brim}</dt><dd>{paths.islands_without_brim}</dd></div>
        ) : null}
        {support != null ? (
          <div>
            <dt>{words.supportFilament}</dt>
            <dd className="text-app-text">{supportUse(support, filament)}</dd>
          </div>
        ) : null}
        <div>
          <dt>{words.unsupported}</dt>
          <dd className="text-app-text">
            {islands === null ? words.unknown : words.islands(islands, paths.first_unsupported_layer)}
          </dd>
        </div>
        {paths.planned_size_mm ? <div><dt>{words.planned}</dt><dd>{dimensions(paths.planned_size_mm)}</dd></div> : null}
        <div>
          <dt>{words.sliced}</dt>
          <dd className="text-app-text">{paths.model_size_mm ? dimensions(paths.model_size_mm) : words.unknown}</dd>
        </div>
        {paths.pieces_expected > 0 ? (
          <div>
            <dt>{words.compared(paths.pieces_compared, paths.pieces_expected)}</dt>
            <dd>{paths.max_size_delta_mm ? paths.max_size_delta_mm.map((n) => plain(n)).join(" / ") + " mm" : words.unknown}</dd>
          </div>
        ) : null}
        {paths.max_position_delta_mm !== null ? (
          <div><dt>{words.shift}</dt><dd>{plain(paths.max_position_delta_mm)} mm</dd></div>
        ) : null}
      </dl>
    </details>
  );
}
