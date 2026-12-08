import { emptyStudio } from "./answers";
import { expect, expectDialogFits, expectTidy, languages, test, texts } from "./harness";

const NOTES = "### Fixed\n- **Exports** no longer stop when a clip has no sound\n- The copy offer fits small windows\n### Changed\n- Agents are set up without a click";
const update = {
  version: "0.2.3", currentVersion: "0.2.1", notes: NOTES,
  history: [
    { version: "0.2.3", date: "2026-12-09", preview: true, notes: NOTES },
    { version: "0.2.2", date: "2026-12-08", preview: true, notes: "### Fixed\n- A stopped run no longer starts its agent again" },
  ],
};

for (const language of languages) {
  test(`an offered update shows each version's notes and fits a small window (${language})`, async ({ desktop, page }) => {
    await page.setViewportSize({ width: 560, height: 600 });
    desktop.answer(emptyStudio());
    await desktop.open("/", language);
    await desktop.emit("update-available", update);
    const copy = texts(language).updates;
    const dialog = page.getByRole("alertdialog", { name: copy.title.replace("{version}", "0.2.3") });
    await expect(dialog).toBeVisible();
    for (const version of ["0.2.3", "0.2.2"]) {
      await expect(dialog.getByRole("region", { name: copy.version.replace("{version}", version) })).toBeVisible();
    }
    await expect(dialog.getByText("Agents are set up without a click")).toBeVisible();
    await expectDialogFits(page);
    await expectTidy(page);
  });
}

for (const [choice, now] of [["onQuit", false], ["now", true]] as const) {
  test(`installing ${now ? "now" : "on quit"} tells the desktop app and confirms`, async ({ desktop, page }) => {
    desktop.answer({ ...emptyStudio(), install_update: null });
    await desktop.open("/");
    await desktop.emit("update-available", update);
    const copy = texts("en").updates;
    const dialog = page.getByRole("alertdialog", { name: copy.title.replace("{version}", "0.2.3") });
    await dialog.getByRole("button", { name: copy[choice], exact: true }).click();
    await expect(dialog.getByText(copy.scheduled)).toBeVisible();
    expect(desktop.called("install_update")).toEqual([{ now }]);
    await dialog.getByRole("button", { name: copy.done }).click();
    await expect(dialog).toHaveCount(0);
  });
}

test("an update that can't be installed says so and can be tried again", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), install_update: () => { throw new Error("update_failed"); } });
  await desktop.open("/");
  await desktop.emit("update-available", update);
  const copy = texts("en").updates;
  const dialog = page.getByRole("alertdialog", { name: copy.title.replace("{version}", "0.2.3") });
  await dialog.getByRole("button", { name: copy.now, exact: true }).click();
  await expect(dialog.getByText(copy.failed)).toBeVisible();
  await expect(dialog.getByRole("button", { name: copy.now, exact: true })).toBeEnabled();
});

test("launch dialogs take turns: the copy offer, then the update, then the announcement", async ({ desktop, page }) => {
  desktop.answer({
    ...emptyStudio(),
    stable_copy_offer: { workspaces: ["Studio"] },
    decline_stable_copy: null,
    pending_announcement: { id: "2026-12-beta", text: { en: "The beta is a separate app now.", es: "La beta es ahora una aplicación aparte." }, link: null },
    dismiss_announcement: null,
  });
  await desktop.open("/");
  await desktop.emit("update-available", update);
  const { stableCopy, updates, announcements } = texts("en");

  // One at a time, the most important first.
  await expect(page.getByRole("alertdialog")).toHaveCount(1);
  const offer = page.getByRole("alertdialog", { name: stableCopy.title });
  await offer.getByRole("button", { name: stableCopy.skip }).click();

  const updating = page.getByRole("alertdialog", { name: updates.title.replace("{version}", "0.2.3") });
  await expect(updating).toBeVisible();
  await expect(page.getByRole("alertdialog")).toHaveCount(1);
  await updating.getByRole("button", { name: updates.later }).click();

  const announcement = page.getByRole("alertdialog", { name: announcements.title });
  await expect(announcement.getByText("The beta is a separate app now.")).toBeVisible();
  await announcement.getByRole("button", { name: announcements.close }).click();
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  expect(desktop.called("dismiss_announcement")).toEqual([{ id: "2026-12-beta" }]);
  expect(desktop.called("install_update")).toHaveLength(0);
});
