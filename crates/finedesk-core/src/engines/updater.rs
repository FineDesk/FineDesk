use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Default GitHub repository (`owner/repo`) used for zero-telemetry release checks.
/// Can be overridden at compile time with `FINEDESK_GITHUB_REPO=owner/repo`.
pub const DEFAULT_GITHUB_REPO: &str = match option_env!("FINEDESK_GITHUB_REPO") {
    Some(v) if !v.is_empty() => v,
    _ => "FineDesk/FineDesk",
};

pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    /// One of: `"up_to_date"`, `"update_available"`, `"not_published_yet"`, `"offline"`.
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
}

/// Parse a semver string like `"v0.1.0"` or `"0.2.1-beta.1"` into `(major, minor, patch, is_prerelease)`.
fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, is_pre) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let core = core.split_once('+').map(|(c, _)| c).unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, is_pre))
}

/// Returns `true` strictly when `latest` represents a newer release than `current`.
pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let (Some((c_maj, c_min, c_pat, c_pre)), Some((l_maj, l_min, l_pat, l_pre))) =
        (parse_semver_tuple(current), parse_semver_tuple(latest))
    else {
        return false;
    };
    match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => c_pre && !l_pre,
    }
}

pub fn default_releases_page_url() -> String {
    format!("https://github.com/{DEFAULT_GITHUB_REPO}/releases")
}

/// Zero-telemetry check against GitHub's public `releases/latest` endpoint.
/// Never sends device IDs, IPs, or telemetry headers.
pub async fn check_github_latest_release() -> AppUpdateCheckResult {
    let current = CURRENT_APP_VERSION.to_string();
    let fallback_url = default_releases_page_url();
    let api_url = format!("https://api.github.com/repos/{DEFAULT_GITHUB_REPO}/releases/latest");

    let client = match reqwest::Client::builder()
        .user_agent(format!("FineDesk/{current} (GPL-3.0)"))
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: format!("初始化更新检查客户端失败：{e}"),
            };
        }
    };

    let resp = match client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "无法连接 GitHub Releases（离线或网络受限），请稍后重试或访问官网 finedesk.cc。".into(),
            };
        }
    };

    if resp.status().as_u16() == 404 {
        return AppUpdateCheckResult {
            current_version: current.clone(),
            latest_version: None,
            update_available: false,
            release_url: fallback_url,
            release_notes: None,
            published_at: None,
            status: "not_published_yet".into(),
            detail: format!("当前运行 v{current}（仓库尚未发布更新的正式版本）"),
        };
    }

    if !resp.status().is_success() {
        return AppUpdateCheckResult {
            current_version: current,
            latest_version: None,
            update_available: false,
            release_url: fallback_url,
            release_notes: None,
            published_at: None,
            status: "offline".into(),
            detail: format!("GitHub 接口返回状态码 {}，请稍后再试。", resp.status()),
        };
    }

    let body_text = match resp.text().await {
        Ok(t) => t,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "读取发行版响应失败，请稍后重试。".into(),
            };
        }
    };

    let parsed = match serde_json::from_str::<GitHubLatestRelease>(&body_text) {
        Ok(p) => p,
        Err(_) => {
            return AppUpdateCheckResult {
                current_version: current,
                latest_version: None,
                update_available: false,
                release_url: fallback_url,
                release_notes: None,
                published_at: None,
                status: "offline".into(),
                detail: "解析发行版信息失败，请稍后重试。".into(),
            };
        }
    };

    let clean_latest = parsed.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let update_available = is_newer_semver(&current, &clean_latest);
    let release_url = parsed
        .html_url
        .filter(|u| u.starts_with("https://"))
        .unwrap_or(fallback_url);
    let release_notes = parsed.body.map(|b| {
        let trimmed = b.trim();
        if trimmed.chars().count() > 600 {
            format!("{}…", trimmed.chars().take(600).collect::<String>())
        } else {
            trimmed.to_string()
        }
    });

    AppUpdateCheckResult {
        current_version: current.clone(),
        latest_version: Some(clean_latest.clone()),
        update_available,
        release_url,
        release_notes,
        published_at: parsed.published_at,
        status: if update_available {
            "update_available".into()
        } else {
            "up_to_date".into()
        },
        detail: if update_available {
            format!("发现新版本 v{clean_latest}（当前 v{current}）")
        } else {
            format!("当前已是最新版本 v{current}")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_cleanly() {
        assert!(is_newer_semver("0.1.0", "v0.1.1"));
        assert!(is_newer_semver("0.1.0", "0.2.0"));
        assert!(is_newer_semver("0.2.0", "0.10.0"));
        assert!(is_newer_semver("0.1.0-beta.1", "0.1.0"));
        assert!(!is_newer_semver("0.1.0", "v0.1.0"));
        assert!(!is_newer_semver("0.2.0", "0.1.9"));
        assert!(!is_newer_semver("0.1.0", "0.1.0-rc.1"));
        assert!(!is_newer_semver("0.1.0", "not-a-version"));
    }
}
