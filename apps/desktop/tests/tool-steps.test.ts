// Every tool the assistant can be offered has a step line of its own in the window. The
// names are read from the core's own list of every tool (`ALL_TOOLS` in
// crates/hotend-core/src/gateway/tools.rs), which the core's test keeps equal to its
// registry, the research tool and the web tools. A tool added to the core without a line
// here fails this test instead of showing as the neutral catch-all.
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

import type { RunEvent } from "@/lib/core";
import { finishedSteps, reduceRun, startRun, workLine } from "@/hotend/run";
import { S } from "@/hotend/strings";

const TOOLS_RS = join(import.meta.dirname, "../../../crates/hotend-core/src/gateway/tools.rs");

function coreToolNames(): string[] {
  const source = readFileSync(TOOLS_RS, "utf8");
  const table = /const ALL_TOOLS: \[\(&str, bool\); (\d+)\] = \[([\s\S]*?)\];/.exec(source);
  if (!table) throw new Error(`ALL_TOOLS not found in ${TOOLS_RS}`);
  const [, length = "", body = ""] = table;
  const names = [...body.matchAll(/\("([a-z_]+)",\s*(?:true|false)\)/g)].map((match) => match[1] ?? "");
  // The table's declared length guards the reading itself.
  expect(names).toHaveLength(Number(length));
  return names;
}

const agent = (event: Record<string, string | number | boolean>): RunEvent => ({ kind: "agent", event });

describe("the step lines of the assistant's tools", () => {
  const names = coreToolNames();

  it("reads the core's full tool list", () => {
    expect(names.length).toBeGreaterThanOrEqual(17);
    expect(names).toContain("write_model_code");
    expect(names).toContain("web_search");
  });

  it.each(names)("%s has a live line and a finished line of its own", (name) => {
    const run = reduceRun(startRun("r1", "p1"), agent({ type: "tool_start", name, tool_call_id: "c1" }));
    expect(workLine(run)).not.toBe(S.work.other);
    for (const ok of [true, false]) {
      const ended = reduceRun(run, agent({ type: "tool_end", name, tool_call_id: "c1", ok, summary: "", images: 0 }));
      const [step] = finishedSteps(ended);
      expect(step?.text).toBeTruthy();
      expect(step?.text).not.toBe(S.steps.other);
      // Plain words: never the tool's own name.
      expect(step?.text).not.toMatch(/[a-z]_[a-z]/);
    }
  });
});
