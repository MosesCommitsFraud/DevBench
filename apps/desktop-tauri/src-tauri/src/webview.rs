//! The page's zoom, kept across launches as the Electron shell's is, and the paths of files
//! dropped on the page, which only WebView2 knows.

use serde::Serialize;

pub const ZOOM_EVENT: &str = "devbench://zoom-factor";
pub const FILE_PATHS_EVENT: &str = "devbench://file-paths";

/// WebView2's own zoom range.
const MIN_ZOOM: f64 = 0.25;
const MAX_ZOOM: f64 = 5.0;
/// Chromium zoom levels are powers of 1.2; the Electron shell steps half a level at a time.
const ZOOM_LEVEL_BASE: f64 = 1.2;
const ZOOM_LEVEL_STEP: f64 = 0.5;

/// Zoom factors outside WebView2's own range are not restored.
pub fn restorable_zoom(factor: f64) -> Option<f64> {
    (factor.is_finite() && (MIN_ZOOM..=MAX_ZOOM).contains(&factor)).then_some(factor)
}

/// The zoom after a step in `direction` ("in", "out" or "reset"), as the Electron shell's menu
/// steps it.
pub fn zoom_step(factor: f64, direction: &str) -> Option<f64> {
    let level = factor.ln() / ZOOM_LEVEL_BASE.ln();
    let level = match direction {
        "reset" => return Some(1.0),
        "in" => level + ZOOM_LEVEL_STEP,
        "out" => level - ZOOM_LEVEL_STEP,
        _ => return None,
    };
    // Snapping to the level grid keeps the factors exact after any number of steps.
    let level = (level / ZOOM_LEVEL_STEP).round() * ZOOM_LEVEL_STEP;
    Some(ZOOM_LEVEL_BASE.powf(level).clamp(MIN_ZOOM, MAX_ZOOM))
}

#[derive(Clone, Serialize)]
pub struct FilePaths {
    id: u64,
    paths: Vec<String>,
}

/// The page asks for paths by posting `{ "devbenchFilePaths": id }`, as a JSON string, with the
/// files as additional objects, the one way WebView2 tells the host which file a `File` is.
/// It must be a string: Tauri's handler, registered first, fails on any other message, and
/// WebView2 then calls no later handler. Tauri answers the string with a console error.
fn file_paths_request(message: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(message)
        .ok()?
        .get("devbenchFilePaths")?
        .as_u64()
}

#[cfg(windows)]
mod platform {
    use tauri::{AppHandle, Emitter, Url, WebviewWindow};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2File, ICoreWebView2WebMessageReceivedEventArgs2,
    };
    use webview2_com::{take_pwstr, WebMessageReceivedEventHandler};
    use windows::core::{Interface, PWSTR};

    use super::{file_paths_request, FilePaths, FILE_PATHS_EVENT};
    use crate::MAIN_WINDOW;

    /// Answers file path requests from the app's own top-level page.
    pub fn install(
        app: &AppHandle,
        window: &WebviewWindow,
        app_origins: Vec<String>,
    ) -> tauri::Result<()> {
        let app = app.clone();
        window.with_webview(move |webview| {
            let controller = webview.controller();
            // SAFETY: WebView2 calls on the UI thread `with_webview` runs on; the handlers live
            // as long as the controller.
            unsafe {
                let Ok(core) = controller.CoreWebView2() else {
                    return;
                };
                let mut token = 0;
                let _ = core.add_WebMessageReceived(
                    &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let mut source = PWSTR::null();
                        args.Source(&mut source)?;
                        let source = take_pwstr(source);
                        let from_app = Url::parse(&source).is_ok_and(|url| {
                            app_origins.contains(&url.origin().ascii_serialization())
                        });
                        if !from_app {
                            return Ok(());
                        }
                        let mut message = PWSTR::null();
                        args.TryGetWebMessageAsString(&mut message)?;
                        let Some(id) = file_paths_request(&take_pwstr(message)) else {
                            return Ok(());
                        };
                        let objects = args
                            .cast::<ICoreWebView2WebMessageReceivedEventArgs2>()?
                            .AdditionalObjects()?;
                        let mut count = 0;
                        objects.Count(&mut count)?;
                        let mut paths = Vec::new();
                        for index in 0..count {
                            let Ok(file) = objects
                                .GetValueAtIndex(index)
                                .and_then(|object| object.cast::<ICoreWebView2File>())
                            else {
                                paths.push(String::new());
                                continue;
                            };
                            let mut path = PWSTR::null();
                            paths.push(match file.Path(&mut path) {
                                Ok(()) => take_pwstr(path),
                                Err(_) => String::new(),
                            });
                        }
                        let _ = app.emit_to(MAIN_WINDOW, FILE_PATHS_EVENT, FilePaths { id, paths });
                        Ok(())
                    })),
                    &mut token,
                );
            }
        })
    }
}

#[cfg(windows)]
pub use platform::install;

#[cfg(not(windows))]
pub fn install(
    _app: &tauri::AppHandle,
    _window: &tauri::WebviewWindow,
    _app_origins: Vec<String>,
) -> tauri::Result<()> {
    let _ = (file_paths_request, FILE_PATHS_EVENT);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_file_path_requests_are_answered() {
        assert_eq!(file_paths_request(r#"{"devbenchFilePaths":7}"#), Some(7));
        assert_eq!(file_paths_request(r#""devbenchFilePaths""#), None);
        assert_eq!(file_paths_request(r#"{"cmd":"x"}"#), None);
        assert_eq!(file_paths_request("not json"), None);
    }

    #[test]
    fn zoom_steps_by_half_levels_like_the_electron_shell() {
        let zoomed_in = zoom_step(1.0, "in").unwrap();
        assert!((zoomed_in - 1.2_f64.sqrt()).abs() < 1e-9);
        assert!((zoom_step(zoomed_in, "out").unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(zoom_step(3.0, "reset"), Some(1.0));
        assert_eq!(zoom_step(MAX_ZOOM, "in"), Some(MAX_ZOOM));
        assert_eq!(zoom_step(MIN_ZOOM, "out"), Some(MIN_ZOOM));
        assert_eq!(zoom_step(1.0, "sideways"), None);
    }

    #[test]
    fn only_zoom_factors_webview2_offers_are_restored() {
        assert_eq!(restorable_zoom(1.25), Some(1.25));
        assert_eq!(restorable_zoom(0.1), None);
        assert_eq!(restorable_zoom(f64::NAN), None);
    }
}
