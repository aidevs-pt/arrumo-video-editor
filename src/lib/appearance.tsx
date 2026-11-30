"use client";

import { MotionConfig } from "motion/react";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { appearanceStorageKey } from "./appearance-script";

export type ThemePreference = "system" | "light" | "dark";
export type MotionPreference = "system" | "reduce" | "full";
export type DensityPreference = "comfortable" | "compact";
type Appearance = {
  theme: ThemePreference;
  motion: MotionPreference;
  density: DensityPreference;
  systemReducesMotion: boolean;
  /** The theme in effect, after following the system. */
  dark: boolean;
  setTheme: (theme: ThemePreference) => void;
  setMotion: (motion: MotionPreference) => void;
  setDensity: (density: DensityPreference) => void;
};

const storageKey = appearanceStorageKey;
/** The sidebar colours, painted behind the page so the native window and title bar follow the theme. */
const lightSidebar = "#2337b4";
const darkSidebar = "#0f1b45";
const Context = createContext<Appearance | null>(null);

type Preferences = { theme: ThemePreference; motion: MotionPreference; density: DensityPreference };

function read(): Preferences {
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) ?? "{}");
    return {
      theme: saved.theme === "light" || saved.theme === "dark" ? saved.theme : "system",
      motion: saved.motion === "reduce" || saved.motion === "full" ? saved.motion : "system",
      density: saved.density === "compact" ? "compact" : "comfortable",
    };
  } catch {
    return { theme: "system", motion: "system", density: "comfortable" };
  }
}

function useMediaQuery(query: string) {
  const [matches, setMatches] = useState(false);
  useEffect(() => {
    const media = matchMedia(query);
    const update = () => setMatches(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [query]);
  return matches;
}

export function AppearanceProvider({ children }: { children: ReactNode }) {
  const [preferences, setPreferences] = useState<Preferences>({ theme: "system", motion: "system", density: "comfortable" });
  const systemDark = useMediaQuery("(prefers-color-scheme: dark)");
  const systemReducesMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const dark = preferences.theme === "dark" || (preferences.theme === "system" && systemDark);
  const reduce = preferences.motion === "reduce" || (preferences.motion === "system" && systemReducesMotion);

  useEffect(() => { setPreferences(read()); setLoaded(true); }, []);
  useEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("dark", dark);
    if (reduce) root.dataset.reduceMotion = "";
    else delete root.dataset.reduceMotion;
  }, [dark, reduce]);
  // Waits for the saved choice so the pre-hydration attribute isn't removed for a frame.
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    if (!loaded) return;
    if (preferences.density === "compact") document.documentElement.dataset.density = "compact";
    else delete document.documentElement.dataset.density;
  }, [loaded, preferences.density]);
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    import("@tauri-apps/api/window").then(({ getCurrentWindow }) => {
      const current = getCurrentWindow();
      return Promise.all([
        current.setTheme(preferences.theme === "system" ? null : preferences.theme),
        current.setBackgroundColor(dark ? darkSidebar : lightSidebar),
      ]);
    }).catch(() => {});
  }, [dark, preferences.theme]);

  function update(change: Partial<typeof preferences>) {
    setPreferences((current) => {
      const next = { ...current, ...change };
      try { localStorage.setItem(storageKey, JSON.stringify(next)); } catch {}
      return next;
    });
  }

  return (
    <Context.Provider value={{
      ...preferences, systemReducesMotion, dark,
      setTheme: (theme) => update({ theme }), setMotion: (motion) => update({ motion }),
      setDensity: (density) => update({ density }),
    }}>
      <MotionConfig reducedMotion={reduce ? "always" : "never"}>{children}</MotionConfig>
    </Context.Provider>
  );
}

export function useAppearance() {
  const value = useContext(Context);
  if (!value) throw new Error("AppearanceProvider is missing");
  return value;
}
