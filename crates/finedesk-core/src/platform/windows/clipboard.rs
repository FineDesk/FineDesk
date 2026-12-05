use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

/// Win32 `CF_UNICODETEXT` clipboard format identifier.
const CF_UNICODETEXT: u32 = 13;
/// Cap read length to 4096 UTF-16 code units so large clipboard documents are never copied.
const MAX_CLIPBOARD_UTF16_LEN: usize = 4096;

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
        while len < MAX_CLIPBOARD_UTF16_LEN && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(HGLOBAL(handle.0));

        Ok(Some(text))
    }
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
