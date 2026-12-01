//! The page's `Notification`s as Windows toasts. A click on one reaches the page as that
//! notification's `click` event, which opens the thread it belongs to, as in the Electron shell.

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::MAIN_WINDOW;

pub const NOTIFICATION_CLICK_EVENT: &str = "devbench://notification-click";

/// What the page asked to show. `id` is the bridge's random id for the notification, which tags
/// the toast and which a click reports back.
pub struct Toast<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub silent: bool,
    pub require_interaction: bool,
}

/// Windows limits toast tags to 64 characters.
fn toast_tag(id: &str) -> String {
    hex::encode(&Sha256::digest(id.as_bytes())[..16])
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no representation for other control characters.
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// A toast that must stay until the person acts on it is a reminder, which Windows keeps on
/// screen only when it has a button; the system's own Dismiss button is labelled by Windows.
fn toast_xml(toast: &Toast<'_>) -> String {
    let scenario = if toast.require_interaction {
        r#" scenario="reminder""#
    } else {
        ""
    };
    let audio = if toast.silent {
        r#"<audio silent="true"/>"#
    } else {
        ""
    };
    let actions = if toast.require_interaction {
        r#"<actions><action activationType="system" arguments="dismiss" content=""/></actions>"#
    } else {
        ""
    };
    format!(
        r#"<toast{scenario}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{audio}{actions}</toast>"#,
        escape_xml(toast.title),
        escape_xml(toast.body),
    )
}

/// Brings the window forward while the toast's activation still lets this process take the
/// foreground, then tells the page which notification was clicked.
fn clicked(app: &AppHandle, id: &str) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(MAIN_WINDOW) {
            crate::reveal(&window);
        }
    });
    let _ = app.emit_to(MAIN_WINDOW, NOTIFICATION_CLICK_EVENT, id);
}

#[cfg(windows)]
mod platform {
    use tauri::AppHandle;
    use windows::core::{h, IInspectable, Ref, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    use super::{toast_tag, toast_xml, Toast};

    const GROUP: &windows::core::HSTRING = h!("devbench");
    /// Development builds are not installed, so no Start menu shortcut carries the app's
    /// AppUserModelID; their toasts go out as PowerShell's, as the notification plugin's do.
    const POWERSHELL_APP_ID: &str =
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

    /// The installer gives the Start menu shortcut the bundle identifier as AppUserModelID;
    /// a toast sent under it is shown as the app's.
    fn app_id(app: &AppHandle) -> String {
        let installed = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .is_some_and(|dir| !(dir.ends_with("target/debug") || dir.ends_with("target/release")));
        if installed {
            app.config().identifier.clone()
        } else {
            POWERSHELL_APP_ID.to_string()
        }
    }

    pub fn show(app: &AppHandle, toast: &Toast<'_>) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(toast_xml(toast)))?;
        let notification = ToastNotification::CreateToastNotification(&document)?;
        notification.SetTag(&HSTRING::from(toast_tag(toast.id)))?;
        notification.SetGroup(GROUP)?;
        let handle = app.clone();
        let id = toast.id.to_string();
        notification.Activated(&TypedEventHandler::new(
            move |_: Ref<ToastNotification>, args: Ref<IInspectable>| {
                // The system's Dismiss button activates nothing; only a click on the toast does.
                let dismissed = args
                    .as_ref()
                    .and_then(|args| {
                        windows::core::Interface::cast::<
                            windows::UI::Notifications::ToastActivatedEventArgs,
                        >(args)
                        .ok()
                    })
                    .and_then(|args| args.Arguments().ok())
                    .is_some_and(|arguments| arguments == "dismiss");
                if !dismissed {
                    super::clicked(&handle, &id);
                }
                Ok(())
            },
        ))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id(app)))?
            .Show(&notification)
    }

    pub fn close(app: &AppHandle, id: &str) -> windows::core::Result<()> {
        ToastNotificationManager::History()?.RemoveGroupedTagWithId(
            &HSTRING::from(toast_tag(id)),
            GROUP,
            &HSTRING::from(app_id(app)),
        )
    }
}

#[cfg(windows)]
pub fn show(app: &AppHandle, toast: &Toast<'_>) -> Result<(), String> {
    platform::show(app, toast).map_err(|error| error.to_string())
}

#[cfg(windows)]
pub fn close(app: &AppHandle, id: &str) {
    let _ = platform::close(app, id);
}

/// Other platforms show the notification through the plugin, without click handling.
#[cfg(not(windows))]
pub fn show(app: &AppHandle, toast: &Toast<'_>) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;
    let _ = clicked;
    app.notification()
        .builder()
        .title(toast.title)
        .body(toast.body)
        .show()
        .map_err(|error| error.to_string())
}

#[cfg(not(windows))]
pub fn close(_app: &AppHandle, _id: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_text_is_escaped_and_tags_fit_windows() {
        let toast = Toast {
            id: "1",
            title: "Done <now> & \"then\"",
            body: "a\u{0007}b",
            silent: true,
            require_interaction: false,
        };
        let xml = toast_xml(&toast);
        assert!(xml.contains("<text>Done &lt;now&gt; &amp; &quot;then&quot;</text>"));
        assert!(xml.contains("<text>ab</text>"));
        assert!(xml.contains(r#"<audio silent="true"/>"#));
        assert!(!xml.contains("scenario"));
        assert_eq!(toast_tag(&"x".repeat(500)).len(), 32);
    }

    #[test]
    fn a_toast_that_needs_interaction_stays_until_dismissed() {
        let xml = toast_xml(&Toast {
            id: "1",
            title: "t",
            body: "b",
            silent: false,
            require_interaction: true,
        });
        assert!(xml.starts_with(r#"<toast scenario="reminder">"#));
        assert!(xml.contains(r#"activationType="system" arguments="dismiss""#));
        assert!(!xml.contains("<audio"));
    }
}
