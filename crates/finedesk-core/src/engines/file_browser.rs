use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::engines::file_transfer::{default_received_files_dir, sanitize_incoming_filename};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsQuickPath {
    pub label: String,
    pub path: String,
    /// "computer" | "desktop" | "downloads" | "documents" | "received" | "drive"
    pub kind: String,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_drive: bool,
    pub is_hidden: bool,
    pub size_bytes: u64,
    pub free_bytes: Option<u64>,
    pub file_type: String,
    pub modified_unix_ms: u64,
    pub modified_display: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListResponse {
    pub host_name: String,
    /// Empty string `""` represents "此电脑" (all drives root view).
    pub current_path: String,
    /// `None` at "此电脑", `Some("")` at a drive root like `D:\`, or `Some(parent)` inside subfolders.
    pub parent_path: Option<String>,
    /// Default Home path (typically user's Desktop).
    pub default_path: String,
    pub quick_paths: Vec<FsQuickPath>,
    pub entries: Vec<FsEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListRequest {
    pub access_password: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub show_hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsMkdirRequest {
    pub access_password: String,
    pub parent_dir: String,
    pub folder_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsMkdirResponse {
    pub status: String,
    pub created_path: Option<String>,
    pub message: String,
}

pub fn local_host_display_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "本机".to_string())
}

/// Normalize and strictly validate a local filesystem path.
/// Blocks UNC network shares (`\\server\share`), Win32 device namespaces (`\\?\`, `\\.\`),
/// relative paths, null bytes, and `..` directory traversal segments.
pub fn validate_safe_local_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("路径不能为空".into());
    }
    if trimmed.contains('\0') {
        return Err("路径包含非法空字符".into());
    }

    let replaced = trimmed.replace('/', "\\");
    if replaced.starts_with("\\\\") {
        return Err("安全限制：不支持访问网络共享路径（UNC）或系统设备路径".into());
    }

    #[cfg(windows)]
    let normalized = {
        let bytes = replaced.as_bytes();
        if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return Err("请输入完整的绝对磁盘路径（例如 D:\\ 或 C:\\Users\\...）".into());
        }
        let drive_upper = (bytes[0] as char).to_ascii_uppercase();
        let rest = &replaced[2..];
        let mut s = if rest.is_empty() {
            format!("{drive_upper}:\\")
        } else if rest.starts_with('\\') {
            format!("{drive_upper}:{rest}")
        } else {
            return Err("路径缺少盘符后的反斜杠（例如 D:\\Folder）".into());
        };
        // Collapse repeated backslashes after drive prefix
        while s.contains("\\\\") {
            s = s.replace("\\\\", "\\");
        }
        // Strip trailing backslash except for drive roots like `D:\`
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        s
    };

    #[cfg(not(windows))]
    let normalized = {
        if !trimmed.starts_with('/') {
            return Err("请输入完整的绝对路径".into());
        }
        trimmed.to_string()
    };

    let pb = PathBuf::from(&normalized);
    for comp in pb.components() {
        if matches!(comp, Component::ParentDir) {
            return Err("安全限制：路径不允许包含上级穿越（..）".into());
        }
    }

    Ok(pb)
}

/// Validate that `raw` points to a safe, existing local directory.
pub fn validate_safe_existing_dir(raw: &str) -> Result<PathBuf, String> {
    let pb = validate_safe_local_path(raw)?;
    let meta = std::fs::metadata(&pb)
        .map_err(|e| format!("无法访问目标目录「{}」: {e}", pb.display()))?;
    if !meta.is_dir() {
        return Err(format!("路径「{}」不是有效的文件夹", pb.display()));
    }
    Ok(pb)
}

/// Format a normalized Windows path cleanly (`D:\` for root, no trailing `\` for subfolders).
pub fn normalize_display_path(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\");
    #[cfg(windows)]
    {
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        if s.len() == 2 && s.as_bytes()[1] == b':' {
            s.push('\\');
        }
    }
    s
}

/// Detect whether `path` is a Windows drive root like `C:\`.
pub fn is_drive_root(path: &Path) -> bool {
    let s = normalize_display_path(path);
    let b = s.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

#[cfg(windows)]
fn resolve_known_folder(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
        s.map(PathBuf::from).filter(|p| p.is_dir())
    }
}

pub fn default_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = resolve_known_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop) {
            return p;
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let desktop = PathBuf::from(&profile).join("Desktop");
        if desktop.is_dir() {
            return desktop;
        }
        let prof_pb = PathBuf::from(profile);
        if prof_pb.is_dir() {
            return prof_pb;
        }
    }
    let d_root = PathBuf::from(r"D:\");
    if d_root.is_dir() {
        return d_root;
    }
    PathBuf::from(r"C:\")
}

#[cfg(windows)]
fn query_drive_entries() -> Vec<(String, String, Option<u64>, Option<u64>, String)> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    use windows::core::PCWSTR;

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_RAMDISK: u32 = 6;

    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();

    for bit in 0..26u32 {
        if (mask & (1 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root_str = format!("{letter}:\\");
        let wide: Vec<u16> = OsStr::new(&root_str)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        // Skip unmounted/unknown/optical drives that might stall when empty
        if !matches!(
            drive_type,
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK | DRIVE_REMOTE
        ) {
            continue;
        }

        let mut vol_buf = [0u16; 128];
        let vol_ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(&mut vol_buf),
                None,
                None,
                None,
                None,
            )
            .is_ok()
        };
        let vol_name = if vol_ok {
            let len = vol_buf.iter().position(|&c| c == 0).unwrap_or(vol_buf.len());
            String::from_utf16_lossy(&vol_buf[..len]).trim().to_string()
        } else {
            String::new()
        };

        let mut free_avail: u64 = 0;
        let mut total_bytes: u64 = 0;
        let space_ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_bytes),
                None,
            )
            .is_ok()
        };
        // Skip drives with zero total capacity (e.g. empty card readers)
        if !space_ok || total_bytes == 0 {
            continue;
        }

        let kind_label = match drive_type {
            DRIVE_REMOVABLE => "可移动磁盘",
            DRIVE_REMOTE => "网络驱动器",
            DRIVE_RAMDISK => "内存盘",
            _ => "本地磁盘",
        };
        let display_name = if vol_name.is_empty() {
            format!("{kind_label} ({letter}:)")
        } else {
            format!("{vol_name} ({letter}:)")
        };

        out.push((
            display_name,
            root_str,
            Some(free_avail),
            Some(total_bytes),
            kind_label.to_string(),
        ));
    }
    out
}

#[cfg(not(windows))]
fn query_drive_entries() -> Vec<(String, String, Option<u64>, Option<u64>, String)> {
    vec![(
        "根目录 (/)".into(),
        "/".into(),
        None,
        None,
        "本地磁盘".into(),
    )]
}

pub fn build_quick_paths() -> Vec<FsQuickPath> {
    let mut items = vec![FsQuickPath {
        label: "此电脑（全部磁盘）".into(),
        path: String::new(),
        kind: "computer".into(),
        free_bytes: None,
        total_bytes: None,
    }];

    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads};
        if let Some(p) = resolve_known_folder(&FOLDERID_Desktop) {
            items.push(FsQuickPath {
                label: "桌面".into(),
                path: normalize_display_path(&p),
                kind: "desktop".into(),
                free_bytes: None,
                total_bytes: None,
            });
        }
        if let Some(p) = resolve_known_folder(&FOLDERID_Downloads) {
            items.push(FsQuickPath {
                label: "下载".into(),
                path: normalize_display_path(&p),
                kind: "downloads".into(),
                free_bytes: None,
                total_bytes: None,
            });
        }
        if let Some(p) = resolve_known_folder(&FOLDERID_Documents) {
            items.push(FsQuickPath {
                label: "文档".into(),
                path: normalize_display_path(&p),
                kind: "documents".into(),
                free_bytes: None,
                total_bytes: None,
            });
        }
    }

    let recv = default_received_files_dir();
    if recv.is_dir() {
        items.push(FsQuickPath {
            label: "FineDesk 接收目录".into(),
            path: normalize_display_path(&recv),
            kind: "received".into(),
            free_bytes: None,
            total_bytes: None,
        });
    }

    for (label, root, free_b, total_b, _kind) in query_drive_entries() {
        items.push(FsQuickPath {
            label,
            path: root,
            kind: "drive".into(),
            free_bytes: free_b,
            total_bytes: total_b,
        });
    }

    items
}

fn friendly_file_type(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "文件夹".into();
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("txt" | "log") => "文本文档".into(),
        Some("md") => "Markdown 文档".into(),
        Some("pdf") => "PDF 文档".into(),
        Some("doc" | "docx" | "rtf") => "Word 文档".into(),
        Some("xls" | "xlsx" | "csv") => "电子表格".into(),
        Some("ppt" | "pptx") => "演示文稿".into(),
        Some("zip" | "rar" | "7z" | "tar" | "gz" | "xz") => "压缩文件".into(),
        Some("exe" | "msi" | "bat" | "cmd" | "ps1") => "应用程序".into(),
        Some("lnk") => "快捷方式".into(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico") => "图片文件".into(),
        Some("mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm") => "视频文件".into(),
        Some("mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a") => "音频文件".into(),
        Some("json" | "yaml" | "yml" | "toml" | "xml" | "ini" | "conf") => "配置文件".into(),
        Some("rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h" | "html" | "css") => {
            "源码文件".into()
        }
        Some(other) if !other.is_empty() => format!("{} 文件", other.to_ascii_uppercase()),
        _ => "文件".into(),
    }
}

fn is_entry_hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
        let attrs = meta.file_attributes();
        if (attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM)) != 0 {
            return true;
        }
    }
    name.starts_with('.')
}

/// List a local directory (or "此电脑" drives view when `path` is `Some("")`).
/// When `path` is `None`, opens the system's default Home folder (Desktop).
pub fn list_directory(path: Option<&str>, show_hidden: bool) -> Result<FsListResponse, String> {
    let host_name = local_host_display_name();
    let default_dir = default_home_dir();
    let default_path = normalize_display_path(&default_dir);
    let quick_paths = build_quick_paths();

    let requested = match path {
        None => default_path.clone(),
        Some(p) => {
            let t = p.trim();
            if t.is_empty() || t == "此电脑" || t == "::computer" {
                String::new()
            } else {
                t.to_string()
            }
        }
    };

    // Special virtual root: "此电脑" -> list all drives
    if requested.is_empty() {
        let entries = query_drive_entries()
            .into_iter()
            .map(|(name, root, free_b, total_b, kind_label)| FsEntry {
                name,
                path: root,
                is_dir: true,
                is_drive: true,
                is_hidden: false,
                size_bytes: total_b.unwrap_or(0),
                free_bytes: free_b,
                file_type: kind_label,
                modified_unix_ms: 0,
                modified_display: String::new(),
            })
            .collect();
        return Ok(FsListResponse {
            host_name,
            current_path: String::new(),
            parent_path: None,
            default_path,
            quick_paths,
            entries,
        });
    }

    let dir_pb = validate_safe_existing_dir(&requested)?;
    let current_path = normalize_display_path(&dir_pb);
    let parent_path = if is_drive_root(&dir_pb) {
        Some(String::new())
    } else {
        dir_pb
            .parent()
            .map(normalize_display_path)
            .or_else(|| Some(String::new()))
    };

    let read_dir = std::fs::read_dir(&dir_pb)
        .map_err(|e| format!("无法打开目录「{current_path}」（可能无访问权限）: {e}"))?;

    let mut entries: Vec<FsEntry> = Vec::new();
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        // Use symlink_metadata first to avoid hanging on broken junctions, then fallback if needed
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => match std::fs::symlink_metadata(entry.path()) {
                Ok(m) => m,
                Err(_) => continue,
            },
        };
        let hidden = is_entry_hidden(&name, &meta);
        if hidden && !show_hidden {
            continue;
        }
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };
        let (modified_unix_ms, modified_display) = match meta.modified() {
            Ok(st) => {
                let ms = st
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let dt: DateTime<Local> = st.into();
                (ms, dt.format("%Y/%m/%d %H:%M").to_string())
            }
            Err(_) => (0, String::new()),
        };

        entries.push(FsEntry {
            file_type: friendly_file_type(&name, is_dir),
            name,
            path: normalize_display_path(&entry.path()),
            is_dir,
            is_drive: false,
            is_hidden: hidden,
            size_bytes,
            free_bytes: None,
            modified_unix_ms,
            modified_display,
        });
    }

    // Default sort: folders first, then case-insensitive name ascending
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(FsListResponse {
        host_name,
        current_path,
        parent_path,
        default_path,
        quick_paths,
        entries,
    })
}

/// Safely create a new child directory inside `parent_dir`.
pub fn create_local_directory(parent_dir: &str, folder_name: &str) -> Result<String, String> {
    let parent_pb = validate_safe_existing_dir(parent_dir)?;
    let clean_name = sanitize_incoming_filename(folder_name)?;
    let target = parent_pb.join(&clean_name);
    if target.exists() {
        return Err(format!("文件夹或文件「{clean_name}」已存在"));
    }
    std::fs::create_dir(&target)
        .map_err(|e| format!("创建文件夹「{clean_name}」失败: {e}"))?;
    Ok(normalize_display_path(&target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_safe_windows_paths() {
        assert_eq!(
            normalize_display_path(&validate_safe_local_path("d:").unwrap()),
            "D:\\"
        );
        assert_eq!(
            normalize_display_path(&validate_safe_local_path("d:/FineDesk/crates/").unwrap()),
            "D:\\FineDesk\\crates"
        );
        assert!(validate_safe_local_path(r"\\192.168.1.1\share").is_err());
        assert!(validate_safe_local_path(r"//evil/share").is_err());
        assert!(validate_safe_local_path(r"\\?\C:\Windows").is_err());
        assert!(validate_safe_local_path(r"D:\FineDesk\..\secret").is_err());
        assert!(validate_safe_local_path("relative/path").is_err());
        assert!(validate_safe_local_path("D:\\bad\0path").is_err());
    }

    #[test]
    fn list_computer_root_returns_drives() {
        let resp = list_directory(Some(""), false).unwrap();
        assert_eq!(resp.current_path, "");
        assert_eq!(resp.parent_path, None);
        assert!(!resp.entries.is_empty());
        assert!(resp.entries.iter().all(|e| e.is_drive && e.is_dir));
    }

    #[test]
    fn create_and_list_directory_respects_hidden_filter() {
        let base = std::env::temp_dir().join(format!("finedesk_fb_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let created = create_local_directory(&base.to_string_lossy(), "测试子目录").unwrap();
        assert!(Path::new(&created).is_dir());
        assert!(create_local_directory(&base.to_string_lossy(), "测试子目录").is_err());
        assert!(create_local_directory(&base.to_string_lossy(), "../escape").is_err());

        std::fs::write(base.join("visible.txt"), b"hello").unwrap();
        std::fs::write(base.join(".dotfile"), b"hidden").unwrap();

        let without_hidden = list_directory(Some(&base.to_string_lossy()), false).unwrap();
        assert_eq!(without_hidden.entries.len(), 2);
        assert!(without_hidden.entries[0].is_dir);
        assert_eq!(without_hidden.entries[0].name, "测试子目录");
        assert_eq!(without_hidden.entries[1].name, "visible.txt");

        let with_hidden = list_directory(Some(&base.to_string_lossy()), true).unwrap();
        assert!(with_hidden.entries.iter().any(|e| e.name == ".dotfile" && e.is_hidden));

        let _ = std::fs::remove_dir_all(&base);
    }
}
