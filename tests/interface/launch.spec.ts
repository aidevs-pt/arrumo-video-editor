import { emptyStudio } from "./answers";
import { expect, expectDialogFits, expectTidy, languages, test, texts } from "./harness";

test("a quiet launch opens the workspace with no dialog", async ({ desktop, page }) => {
  desktop.answer(emptyStudio());
  await desktop.open("/");
  await expect(page.getByText(texts("en").dashboard.nothingWaiting)).toBeVisible();
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await expectTidy(page);
});

const LONG = "Client work for the spring campaign, second round, with every late change from the review";

for (const language of languages) {
  test(`the beta's offer to copy the stable app's work fits its window (${language})`, async ({ desktop, page }) => {
    await page.setViewportSize({ width: 720, height: 560 });
    desktop.answer({ ...emptyStudio(), stable_copy_offer: { workspaces: [LONG, "Studio"] } });
    await desktop.open("/", language);
    const copy = texts(language).stableCopy;
    await expect(page.getByRole("alertdialog", { name: copy.title })).toBeVisible();
    await expect(page.getByText(LONG)).toBeVisible();
    await expectDialogFits(page);
    await expectTidy(page);
  });
}

test("declining the copy tells the desktop app once and closes the offer", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), stable_copy_offer: { workspaces: ["Studio"] }, decline_stable_copy: null });
  await desktop.open("/");
  const copy = texts("en").stableCopy;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await expect(dialog).toBeVisible();

  // The dialog takes the keyboard when it opens, on its first choice, and keeps it.
  await expect(dialog.getByRole("button", { name: copy.skip })).toBeFocused();
  for (let press = 0; press < 4; press++) {
    await page.keyboard.press("Tab");
    expect(await dialog.evaluate((element) => element.contains(document.activeElement))).toBe(true);
  }

  await dialog.getByRole("button", { name: copy.skip }).click();
  await expect(dialog).toHaveCount(0);
  expect(desktop.called("decline_stable_copy")).toHaveLength(1);
  expect(desktop.called("copy_from_stable")).toHaveLength(0);
});

test("a copy that fails says so and leaves both choices", async ({ desktop, page }) => {
  desktop.answer({
    ...emptyStudio(),
    stable_copy_offer: { workspaces: ["Studio"] },
    copy_from_stable: () => { throw new Error("The disk is full"); },
  });
  await desktop.open("/");
  const copy = texts("en").stableCopy;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await dialog.getByRole("button", { name: copy.copy }).click();
  await expect(dialog.getByText(copy.failed)).toBeVisible();
  await expect(dialog.getByRole("button", { name: copy.skip })).toBeEnabled();
  await expect(dialog.getByRole("button", { name: copy.copy })).toBeEnabled();
  expect(desktop.called("restart_to_restore")).toHaveLength(0);
});

test("a launch dialog with a single button gives it the keyboard", async ({ desktop, page }) => {
  desktop.answer({ ...emptyStudio(), media_tools_status: { ffmpeg: false, ffprobe: true } });
  await desktop.open("/");
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("button").first()).toBeFocused();
});
