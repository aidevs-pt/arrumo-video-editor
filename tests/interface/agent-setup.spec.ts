import { emptyStudio } from "./answers";
import { expect, expectTidy, languages, test, texts } from "./harness";

const connection = { program: "/opt/arrumo/arrumo-workspaces", server: "arrumo", appImage: false, version: "0.0.0" };
const ready = {
  pluginId: "mock-agent", label: "Mock Agent", available: true,
  skill: "current", skillPath: "/home/creator/.agents/skills/arrumo", server: "current", serverDetails: null,
};
const removed = { ...ready, skill: "missing", server: "missing" };

test("removing an agent's setup asks first, then tells the desktop app which agent", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), agent_connection: connection, agent_setups: [ready], remove_agent_setup: removed });
  await desktop.open("/settings?section=agent");
  const text = texts("en").settings;
  await expect(page.getByText(text.setupReady)).toBeVisible();

  await page.getByRole("button", { name: text.setupRemove }).click();
  const dialog = page.getByRole("alertdialog", { name: text.removeTitle.replace("{agent}", "Mock Agent") });
  await expect(dialog.getByText(text.removeDescription)).toBeVisible();
  expect(desktop.called("remove_agent_setup")).toHaveLength(0);

  await dialog.getByRole("button", { name: text.setupRemove }).click();
  await expect(page.getByText(text.removeDone.replace("{agent}", "Mock Agent"))).toBeVisible();
  expect(desktop.called("remove_agent_setup")).toEqual([{ pluginId: "mock-agent" }]);
  // Once removed, the row offers to set the agent up again and no longer to remove it.
  await expect(page.getByRole("button", { name: text.setupAction })).toBeVisible();
  await expect(page.getByRole("button", { name: text.setupRemove })).toHaveCount(0);
});

test("cancelling the question removes nothing", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), agent_connection: connection, agent_setups: [ready] });
  await desktop.open("/settings?section=agent");
  const { settings: text } = texts("en");
  await page.getByRole("button", { name: text.setupRemove }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  expect(desktop.called("remove_agent_setup")).toHaveLength(0);
});

for (const language of languages) {
  for (const width of [760, 1280]) {
    test(`the agent settings fit a ${width} px window (${language})`, async ({ desktop, page }) => {
      await page.setViewportSize({ width, height: 700 });
      desktop.answer({ ...emptyStudio(), agent_connection: connection, agent_setups: [ready, { ...removed, pluginId: "other", label: "Other Agent" }] });
      await desktop.open("/settings?section=agent", language);
      await expect(page.getByText(texts(language).settings.setupReady)).toBeVisible();
      await expectTidy(page);
    });
  }
}
