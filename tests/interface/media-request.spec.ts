import { emptyStudio } from "./answers";
import { expect, expectDialogFits, expectTidy, languages, test, texts } from "./harness";

// As a run with the stand-in agent reports it: three stills ordered where one is usual.
const request = {
  id: 1, run_id: 1, title: "Short", stage: "assets", created_at: 1796752591,
  pieces: 3, clips: 0, usual_pieces: 1, usual_clips: 1, kinds: { image: 3 },
};
const asked = () => ({ ...emptyStudio(), pending_media_requests: [request], answer_media_request: null });

for (const language of languages) {
  test(`the question about more media than usual fits a small window (${language})`, async ({ desktop, page }) => {
    await page.setViewportSize({ width: 560, height: 620 });
    desktop.answer({ ...asked(), pending_media_requests: [{ ...request, title: "A very long title for a video about the spring campaign's second round" }] });
    await desktop.open("/", language);
    const copy = texts(language).mediaRequest;
    const dialog = page.getByRole("alertdialog", { name: copy.title });
    await expect(dialog).toBeVisible();
    // The counts by kind: three images.
    await expect(dialog.getByText(copy.kinds.image)).toBeVisible();
    await expect(dialog.locator("dd")).toHaveText(["3"]);
    await expectDialogFits(page);
    await expectTidy(page);
  });
}

test("keeping to the usual amount answers for this run and closes the question", async ({ desktop, page }) => {
  desktop.answer(asked());
  await desktop.open("/");
  const copy = texts("en").mediaRequest;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await dialog.getByRole("button", { name: copy.keepUsual }).click();
  await expect(dialog).toHaveCount(0);
  expect(desktop.called("answer_media_request")).toEqual([
    { workspaceId: 1, runId: 1, requestId: 1, answer: "usual", stopAsking: false },
  ]);
});

test("not asking again is only offered with making everything", async ({ desktop, page }) => {
  desktop.answer(asked());
  await desktop.open("/");
  const copy = texts("en").mediaRequest;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await dialog.getByLabel(copy.stopAsking).click();
  await expect(dialog.getByRole("button", { name: copy.keepUsual })).toHaveCount(0);
  await dialog.getByRole("button", { name: copy.makeAll }).click();
  await expect(dialog).toHaveCount(0);
  expect(desktop.called("answer_media_request")).toEqual([
    { workspaceId: 1, runId: 1, requestId: 1, answer: "all", stopAsking: true },
  ]);
});

test("deciding later sends no answer", async ({ desktop, page }) => {
  desktop.answer(asked());
  await desktop.open("/");
  const copy = texts("en").mediaRequest;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await dialog.getByRole("button", { name: copy.later }).click();
  await expect(dialog).toHaveCount(0);
  expect(desktop.called("answer_media_request")).toHaveLength(0);
});

test("an answer that fails says so and keeps the question open", async ({ desktop, page }) => {
  desktop.answer({ ...asked(), answer_media_request: () => { throw new Error("media_request_gone"); } });
  await desktop.open("/");
  const copy = texts("en").mediaRequest;
  const dialog = page.getByRole("alertdialog", { name: copy.title });
  await dialog.getByRole("button", { name: copy.makeAll }).click();
  await expect(dialog.getByText(copy.failed)).toBeVisible();
  await expect(dialog.getByRole("button", { name: copy.makeAll })).toBeEnabled();
});
