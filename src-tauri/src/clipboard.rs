//! Clipboard read by the backend instead of the page, on WebKitGTK versions where pasting crashes the app (see
//! [`crate::webkit`]). GTK's own clipboard is used: same display connection and focus as the window (Wayland or
//! X11), and its asynchronous requests report an empty clipboard as « nothing » instead of failing.

use serde::Serialize;
use ts_rs::TS;

use crate::error::AppResult;

/// What a paste brings, best match first: copied files, then an image, then text.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum ClipboardContent {
    Empty,
    Text {
        text: String,
    },
    /// Copied from the file manager: local paths, imported like dropped files.
    Files {
        paths: Vec<String>,
    },
    /// Screenshot or copied image, as a PNG (base64), saved like a pasted image.
    Image {
        mime: String,
        data: String,
    },
}

/// Paste: `primary` reads the middle-click selection; `attachments` also accepts files and images (the composer),
/// otherwise text only (any other field).
#[tauri::command]
pub async fn clipboard_paste(app: tauri::AppHandle, primary: bool, attachments: bool) -> AppResult<ClipboardContent> {
    #[cfg(target_os = "linux")]
    {
        linux::read(&app, primary, attachments).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, primary, attachments);
        Ok(ClipboardContent::Empty)
    }
}

/// `file:///home/me/a%20b.png` → `/home/me/a b.png` (other schemes are not local files).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn file_path(uri: &str) -> Option<String> {
    let path = tauri::Url::parse(uri).ok().filter(|u| u.scheme() == "file")?.to_file_path().ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use base64::Engine;
    use gtk::gdk;
    use tokio::sync::oneshot;

    use super::{ClipboardContent, file_path};
    use crate::error::{AppError, AppResult};

    type Reply = oneshot::Sender<ClipboardContent>;

    pub async fn read(app: &tauri::AppHandle, primary: bool, attachments: bool) -> AppResult<ClipboardContent> {
        let (tx, rx) = oneshot::channel();
        // GTK objects live on the main thread; the requests answer there too, from the main loop.
        app.run_on_main_thread(move || {
            let selection = if primary { gdk::SELECTION_PRIMARY } else { gdk::SELECTION_CLIPBOARD };
            let clipboard = gtk::Clipboard::get(&selection);
            if attachments { files(&clipboard, tx) } else { text(&clipboard, tx) }
        })
        .map_err(|e| AppError::Other(e.to_string()))?;
        // A clipboard owner that never answers must not leave the paste hanging.
        Ok(tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(ClipboardContent::Empty))
    }

    fn files(clipboard: &gtk::Clipboard, tx: Reply) {
        clipboard.request_uris(move |clipboard, uris| {
            let paths: Vec<String> = uris.iter().filter_map(|u| file_path(u)).collect();
            if paths.is_empty() {
                image(clipboard, tx);
            } else {
                let _ = tx.send(ClipboardContent::Files { paths });
            }
        });
    }

    fn image(clipboard: &gtk::Clipboard, tx: Reply) {
        clipboard.request_image(move |clipboard, pixbuf| {
            match pixbuf.and_then(|p| p.save_to_bufferv("png", &[]).ok()) {
                Some(png) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(png);
                    let _ = tx.send(ClipboardContent::Image { mime: "image/png".into(), data });
                }
                None => text(clipboard, tx),
            }
        });
    }

    fn text(clipboard: &gtk::Clipboard, tx: Reply) {
        clipboard.request_text(move |_, text| {
            let content = match text {
                Some(text) if !text.is_empty() => ClipboardContent::Text { text: text.to_string() },
                _ => ClipboardContent::Empty,
            };
            let _ = tx.send(content);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn local_file_uris_only() {
        assert_eq!(file_path("file:///home/me/a%20b.png").as_deref(), Some("/home/me/a b.png"));
        assert_eq!(file_path("https://example.com/a.png"), None);
        assert_eq!(file_path("not a uri"), None);
    }
}
