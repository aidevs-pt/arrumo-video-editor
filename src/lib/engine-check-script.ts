// Plain ES5 in the page head, so it still runs when the bundle cannot. The window runs on the system's
// web engine (Safari's on macOS, WebKitGTK on Linux). When that engine cannot parse one of the app's
// scripts, React still starts but the page never renders, and the window stays blank. A parse error
// before the app is ready covers the window with how to update instead. The cover sits outside
// React's markup, so React leaves it in place when it hydrates. JSON errors are a script reading
// bad data, not an engine too old to parse it.

const text = {
  en: ["Arrumo needs a newer web engine", "Update Safari or macOS in Software Update, then open Arrumo again.", "Update your system's packages, then open Arrumo again."],
  es: ["Arrumo necesita un motor web más reciente", "Actualiza Safari o macOS en Actualización de software y vuelve a abrir Arrumo.", "Actualiza los paquetes del sistema y vuelve a abrir Arrumo."],
  pt: ["O Arrumo precisa de um motor web mais recente", "Atualize o Safari ou o macOS em Atualização de software e volte a abrir o Arrumo.", "Atualize os pacotes do sistema e volte a abrir o Arrumo."],
};

export const engineCheckScript = `(function(){var d=document.documentElement,t=${JSON.stringify(text)};function show(){if(d.dataset.engineOutdated!==undefined)return;d.dataset.engineOutdated="";function paint(){var l=String(navigator.language||"en").slice(0,2),m=t[l]||t.en,mac=/Mac/.test(navigator.platform||navigator.userAgent),dark=matchMedia("(prefers-color-scheme: dark)").matches,c=document.createElement("div"),w=document.createElement("div"),h=document.createElement("h1"),p=document.createElement("p");h.textContent=m[0];p.textContent=mac?m[1]:m[2];c.setAttribute("role","alert");c.setAttribute("style","position:fixed;inset:0;z-index:2147483647;display:flex;align-items:center;justify-content:center;padding:48px;background:"+(dark?"#0b1530":"#f4f7fd")+";color:"+(dark?"#e8eefc":"#0b1530")+";font:16px/1.5 -apple-system,system-ui,sans-serif");w.setAttribute("style","max-width:520px");h.setAttribute("style","margin:0 0 12px;font:700 24px/1.25 -apple-system,system-ui,sans-serif");p.setAttribute("style","margin:0");w.appendChild(h);w.appendChild(p);c.appendChild(w);document.body.appendChild(c)}if(document.body)paint();else addEventListener("DOMContentLoaded",paint)}addEventListener("error",function(e){if(d.dataset.appReady!==undefined)return;var x=e.error,s=String(e.message||"")+(x&&x.message||"");if((x&&x.name==="SyntaxError"||/SyntaxError/.test(s))&&!/JSON/.test(s))show()})})()`;
