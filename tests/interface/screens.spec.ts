import { emptyStudio } from "./answers";
import { expect, test, texts } from "./harness";

// A few screens compared as pictures. Languages and window sizes are checked by structure in the
// other tests, so the repository holds few images.
for (const scheme of ["light", "dark"] as const) {
  test.describe(scheme, () => {
    test.use({ colorScheme: scheme });

    test(`an empty workspace's home (${scheme})`, async ({ desktop, page }) => {
      desktop.answer(emptyStudio());
      await desktop.open("/");
      await expect(page.getByText(texts("en").dashboard.nothingWaiting)).toBeVisible();
      await expect(page).toHaveScreenshot(`home-${scheme}.png`);
    });

    test(`the general settings (${scheme})`, async ({ desktop, page }) => {
      desktop.answer(emptyStudio());
      await desktop.open("/settings");
      await expect(page.getByRole("heading", { name: texts("en").settings.general }).first()).toBeVisible();
      await expect(page).toHaveScreenshot(`settings-${scheme}.png`);
    });
  });
}
