//! Shared GitHub release helpers (version comparison, asset lookup, HTTP fetch) used by both the desktop updater
//! ([`crate::update`]) and the phone app (`mobile/src-tauri`). Built in every feature configuration so the core tests
//! cover it and generate the TypeScript binding for [`MobileUpdateInfo`].

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::error::{AppError, AppResult};

pub const RELEASES_API: &str = "https://api.github.com/repos/Kwinzz/Neuron/releases/latest";
const MOBILE_FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// Result of checking GitHub's latest release from the phone app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MobileUpdateInfo {
    /// Version installed on this phone.
    pub current: String,
    /// Latest published version on GitHub (without leading `v`), if any.
    pub latest: Option<String>,
    /// True only when `latest` is strictly newer than `current` AND an Android APK is attached.
    pub available: bool,
    /// Direct download URL of `Neuron_<version>_android.apk`.
    pub apk_url: Option<String>,
    /// GitHub release page URL.
    pub release_url: Option<String>,
}

/// `v1.2.3` / `1.2.3-beta.1` → `(1, 2, 3)` (pre-release suffixes are ignored).
pub fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let core = tag.trim().trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next().unwrap_or(Some(0))?, parts.next().unwrap_or(Some(0))?);
    Some(version)
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// First release asset whose `name` ends with `suffix` and carries a non-empty `browser_download_url`.
pub fn find_asset<'a>(release: &'a Value, suffix: &str) -> Option<(&'a str, &'a str)> {
    release.get("assets")?.as_array()?.iter().find_map(|asset| {
        let name = asset.get("name")?.as_str()?;
        if !name.ends_with(suffix) {
            return None;
        }
        let url = asset.get("browser_download_url")?.as_str().filter(|u| !u.is_empty())?;
        Some((name, url))
    })
}

pub fn http_client(timeout: Option<Duration>) -> AppResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder().user_agent("Neuron");
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|e| AppError::Other(format!("http: {e}")))
}

pub fn network_error(e: reqwest::Error) -> AppError {
    AppError::Other(crate::tr!("impossible de joindre GitHub ({e})", "could not reach GitHub ({e})"))
}

pub fn unexpected_answer() -> AppError {
    AppError::Other(crate::tr!("réponse de GitHub inattendue", "unexpected answer from GitHub"))
}

pub async fn get_json(http: &reqwest::Client, url: &str) -> AppResult<Value> {
    let response = http
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(network_error)?
        .error_for_status()
        .map_err(network_error)?;
    let body = response.bytes().await.map_err(network_error)?;
    Ok(serde_json::from_slice(&body)?)
}

/// [`MobileUpdateInfo`] from GitHub's `releases/latest` JSON payload.
pub fn parse_mobile_release(release: &Value, current: &str) -> MobileUpdateInfo {
    let latest = release
        .get("tag_name")
        .and_then(Value::as_str)
        .map(|tag| tag.trim().trim_start_matches(['v', 'V']))
        .filter(|tag| !tag.is_empty())
        .map(String::from);
    let release_url = release.get("html_url").and_then(Value::as_str).filter(|url| !url.is_empty()).map(String::from);
    let apk_url = find_asset(release, "_android.apk").map(|(_, url)| url.to_string());
    let available = latest.as_deref().is_some_and(|l| is_newer(l, current)) && apk_url.is_some();
    MobileUpdateInfo { current: current.to_string(), latest, available, apk_url, release_url }
}

/// Asks GitHub for the latest release and checks whether a newer Android APK is available.
pub async fn check_mobile(current: &str) -> AppResult<MobileUpdateInfo> {
    let http = http_client(Some(MOBILE_FETCH_TIMEOUT))?;
    let release = get_json(&http, RELEASES_API).await?;
    Ok(parse_mobile_release(&release, current))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.1"), Some((0, 2, 1)));
        assert_eq!(parse_version("1.10"), Some((1, 10, 0)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse_version("latest"), None);
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("0.2.16", "0.2.15"));
        assert!(!is_newer("v0.2.15", "0.2.15"));
        assert!(!is_newer("0.2.14", "0.2.15"));
        assert!(!is_newer("nonsense", "0.2.15"));
    }

    #[test]
    fn mobile_release_picks_signed_apk() {
        let release = json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/Kwinzz/Neuron/releases/tag/v0.3.0",
            "assets": [
                { "name": "Neuron_0.3.0_x64-setup.exe", "browser_download_url": "https://github.com/Kwinzz/Neuron/releases/download/v0.3.0/Neuron_0.3.0_x64-setup.exe" },
                { "name": "Neuron_0.3.0_android-unsigned.apk", "browser_download_url": "https://github.com/Kwinzz/Neuron/releases/download/v0.3.0/unsigned.apk" },
                { "name": "Neuron_0.3.0_android.apk.sha256", "browser_download_url": "https://github.com/Kwinzz/Neuron/releases/download/v0.3.0/sha" },
                { "name": "Neuron_0.3.0_android.apk", "browser_download_url": "https://github.com/Kwinzz/Neuron/releases/download/v0.3.0/Neuron_0.3.0_android.apk" }
            ]
        });
        let info = parse_mobile_release(&release, "0.2.15");
        assert_eq!(
            info,
            MobileUpdateInfo {
                current: "0.2.15".into(),
                latest: Some("0.3.0".into()),
                available: true,
                apk_url: Some(
                    "https://github.com/Kwinzz/Neuron/releases/download/v0.3.0/Neuron_0.3.0_android.apk".into()
                ),
                release_url: Some("https://github.com/Kwinzz/Neuron/releases/tag/v0.3.0".into()),
            }
        );
    }

    #[test]
    fn mobile_release_without_apk_is_not_available() {
        let release = json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/Kwinzz/Neuron/releases/tag/v0.3.0",
            "assets": [
                { "name": "Neuron_0.3.0_x64-setup.exe", "browser_download_url": "https://github.com/x/setup.exe" }
            ]
        });
        let info = parse_mobile_release(&release, "0.2.15");
        assert_eq!(info.latest.as_deref(), Some("0.3.0"));
        assert!(!info.available);
        assert!(info.apk_url.is_none());
        assert_eq!(info.release_url.as_deref(), Some("https://github.com/Kwinzz/Neuron/releases/tag/v0.3.0"));
    }

    #[test]
    fn mobile_release_same_or_older_version_is_not_available() {
        let release = json!({
            "tag_name": "v0.2.15",
            "html_url": "https://github.com/Kwinzz/Neuron/releases/tag/v0.2.15",
            "assets": [
                { "name": "Neuron_0.2.15_android.apk", "browser_download_url": "https://github.com/x/a.apk" }
            ]
        });
        let same = parse_mobile_release(&release, "0.2.15");
        assert!(!same.available);
        assert_eq!(same.apk_url.as_deref(), Some("https://github.com/x/a.apk"));

        let older = parse_mobile_release(&release, "0.2.16");
        assert!(!older.available);
    }

    #[test]
    fn mobile_release_missing_fields() {
        let info = parse_mobile_release(&json!({ "message": "Not Found" }), "0.2.15");
        assert_eq!(
            info,
            MobileUpdateInfo {
                current: "0.2.15".into(),
                latest: None,
                available: false,
                apk_url: None,
                release_url: None,
            }
        );
    }
}
