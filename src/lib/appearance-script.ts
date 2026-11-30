// Kept out of the client provider's module: a server component that imports a value from a
// "use client" module receives a client reference, not the string.

export const appearanceStorageKey = "arrumo:appearance";

/** Runs before hydration so the first paint already uses the saved theme, motion and density choice, and
 * marks the platform: macOS styles scrollbars only through WebKit pseudo-elements, and the Linux
 * web view repaints the page for every canvas frame and draws no backdrop blur. */
export const appearanceScript = `try{var p=navigator.platform||navigator.userAgent;var o=/Mac/.test(p)?"mac":/Win/.test(p)?"windows":/Linux/.test(p)?"linux":"";if(o)document.documentElement.dataset.platform=o}catch(e){}try{var a=JSON.parse(localStorage.getItem("${appearanceStorageKey}")||"{}"),d=document.documentElement,m=matchMedia("(prefers-color-scheme: dark)").matches;if(a.theme==="dark"||(a.theme!=="light"&&m))d.classList.add("dark");if(a.motion==="reduce"||(a.motion!=="full"&&matchMedia("(prefers-reduced-motion: reduce)").matches))d.dataset.reduceMotion="";if(a.density==="compact")d.dataset.density="compact"}catch(e){}`;
