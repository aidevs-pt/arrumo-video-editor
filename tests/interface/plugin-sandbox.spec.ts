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
    desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ limits: { seconds: 30, scratchMiB: 256 }, store: {}, files: {} })] });
    await desktop.open(address, language);
    const copy = texts(language).pluginDetail.sandbox;
    await expect(page.getByRole("heading", { name: copy.title })).toBeVisible();
    // The memory it did not ask for is the 16 MB every plugin gets.
    await expect(page.getByText(copy.limits.replace("{memory}", "16").replace("{seconds}", "30"))).toBeVisible();
    await expect(page.getByText(copy.store)).toBeVisible();
    await expect(page.getByText(copy.files.replace("{size}", "256"))).toBeVisible();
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
    desktop.answer({ ...emptyStudio(), list_plugin_catalog: [plugin({ files: {}, ...(limits ? { limits } : {}) })] });
    await desktop.open(address);
    const copy = texts("en").pluginDetail.sandbox;
    await expect(page.getByText(copy.files.replace("{size}", size))).toBeVisible();
    await expect(page.getByText(/of memory/)).toHaveCount(0);
  }
});
