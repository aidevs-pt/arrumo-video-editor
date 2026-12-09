import { emptyStudio } from "./answers";
import { expect, expectTidy, languages, test, texts } from "./harness";

const plugin = (code?: object) => ({
  bundled: true, active: true,
  manifest: {
    schemaVersion: 9, id: "fixture", name: "Fixture", description: "A plugin for tests.",
    capabilities: { echo: { name: "Echo", description: "Repeats." } },
    actions: [{ id: "plan-speech", label: "Plan speech", description: "Plans.", scope: "workspace" }],
    ...(code ? { code } : {}),
  },
});
const backend = { backend: { component: "backend.wasm" } };
const entry = (id: number, outcome: string, workspaceId: number | null, subject: string | null) => ({
  id, pluginId: "fixture", packageSha256: "0".repeat(64), workspaceId, kind: "call", subject, outcome,
  durationMs: 1600, bytesIn: 35, bytesOut: outcome === "answered" ? 38 : null, at: 1796827281,
});
const page_ = "/settings?workspace=1&scope=app&section=plugins&plugin=fixture";

for (const language of languages) {
  test(`a plugin's activity says what ran, where and how it ended (${language})`, async ({ desktop, page }) => {
    desktop.answer({
      ...emptyStudio(), list_plugin_catalog: [plugin(backend)],
      list_plugin_activity: [
        entry(4, "out_of_time", 1, "plan-speech"), entry(3, "answered", 9, "plan-speech"),
        entry(2, "out_of_work", null, null), entry(1, "a-kind-from-later", 1, "plan-speech"),
        entry(0, "out_of_disk", 1, "plan-speech"), entry(-1, "stopped", 1, "plan-speech"),
      ],
    });
    await desktop.open(page_, language);
    const copy = texts(language).pluginDetail.activity;
    await page.getByRole("tab", { name: copy.tab }).click();
    const rows = page.getByRole("tabpanel").getByRole("listitem");
    await expect(rows).toHaveCount(6);
    await expect(rows.nth(0)).toContainText("Plan speech");
    await expect(rows.nth(0)).toContainText(copy.outcomes.out_of_time);
    await expect(rows.nth(0)).toContainText("Studio");
    await expect(rows.nth(1)).toContainText(copy.outcomes.answered);
    await expect(rows.nth(1)).toContainText(copy.workspaceGone);
    await expect(rows.nth(2)).toContainText(copy.unnamed);
    await expect(rows.nth(2)).toContainText(copy.wholeApp);
    // An outcome this version does not know is shown as a failure, never as a success.
    await expect(rows.nth(3)).toContainText(copy.outcomes.failed);
    await expect(rows.nth(4)).toContainText(copy.outcomes.out_of_disk);
    await expect(rows.nth(5)).toContainText(copy.outcomes.stopped);
    expect(desktop.called("list_plugin_activity")).toEqual([{ pluginId: "fixture" }]);
    await expectTidy(page);
  });
}

test("a plugin whose code has not run says so", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin(backend)], list_plugin_activity: [] });
  await desktop.open(page_);
  const copy = texts("en").pluginDetail.activity;
  await page.getByRole("tab", { name: copy.tab }).click();
  await expect(page.getByText(copy.empty)).toBeVisible();
});

test("a plugin with no code of its own has no activity to show", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin()] });
  await desktop.open(page_);
  await expect(page.getByRole("tab", { name: texts("en").pluginDetail.actions })).toBeVisible();
  await expect(page.getByRole("tab", { name: texts("en").pluginDetail.activity.tab })).toHaveCount(0);
  expect(desktop.called("list_plugin_activity")).toEqual([]);
});
