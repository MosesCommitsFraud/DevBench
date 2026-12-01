//! Native file drags out of the window, so a file shown in the app can be dropped on the desktop,
//! in Explorer or in another program, as the Electron shell's `webContents.startDrag` does.

use std::path::Path;

/// Only an absolute path that exists and can be read is handed to the OS.
pub fn draggable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::read_dir(path).is_ok(),
        Ok(_) => std::fs::File::open(path).is_ok(),
        Err(_) => false,
    }
}

#[cfg(windows)]
mod platform {
    use std::path::PathBuf;

    use tauri::WebviewWindow;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::Shell::{
        BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

    /// The page asks once the pointer moved with the button down; a button released since
    /// then would drop the file right where it is, on the app itself.
    fn primary_button_down() -> bool {
        // SAFETY: plain Win32 calls without pointers.
        unsafe {
            let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
                VK_RBUTTON
            } else {
                VK_LBUTTON
            };
            GetAsyncKeyState(i32::from(button.0)) < 0
        }
    }

    /// The shell's own data object for the file, which Explorer and other programs understand
    /// like a drag from Explorer, and which carries the file's icon as the drag image.
    pub(super) fn data_object(path: &std::path::Path) -> windows::core::Result<IDataObject> {
        // SAFETY: COM calls on the UI thread, which Tauri initialized for OLE.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            item.BindToHandler(None, &BHID_DataObject)
        }
    }

    /// Starts the drag on the UI thread and answers once it started; the drag itself runs
    /// until the button is released. Copy and link only, so a drop in Explorer never moves the
    /// file out of the project.
    pub async fn start(window: WebviewWindow, path: PathBuf) -> Result<bool, String> {
        let (started, outcome) = tokio::sync::oneshot::channel();
        let handle = window.clone();
        window
            .run_on_main_thread(move || {
                let Ok(hwnd) = handle.hwnd() else {
                    let _ = started.send(false);
                    return;
                };
                let Ok(data) = data_object(&path) else {
                    let _ = started.send(false);
                    return;
                };
                if !primary_button_down() {
                    let _ = started.send(false);
                    return;
                }
                let _ = started.send(true);
                // SAFETY: OLE drag on the UI thread with the shell's default drop source; it
                // runs its own message loop until the drop.
                let _ = unsafe {
                    SHDoDragDrop(
                        Some(HWND(hwnd.0)),
                        &data,
                        None,
                        DROPEFFECT_COPY | DROPEFFECT_LINK,
                    )
                };
            })
            .map_err(|error| error.to_string())?;
        Ok(outcome.await.unwrap_or(false))
    }
}

#[cfg(windows)]
pub use platform::start;

#[cfg(not(windows))]
pub async fn start(
    _window: tauri::WebviewWindow,
    _path: std::path::PathBuf,
) -> Result<bool, String> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::draggable;

    #[test]
    fn only_readable_absolute_paths_are_dragged() {
        let dir = std::env::temp_dir().join(format!(
            "devbench-desktop-drag-{}",
            crate::backend::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, "notes").unwrap();
        assert!(draggable(&file));
        assert!(draggable(&dir));
        assert!(!draggable(&dir.join("missing.txt")));
        assert!(!draggable(std::path::Path::new("notes.txt")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The data object Explorer receives carries the file as a drop of files (`CF_HDROP`).
    #[cfg(windows)]
    #[test]
    fn the_shell_data_object_carries_the_file() {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, DVASPECT_CONTENT, FORMATETC,
            TYMED_HGLOBAL,
        };
        use windows::Win32::System::Ole::CF_HDROP;

        let dir = std::env::temp_dir().join(format!(
            "devbench-desktop-drag-{}",
            crate::backend::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, "notes").unwrap();
        // SAFETY: COM on this test thread, released before it ends.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let data = super::platform::data_object(&file).unwrap();
            let format = FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            assert!(data.QueryGetData(&format).is_ok());
            drop(data);
            CoUninitialize();
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
