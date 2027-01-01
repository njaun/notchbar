//! Drag-and-drop File Shelf items & CF_HDROP clipboard copy helper.

use std::path::Path;

use windows::Win32::Foundation::{HANDLE, TRUE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::DROPFILES;

const CF_HDROP: u32 = 15;

#[derive(Clone, Debug)]
pub struct ShelfItem {
    pub path: String,
    pub name: String,
    pub size_label: String,
}

fn fmt_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

impl ShelfItem {
    pub fn from_path(path: String) -> Self {
        let p = Path::new(&path);
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let size_label = match std::fs::metadata(p) {
            Ok(m) if m.is_dir() => "Folder".to_string(),
            Ok(m) => fmt_size(m.len()),
            Err(_) => String::new(),
        };
        Self {
            path,
            name,
            size_label,
        }
    }
}

/// Put a file path onto the Windows clipboard as `CF_HDROP` so the user can
/// immediately Ctrl+V paste/upload it into Discord, browsers, Slack, or Explorer.
pub fn copy_file_to_clipboard(path: &str) -> bool {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    // Double NUL terminator required by CF_HDROP file list.
    wide.push(0);
    wide.push(0);

    let header_sz = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_sz + wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let ok = (|| {
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_bytes) else {
                return false;
            };
            let dst = GlobalLock(hmem) as *mut u8;
            if dst.is_null() {
                return false;
            }
            let df = DROPFILES {
                pFiles: header_sz as u32,
                pt: Default::default(),
                fNC: TRUE,
                fWide: TRUE,
            };
            std::ptr::write(dst as *mut DROPFILES, df);
            std::ptr::copy_nonoverlapping(
                wide.as_ptr() as *const u8,
                dst.add(header_sz),
                wide.len() * std::mem::size_of::<u16>(),
            );
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_HDROP, HANDLE(hmem.0)).is_ok()
        })();
        let _ = CloseClipboard();
        ok
    }
}
