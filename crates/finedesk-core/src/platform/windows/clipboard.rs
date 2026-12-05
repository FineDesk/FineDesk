use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

/// Win32 `CF_UNICODETEXT` clipboard format identifier.
const CF_UNICODETEXT: u32 = 13;
/// Cap read length to 4096 UTF-16 code units for fast AuthKey sniffing.
const MAX_CLIPBOARD_UTF16_LEN: usize = 4096;
/// Cap read/write length for bidirectional remote clipboard sync (~512 KB of UTF-16 text).
const MAX_SYNC_CLIPBOARD_UTF16_LEN: usize = 262_144;

/// Lock-free Win32 sequence counter check (`GetClipboardSequenceNumber`).
/// NEVER acquires the system clipboard lock, avoiding any contention with UU Remote, ToDesk,
/// Snipaste, or Ditto.
pub fn clipboard_sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

struct ClipboardOpenGuard;

impl Drop for ClipboardOpenGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Perform a single, strictly read-only `<0.1ms` UTF-16 text read from the Windows clipboard.
/// - Returns `Ok(None)` immediately (without opening the clipboard!) if no Unicode text is present.
/// - Returns `Err(())` if another application currently holds the clipboard lock so the caller
///   can politely yield and retry without raising errors.
/// - STRICTLY NEVER calls `EmptyClipboard()` or `SetClipboardData()`.
pub fn read_clipboard_text_readonly() -> Result<Option<String>, ()> {
    read_clipboard_text_with_limit(MAX_CLIPBOARD_UTF16_LEN)
}

/// Strictly read-only UTF-16 text read for remote clipboard sync (up to ~512 KB text).
/// Returns `Ok(None)` without opening the clipboard when the clipboard holds images/files instead of text.
pub fn read_clipboard_text_sync() -> Result<Option<String>, ()> {
    read_clipboard_text_with_limit(MAX_SYNC_CLIPBOARD_UTF16_LEN)
}

fn read_clipboard_text_with_limit(max_units: usize) -> Result<Option<String>, ()> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return Ok(None);
        }
        if OpenClipboard(None).is_err() {
            return Err(());
        }
        let _guard = ClipboardOpenGuard;

        let Ok(handle) = GetClipboardData(CF_UNICODETEXT) else {
            return Ok(None);
        };
        if handle.0.is_null() {
            return Ok(None);
        }

        let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
        if ptr.is_null() {
            return Ok(None);
        }

        let mut len = 0usize;
        while len < max_units && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(HGLOBAL(handle.0));

        Ok(Some(text))
    }
}

/// Write UTF-16 text into the Windows clipboard cleanly with brief busy-retry and return the new
/// `GetClipboardSequenceNumber()` so bidirectional sync can deduplicate without feedback loops.
pub fn write_clipboard_text(text: &str) -> Result<u32, String> {
    let mut utf16: Vec<u16> = text.encode_utf16().take(MAX_SYNC_CLIPBOARD_UTF16_LEN).collect();
    utf16.push(0);
    let byte_len = utf16.len() * std::mem::size_of::<u16>();

    for attempt in 0..4 {
        let opened = unsafe { OpenClipboard(None).is_ok() };
        if !opened {
            if attempt < 3 {
                std::thread::sleep(std::time::Duration::from_millis(15));
                continue;
            }
            return Err("系统剪贴板正被其他应用占用，稍后自动重试".to_string());
        }

        let write_res: Result<(), String> = (|| unsafe {
            let _guard = ClipboardOpenGuard;
            if EmptyClipboard().is_err() {
                return Err("清空剪贴板失败".to_string());
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                .map_err(|e| format!("分配剪贴板内存失败: {e}"))?;
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err("锁定剪贴板内存失败".to_string());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
            let _ = GlobalUnlock(hmem);

            if SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err("写入剪贴板数据失败".to_string());
            }
            Ok(())
        })();

        write_res?;
        return Ok(clipboard_sequence_number());
    }

    Err("写入系统剪贴板失败".to_string())
}

/// Strictly match a Tailscale AuthKey (`tskey-auth-...`) copied from the official console.
/// Rejects URLs, prose, passwords, and oversized text so unrelated clipboard items are ignored.
pub fn extract_tailscale_auth_key(text: &str) -> Option<String> {
    if text.len() > 512 {
        return None;
    }
    let trimmed = text.trim();
    if !trimmed.starts_with("tskey-auth-") {
        return None;
    }
    if trimmed.len() < 20 || trimmed.len() > 256 {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_number_is_callable_lock_free() {
        let _seq = clipboard_sequence_number();
    }

    #[test]
    fn strict_tailscale_auth_key_extractor_filters_safely() {
        assert_eq!(
            extract_tailscale_auth_key("  tskey-auth-kAbCdEf123456-xyz987654321 \r\n").as_deref(),
            Some("tskey-auth-kAbCdEf123456-xyz987654321")
        );
        // Must reject non-auth keys, short fragments, URLs, spaces, or oversized blobs
        assert_eq!(extract_tailscale_auth_key("tskey-auth-short"), None);
        assert_eq!(extract_tailscale_auth_key("tskey-api-k12345678901234567890"), None);
        assert_eq!(
            extract_tailscale_auth_key("https://login.tailscale.com/admin/settings/keys"),
            None
        );
        assert_eq!(
            extract_tailscale_auth_key("tskey-auth-k1234567890 extra words"),
            None
        );
        assert_eq!(
            extract_tailscale_auth_key(&format!("tskey-auth-{}", "a".repeat(600))),
            None
        );
    }
}
