//! What the app does when its data was last used by a newer version, as after going back from a
//! newer build: it opens nothing and changes nothing, and asks the creator to update instead.

use arrumo_workspaces::NewerDatabase;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tauri_plugin_opener::OpenerExt;

const DOWNLOADS: &str = "https://github.com/aidevs-pt/arrumo-video-editor/releases";

struct Text {
    title: &'static str,
    body: &'static str,
    check: &'static str,
    downloads: &'static str,
    quit: &'static str,
    none_title: &'static str,
    none_body: &'static str,
}

fn text(locale: &str) -> Text {
    match locale.get(..2).unwrap_or("en") {
        "es" => Text {
            title: "Tus datos son de una versión más reciente de Arrumo",
            body: "Una versión más reciente de Arrumo usó estos datos por última vez, y esta versión no puede abrirlos sin riesgo de perder trabajo. Busca actualizaciones o instala de nuevo la versión más reciente. Tus datos no han cambiado.",
            check: "Buscar actualizaciones",
            downloads: "Abrir descargas",
            quit: "Salir",
            none_title: "No hay ninguna versión más reciente",
            none_body: "No se encontró ninguna actualización para esta copia de Arrumo. Instala la versión más reciente desde la página de descargas.",
        },
        "pt" => Text {
            title: "Os teus dados são de uma versão mais recente do Arrumo",
            body: "Uma versão mais recente do Arrumo usou estes dados pela última vez, e esta versão não os pode abrir sem risco de perder trabalho. Procura atualizações ou instala de novo a versão mais recente. Os teus dados não foram alterados.",
            check: "Procurar atualizações",
            downloads: "Abrir transferências",
            quit: "Sair",
            none_title: "Não há nenhuma versão mais recente",
            none_body: "Não foi encontrada nenhuma atualização para esta cópia do Arrumo. Instala a versão mais recente a partir da página de transferências.",
        },
        _ => Text {
            title: "Your data is from a newer version of Arrumo",
            body: "A newer version of Arrumo last used this data, and this version can't open it without risking your work. Check for updates, or install the newer version again. Your data hasn't changed.",
            check: "Check for updates",
            downloads: "Open downloads",
            quit: "Quit",
            none_title: "No newer version found",
            none_body: "No update was found for this copy of Arrumo. Install the newer version from the downloads page.",
        },
    }
}

/// Hides the window and asks what to do. Nothing that needs the data has started.
pub fn ask(app: &AppHandle, newer: &NewerDatabase) {
    eprintln!("Arrumo did not open its data: {newer}");
    crate::updates::launch_settled(app);
    for window in app.webview_windows().values() {
        let _ = window.hide();
    }
    let text = text(&sys_locale::get_locale().unwrap_or_default());
    let handle = app.clone();
    let mut dialog = app
        .dialog()
        .message(text.body)
        .title(text.title)
        .kind(MessageDialogKind::Warning);
    dialog = if crate::updates::enabled() {
        dialog.buttons(MessageDialogButtons::YesNoCancelCustom(
            text.check.into(),
            text.downloads.into(),
            text.quit.into(),
        ))
    } else {
        dialog.buttons(MessageDialogButtons::OkCancelCustom(
            text.downloads.into(),
            text.quit.into(),
        ))
    };
    dialog.show_with_result(move |choice| {
        let check = crate::updates::enabled() && is(&choice, text.check, MessageDialogResult::Yes);
        let downloads = is(&choice, text.downloads, MessageDialogResult::No)
            || (!crate::updates::enabled() && is(&choice, text.downloads, MessageDialogResult::Ok));
        if check {
            tauri::async_runtime::spawn(async move {
                if !crate::updates::install_now(&handle).await {
                    handle
                        .dialog()
                        .message(text.none_body)
                        .title(text.none_title)
                        .kind(MessageDialogKind::Info)
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            text.downloads.into(),
                            text.quit.into(),
                        ))
                        .show(move |open| {
                            if open {
                                let _ = handle.opener().open_url(DOWNLOADS, None::<&str>);
                            }
                            handle.exit(0);
                        });
                }
            });
            return;
        }
        if downloads {
            let _ = handle.opener().open_url(DOWNLOADS, None::<&str>);
        }
        handle.exit(0);
    });
}

/// Dialogs answer with the custom label on some systems and the button's role on others.
fn is(choice: &MessageDialogResult, label: &str, role: MessageDialogResult) -> bool {
    *choice == role || matches!(choice, MessageDialogResult::Custom(text) if text == label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_follows_the_system_language() {
        assert!(text("pt-PT").title.starts_with("Os teus dados"));
        assert!(text("es-ES").check.starts_with("Buscar"));
        assert_eq!(text("fr-FR").quit, "Quit");
    }

    #[test]
    fn a_choice_matches_its_label_or_its_role() {
        assert!(is(
            &MessageDialogResult::Yes,
            "Check",
            MessageDialogResult::Yes
        ));
        assert!(is(
            &MessageDialogResult::Custom("Check".into()),
            "Check",
            MessageDialogResult::Yes
        ));
        assert!(!is(
            &MessageDialogResult::Cancel,
            "Check",
            MessageDialogResult::Yes
        ));
    }
}
