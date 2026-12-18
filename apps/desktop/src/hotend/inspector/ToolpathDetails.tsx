import type { ToolpathAssessment } from "@/lib/core";
import { area, plain } from "../format";
import { S } from "../strings";

const words = S.prepare.paths;
const dimensions = (axes: number[]) => axes.map((value) => plain(value)).join(" × ") + " mm";

/** Evidence from a current real slice. Unknown quantities never read as passing checks. */
export function ToolpathDetails({ paths, comparison }: { paths: ToolpathAssessment; comparison?: string | undefined }) {
  const contact = paths.first_layer_contact_mm2;
  const patches = paths.first_layer_islands;
  const islands = paths.unsupported_islands;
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
