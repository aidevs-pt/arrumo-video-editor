//! Checks the system's web engine at launch. The window runs on Safari's engine on macOS, WebKitGTK
//! on Linux and WebView2 on Windows. Below the floor the build targets (Safari 15.4, the matching
//! WebKitGTK 2.36, Chromium 111) styles don't apply and scripts may not parse, so the app looks
//! broken without saying why. A native dialog explains how to update, or opens the app anyway.

use tauri::AppHandle;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Engine {
    /// The WebKit framework's bundle version, such as `17613.3.9.1.16`: the leading digits name the
    /// macOS release, the rest is the WebKit version (613.3.9).
    Safari,
    WebKitGtk,
    WebView2,
}

const ENGINE: Engine = if cfg!(target_os = "macos") {
    Engine::Safari
} else if cfg!(windows) {
    Engine::WebView2
} else {
    Engine::WebKitGtk
};

fn numbers(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map_while(|part| part.trim().parse().ok())
        .collect()
}

/// False only when the version is known and below the floor. An unreadable version passes, so a
/// change in how it's reported never locks anyone out.
fn supported(engine: Engine, version: &str) -> bool {
    let mut found = numbers(version);
    if found.is_empty() {
        return true;
    }
    let floor: &[u64] = match engine {
        Engine::Safari => {
            found[0] %= 1000;
            &[613, 1, 17]
        }
        Engine::WebKitGtk => &[2, 36],
        Engine::WebView2 => &[111],
    };
    found.as_slice() >= floor
}

fn text(locale: &str, engine: Engine) -> (&'static str, &'static str, &'static str, &'static str) {
    let language = locale.get(..2).unwrap_or("en");
    let (title, quit, open) = match language {
        "es" => (
            "Arrumo necesita un motor web más reciente",
            "Salir",
            "Abrir igualmente",
        ),
        "pt" => (
            "O Arrumo precisa de um motor web mais recente",
            "Sair",
            "Abrir mesmo assim",
        ),
        _ => ("Arrumo needs a newer web engine", "Quit", "Open anyway"),
    };
    let body = match (language, engine) {
        ("es", Engine::Safari) => {
            "Arrumo necesita Safari 15.4 o posterior. Actualiza Safari o macOS en Actualización de software y vuelve a abrir Arrumo."
        }
        ("es", Engine::WebKitGtk) => {
            "Arrumo necesita WebKitGTK 2.36 o posterior. Actualiza los paquetes del sistema y vuelve a abrir Arrumo."
        }
        ("es", Engine::WebView2) => {
            "Arrumo necesita Microsoft Edge WebView2 111 o posterior. Actualiza Windows o instala WebView2 y vuelve a abrir Arrumo."
        }
        ("pt", Engine::Safari) => {
            "O Arrumo precisa do Safari 15.4 ou posterior. Atualize o Safari ou o macOS em Atualização de software e volte a abrir o Arrumo."
        }
        ("pt", Engine::WebKitGtk) => {
            "O Arrumo precisa do WebKitGTK 2.36 ou posterior. Atualize os pacotes do sistema e volte a abrir o Arrumo."
        }
        ("pt", Engine::WebView2) => {
            "O Arrumo precisa do Microsoft Edge WebView2 111 ou posterior. Atualize o Windows ou instale o WebView2 e volte a abrir o Arrumo."
        }
        (_, Engine::Safari) => {
            "Arrumo needs Safari 15.4 or later. Update Safari or macOS in Software Update, then open Arrumo again."
        }
        (_, Engine::WebKitGtk) => {
            "Arrumo needs WebKitGTK 2.36 or later. Update your system's packages, then open Arrumo again."
        }
        (_, Engine::WebView2) => {
            "Arrumo needs Microsoft Edge WebView2 111 or later. Update Windows or install WebView2, then open Arrumo again."
        }
    };
    (title, body, quit, open)
}

/// Shows the dialog without blocking startup. Quit closes the app; the window behind it stays as is.
pub fn check(app: &AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let Ok(version) = tauri::webview_version() else {
        return;
    };
    if supported(ENGINE, &version) {
        return;
    }
    sentry::with_scope(
        |scope| {
            scope.set_tag("area", "window");
            scope.set_tag("webview.version", &version);
            scope.set_fingerprint(Some(&["webview-unsupported"]));
        },
        || {
            sentry::capture_message(
                "The system's web engine is older than Arrumo supports",
                sentry::Level::Warning,
            )
        },
    );
    let (title, body, quit, open) = text(&sys_locale::get_locale().unwrap_or_default(), ENGINE);
    let handle = app.clone();
    app.dialog()
        .message(body)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            quit.into(),
            open.into(),
        ))
        .show(move |quit| {
            if quit {
                handle.exit(0);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_at_or_above_the_floor_pass() {
        assert!(supported(Engine::Safari, "17613.3.9.1.16"));
        assert!(supported(Engine::Safari, "17613.1.17"));
        assert!(supported(Engine::Safari, "19620.1.16.11.6"));
        assert!(supported(Engine::WebKitGtk, "2.36.0"));
        assert!(supported(Engine::WebKitGtk, "2.48.3"));
        assert!(supported(Engine::WebView2, "111.0.1661.41"));
        assert!(supported(Engine::WebView2, "142.0.3595.53"));
    }

    #[test]
    fn engines_below_the_floor_fail() {
        assert!(!supported(Engine::Safari, "17612.4.9.1.8"));
        assert!(!supported(Engine::Safari, "16611.3.10.1.16"));
        assert!(!supported(Engine::WebKitGtk, "2.34.6"));
        assert!(!supported(Engine::WebView2, "109.0.1518.140"));
    }

    #[test]
    fn unreadable_versions_pass() {
        assert!(supported(Engine::Safari, ""));
        assert!(supported(Engine::WebView2, "unknown"));
    }

    #[test]
    fn text_follows_the_system_language() {
        assert!(
            text("pt-PT", Engine::Safari)
                .1
                .starts_with("O Arrumo precisa do Safari")
        );
        assert!(
            text("es-ES", Engine::WebKitGtk)
                .1
                .contains("WebKitGTK 2.36")
        );
        assert_eq!(text("fr-FR", Engine::WebView2).2, "Quit");
    }
}
