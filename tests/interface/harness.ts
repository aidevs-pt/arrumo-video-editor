import { test as base, expect, type Page } from "@playwright/test";
import en from "../../locales/en.json";
import es from "../../locales/es.json";
import pt from "../../locales/pt.json";
import type { LocaleMessages } from "../../src/lib/locales";

type Arguments = Record<string, unknown>;
/** What a command answers: a value, or a function of the call's arguments. A function that throws
 * makes the command fail in the app with that message. */
export type Answer = unknown | ((args: Arguments) => unknown);
export type Language = "en" | "es" | "pt";

/** The desktop layer as the interface sees it, with every answer scripted by the test. */
export class Desktop {
  /** Every command the interface sent, in order. */
  readonly calls: { command: string; args: Arguments }[] = [];
  /** What went wrong without the test asking for it. Checked when the test ends. */
  readonly problems: string[] = [];
  private readonly answers = new Map<string, Answer>();

  constructor(private readonly page: Page) {}

  /** Sets what commands answer from now on. Later calls replace earlier ones by command. */
  answer(answers: Record<string, Answer>) {
    for (const [command, answer] of Object.entries(answers)) this.answers.set(command, answer);
    return this;
  }

  /** The arguments of every call to a command so far. */
  called(command: string) {
    return this.calls.filter((call) => call.command === command).map((call) => call.args);
  }

  /** Sends an event to the interface, as the desktop app does. */
  async emit(event: string, payload: unknown) {
    await this.page.evaluate(([event, payload]) => {
      (window as unknown as { __arrumoEmit(event: string, payload: unknown): void }).__arrumoEmit(event as string, payload);
    }, [event, payload] as const);
  }

  /** Opens a screen in a language and waits for the launch face to leave. The theme is the
   * system's, which a test sets with `colorScheme`. */
  async open(path: string, language: Language = "en") {
    await this.page.addInitScript((language) => {
      try { localStorage.setItem("arrumo-locale", language); } catch {}
    }, language);
    await this.page.goto(path);
    await this.page.evaluate(() => document.fonts.ready);
    // The launch face covers the app for about a second and a half after it opens.
    await expect(this.page.locator("#arrumo-launch")).toBeHidden();
  }

  /** @internal */
  respond(command: string, args: Arguments) {
    this.calls.push({ command, args });
    if (!this.answers.has(command)) {
      this.problems.push(`The interface called "${command}", which the test gives no answer for`);
      return { error: `No scripted answer for ${command}` };
    }
    const answer = this.answers.get(command);
    try {
      return { value: typeof answer === "function" ? (answer as (args: Arguments) => unknown)(args) : answer };
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  }
}

/** Replaces what the desktop app puts on the page. Runs in the browser before the app's code. */
function desktopLayer() {
  type Bridge = (command: string, args: unknown) => Promise<{ value?: unknown; error?: string }>;
  const callbacks = new Map<number, (data: unknown) => void>();
  const listeners = new Map<string, number[]>();
  let next = 1;
  const global = window as unknown as Record<string, unknown>;
  global.isTauri = true;
  global.__arrumoEmit = (event: string, payload: unknown) => {
    for (const id of listeners.get(event) ?? []) callbacks.get(id)?.({ event, id, payload });
  };
  global.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener(_event: string, id: number) { callbacks.delete(id); } };
  global.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback(callback: (data: unknown) => void) {
      const id = next++;
      callbacks.set(id, callback);
      return id;
    },
    unregisterCallback(id: number) { callbacks.delete(id); },
    convertFileSrc: (path: string, protocol = "asset") => `/__${protocol}__/${encodeURIComponent(path)}`,
    async invoke(command: string, args: Record<string, unknown> = {}) {
      if (command === "plugin:event|listen") {
        const { event, handler } = args as { event: string; handler: number };
        listeners.set(event, [...(listeners.get(event) ?? []), handler]);
        return handler;
      }
      if (command === "plugin:event|unlisten") {
        const { event, eventId } = args as { event: string; eventId: number };
        listeners.set(event, (listeners.get(event) ?? []).filter((id) => id !== eventId));
        return null;
      }
      const answer = await (global.__arrumoDesktop as Bridge)(command, JSON.parse(JSON.stringify(args)));
      if (answer.error !== undefined) throw answer.error;
      return answer.value ?? null;
    },
  };
}

export const test = base.extend<{ desktop: Desktop }>({
  desktop: async ({ page, baseURL }, use) => {
    const desktop = new Desktop(page);
    await page.exposeBinding("__arrumoDesktop", (_source, command: string, args: Arguments) => desktop.respond(command, args));
    await page.addInitScript(desktopLayer);
    await page.clock.setFixedTime(new Date("2026-01-15T10:00:00Z"));
    page.on("pageerror", (error) => desktop.problems.push(`The page threw: ${error.message}`));
    page.on("console", (message) => {
      if (message.type() === "error") desktop.problems.push(`The console reported: ${message.text()}`);
    });
    // Nothing a screen shows may come from outside this machine.
    await page.route((url) => !url.href.startsWith(baseURL!), (route) => {
      desktop.problems.push(`The page asked for ${route.request().url()}`);
      return route.abort();
    });
    await use(desktop);
    expect(desktop.problems, "Problems the test did not expect").toEqual([]);
  },
});

/** The app's own texts in a language, so tests never repeat them. */
export function texts(language: Language): LocaleMessages {
  return { en, es, pt }[language] as LocaleMessages;
}

export const languages: Language[] = ["en", "es", "pt"];

/** Fails when the page scrolls sideways or shows a placeholder nobody filled in. */
export async function expectTidy(page: Page) {
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflow, "The page is wider than its window").toBeLessThanOrEqual(0);
  const text = await page.locator("body").innerText();
  expect(text.match(/\{[a-z][A-Za-z]*\}/g) ?? [], "Placeholders left in the text").toEqual([]);
}

/** Fails when a dialog doesn't fit its window or its content is cut sideways. */
export async function expectDialogFits(page: Page) {
  const dialog = page.getByRole("alertdialog").or(page.getByRole("dialog")).first();
  await expect(dialog).toBeVisible();
  const { box, cut } = await dialog.evaluate((element) => {
    const box = element.getBoundingClientRect();
    return {
      box: { left: box.left, right: box.right, top: box.top, bottom: box.bottom },
      cut: element.scrollWidth - element.clientWidth,
    };
  });
  const view = page.viewportSize()!;
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.top).toBeGreaterThanOrEqual(0);
  expect(box.right).toBeLessThanOrEqual(view.width);
  expect(box.bottom).toBeLessThanOrEqual(view.height);
  expect(cut, "The dialog scrolls sideways").toBeLessThanOrEqual(0);
}

export { expect };
