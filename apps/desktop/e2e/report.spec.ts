// The report of a print, in the browser against the real core: a finished simulated print of
// the cable box asks how it came out, the report is saved, and its summary shows. A simulated
// print proves nothing, so no offer to keep its sticking settings follows.
import { expect, test } from "./bridge";
import { FIRST_MESSAGE } from "./journey";

// The simulated printer runs 120 times faster than a real one.
test.use({ bridgeArgs: ["--script", "builtin:cable_box_demo", "--answer-dialogs-for-tests", "--time-scale", "120"] });

const MINUTE = 60_000;

test("a finished simulated print is reported, and offers no sticking settings to keep", async ({ app: page }) => {
  test.setTimeout(10 * MINUTE);

  const prompt = page.getByTestId("home-prompt");
  await prompt.fill(FIRST_MESSAGE);
  await prompt.press("Enter");
  await expect(page.getByTestId("conversation")).toContainText(FIRST_MESSAGE);
  await expect(page.getByTestId("run-caption")).toBeVisible({ timeout: 4 * MINUTE });

  await page.getByTestId("stage-prepare").click();
  await expect(page.getByTestId("prepare-panel")).toHaveAttribute("data-pieces", "2", { timeout: 2 * MINUTE });
  await expect(page.getByTestId("verdict-primary")).toHaveText("Slice");
  await page.getByTestId("verdict-primary").click();
  await expect(page.getByTestId("slice-time")).toBeVisible({ timeout: 2 * MINUTE });
  await expect(page.getByTestId("verdict-primary")).toHaveText("Review print");
  await page.getByTestId("verdict-primary").click();
  await expect(page.getByTestId("review-facts")).toBeVisible({ timeout: MINUTE });
  await expect(page.getByTestId("start-print")).toBeEnabled({ timeout: MINUTE });
  await page.getByTestId("start-print").click();
  await expect(page.getByTestId("outcome")).toHaveAttribute("data-status", "finished", { timeout: 5 * MINUTE });

  // The question shows under the finished job.
  const outcome = page.getByTestId("outcome");
  const form = outcome.getByTestId("report-form");
  await expect(form).toBeVisible();
  await expect(outcome.getByTestId("report-summary")).toHaveCount(0);
  await form.getByTestId("report-outcome-fine").click();
  await expect(form.getByTestId("report-send")).toBeEnabled();
  await form.getByTestId("report-send").click();

  // The report is saved: its summary replaces the form, and says nothing was printed.
  const summary = outcome.getByTestId("report-summary");
  await expect(summary).toBeVisible({ timeout: MINUTE });
  await expect(summary.getByTestId("report-summary-outcome")).toContainText("Printed fine");
  await expect(summary).toContainText("On the simulated printer: nothing was printed.");
  await expect(outcome.getByTestId("report-form")).toHaveCount(0);
  // A simulated print proves no sticking settings: nothing to keep is offered.
  await expect(page.getByTestId("baseline-offer")).toHaveCount(0);
  await expect(page.getByTestId("baseline-keep")).toHaveCount(0);
});
