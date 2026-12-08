import { test } from "./harness";
import { emptyStudio } from "./answers";

for (const path of (process.env.DISCOVER ?? "").split(",").filter(Boolean)) {
  test(`discover ${path}`, async ({ desktop, page }) => {
    desktop.answer(emptyStudio());
    await desktop.open(path);
    await page.waitForTimeout(2500);
    console.log(path, "\n  ", desktop.problems.join("\n   "), "\n  text:", (await page.locator("body").innerText()).replace(/\s+/g, " ").slice(0, 300));
    desktop.problems.length = 0;
  });
}
