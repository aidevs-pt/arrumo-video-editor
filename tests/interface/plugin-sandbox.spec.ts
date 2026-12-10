import { emptyStudio } from "./answers";
import { expect, expectTidy, languages, test, texts } from "./harness";

const plugin = (sandbox?: object) => ({
  bundled: false, active: true,
  manifest: {
    schemaVersion: 20, id: "fixture", name: "Fixture", description: "A plugin for tests.",
    capabilities: { count: { name: "Count", description: "Counts." } },
    code: { backend: { component: "backend.wasm", ...(sandbox ? { sandbox } : {}) } },
  },
});
const address = "/settings?workspace=1&scope=app&section=plugins&plugin=fixture";

for (const language of languages) {
  test(`a plugin's page says what its code may use (${language})`, async ({ desktop, page }) => {
    desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ limits: { seconds: 30, scratchMiB: 256 }, store: {}, files: {} })],
      plugin_files: { bytes: 1572864, entries: 3 } });
    await desktop.open(address, language);
    const copy = texts(language).pluginDetail.sandbox;
    await expect(page.getByRole("heading", { name: copy.title })).toBeVisible();
    // The memory it did not ask for is the 16 MB every plugin gets.
    await expect(page.getByText(copy.limits.replace("{memory}", "16").replace("{seconds}", "30"))).toBeVisible();
    await expect(page.getByText(copy.store)).toBeVisible();
    await expect(page.getByText(copy.files.replace("{size}", "256"))).toBeVisible();
    const held = new Intl.NumberFormat(language, { maximumFractionDigits: 1 }).format(1.5) + " MB";
    await expect(page.getByText(texts(language).pluginDetail.files.holds.replace("{size}", held))).toBeVisible();
    await expectTidy(page);
  });
}

test("a plugin that asked for nothing more says nothing about it", async ({ desktop, page }) => {
  for (const sandbox of [undefined, {}]) {
    desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin(sandbox)] });
    await desktop.open(address);
    await expect(page.getByRole("heading", { name: texts("en").pluginDetail.adds })).toBeVisible();
    await expect(page.getByRole("heading", { name: texts("en").pluginDetail.sandbox.title })).toHaveCount(0);
  }
});

test("a plugin with only a store shows no limits line", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ store: {} })] });
  await desktop.open(address);
  const copy = texts("en").pluginDetail.sandbox;
  await expect(page.getByText(copy.store)).toBeVisible();
  await expect(page.getByText(/of memory/)).toHaveCount(0);
});

test("a plugin with only files shows their size and no limits line", async ({ desktop, page }) => {
  for (const [limits, size] of [[undefined, "64"], [{ scratchMiB: 8 }, "8"]] as const) {
    desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ files: {}, ...(limits ? { limits } : {}) })],
      plugin_files: { bytes: 0, entries: 0 } });
    await desktop.open(address);
    const copy = texts("en").pluginDetail.sandbox;
    await expect(page.getByText(copy.files.replace("{size}", size))).toBeVisible();
    await expect(page.getByText(/of memory/)).toHaveCount(0);
  }
});

test("a plugin's files are cleared only after asking, and then it holds none", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ files: {} })],
    plugin_files: { bytes: 2048, entries: 2 }, clear_plugin_files: { bytes: 0, entries: 0 } });
  await desktop.open(address);
  const copy = texts("en").pluginDetail.files;
  await expect(page.getByText(copy.holds.replace("{size}", "2 KB"))).toBeVisible();
  await page.getByRole("button", { name: copy.clear }).click();
  const asking = page.getByRole("alertdialog", { name: copy.confirmTitle.replace("{plugin}", "Fixture") });
  await expect(asking).toBeVisible();
  await asking.getByRole("button", { name: texts("en").pluginCatalog.cancel }).click();
  expect(desktop.called("clear_plugin_files")).toEqual([]);
  await page.getByRole("button", { name: copy.clear }).click();
  await asking.getByRole("button", { name: copy.clear }).click();
  await expect(page.getByText(copy.empty)).toBeVisible();
  expect(desktop.called("clear_plugin_files")).toEqual([{ pluginId: "fixture" }]);
  // Nothing left to clear, so nothing offers to.
  await expect(page.getByRole("button", { name: copy.clear })).toHaveCount(0);
});

test("files that could not be cleared say so and show what is left", async ({ desktop, page }) => {
  let held = { bytes: 4096, entries: 4 };
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ files: {} })],
    plugin_files: () => held,
    clear_plugin_files: () => { held = { bytes: 1024, entries: 1 }; throw new Error("plugin_files_clear_failed"); } });
  await desktop.open(address);
  const copy = texts("en").pluginDetail.files;
  await page.getByRole("button", { name: copy.clear }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: copy.clear }).click();
  const failed = page.getByRole("alertdialog", { name: copy.failedTitle.replace("{plugin}", "Fixture") });
  await expect(failed).toContainText(copy.failed);
  await failed.getByRole("button", { name: texts("en").pluginDetail.refusedOk }).click();
  await expect(page.getByText(copy.holds.replace("{size}", "1 KB"))).toBeVisible();
});

test("files that could not be measured can still be cleared", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ files: {} })],
    plugin_files: () => { throw new Error("plugin_files_failed"); } });
  await desktop.open(address);
  const copy = texts("en").pluginDetail.files;
  await expect(page.getByText(copy.unmeasured)).toBeVisible();
  await expect(page.getByRole("button", { name: copy.clear })).toBeVisible();
});
