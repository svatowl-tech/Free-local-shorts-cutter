// src-tauri/src/updater.rs
//! Проверка, автоскачивание и запуск обновлений через GitHub Releases API.
//! Работает напрямую с существующими релизами (Windows NSIS/MSI/ZIP, Linux AppImage/DEB/tar.gz, macOS DMG/ZIP)
//! без необходимости хранить приватные ключи цифровой подписи.

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tokio_stream::StreamExt;
use crate::error::{AppError, AppResult};
use crate::runtime_settings::{
    load_runtime_settings, normalize_github_repo, save_runtime_settings_to_disk,
};

#[derive(Clone, Debug)]
struct CachedReleaseEntry {
    repo: String,
    etag: Option<String>,
    checked_at: u64,
    release: GhRelease,
}

#[derive(Clone)]
pub struct UpdaterState {
    pub downloading: Arc<Mutex<bool>>,
    cached_release: Arc<Mutex<Option<CachedReleaseEntry>>>,
}

pub fn init_updater_state() -> UpdaterState {
    UpdaterState {
        downloading: Arc::new(Mutex::new(false)),
        cached_release: Arc::new(Mutex::new(None)),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UpdateAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub is_installer: bool,
    /// "exe" | "msi" | "appimage" | "deb" | "dmg" | "zip" | "tar.gz" | "other"
    pub kind: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: String,
    pub skipped: bool,
    pub asset: Option<UpdateAssetInfo>,
    pub github_repo: String,
    pub checked_at: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct UpdateProgressPayload {
    /// "checking" | "downloading" | "verifying" | "ready" | "launching" | "completed" | "failed" | "cancelled"
    pub status: String,
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub message: String,
    pub file_path: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize, Clone, Debug)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

fn current_unix_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Разбирает версию формата `v2.3.1` / `2.3.1-beta.1` в числовой кортеж для сравнения SemVer
fn parse_semver(raw: &str) -> (u64, u64, u64, bool) {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let (core, is_pre) = match cleaned.split_once('-') {
        Some((c, _)) => (c, true),
        None => (cleaned, false),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    (major, minor, patch, is_pre)
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    let (lm, ln, lp, l_pre) = parse_semver(latest);
    let (cm, cn, cp, c_pre) = parse_semver(current);
    match (lm, ln, lp).cmp(&(cm, cn, cp)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => c_pre && !l_pre,
    }
}

/// Строгий белый список хостов для загрузки обновлений (только официальные домены GitHub)
pub fn is_allowed_github_url(url: &str) -> bool {
    let lower = url.trim().to_lowercase();
    if !lower.starts_with("https://") {
        return false;
    }
    let without_scheme = &lower[8..];
    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    host == "github.com"
        || host == "api.github.com"
        || host == "objects.githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

/// Подбирает наиболее подходящий файл релиза под текущую ОС и архитектуру процессора
fn select_best_asset_for_platform(assets: &[GhAsset]) -> Option<UpdateAssetInfo> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;

    let mut scored: Vec<(i32, UpdateAssetInfo)> = Vec::new();
    for asset in assets {
        if !is_allowed_github_url(&asset.browser_download_url) {
            continue;
        }
        let lower = asset.name.to_lowercase();
        let (mut score, kind, is_installer) = if os == "windows" {
            if lower.ends_with(".exe") {
                let mut s = 100;
                if lower.contains("setup") || lower.contains("nsis") {
                    s += 20;
                }
                (s, "exe", true)
            } else if lower.ends_with(".msi") {
                (90, "msi", true)
            } else if lower.ends_with(".zip") && (lower.contains("win") || lower.contains("portable")) {
                (60, "zip", false)
            } else {
                continue;
            }
        } else if os == "linux" {
            if lower.ends_with(".appimage") {
                (100, "appimage", true)
            } else if lower.ends_with(".deb") {
                (90, "deb", true)
            } else if lower.ends_with(".tar.gz") && lower.contains("linux") {
                (55, "tar.gz", false)
            } else {
                continue;
            }
        } else if os == "macos" {
            let is_arm_asset = lower.contains("aarch64") || lower.contains("arm64") || lower.contains("apple");
            let is_x64_asset = lower.contains("x86_64") || lower.contains("x64") || lower.contains("intel");
            let arch_bonus = if arch == "aarch64" {
                if is_arm_asset {
                    30
                } else if is_x64_asset {
                    -40
                } else {
                    0
                }
            } else if is_x64_asset {
                30
            } else if is_arm_asset {
                -40
            } else {
                0
            };

            if lower.ends_with(".dmg") {
                (100 + arch_bonus, "dmg", true)
            } else if lower.ends_with(".zip") && (lower.contains("mac") || lower.contains("darwin") || is_arm_asset || is_x64_asset) {
                (70 + arch_bonus, "zip", false)
            } else {
                continue;
            }
        } else {
            continue;
        };

        // Бонус/штраф за совпадение архитектуры
        if os != "macos" {
            if arch == "x86_64" && (lower.contains("x64") || lower.contains("x86_64") || lower.contains("amd64") || lower.contains("win64")) {
                score += 10;
            } else if arch == "aarch64" && (lower.contains("arm64") || lower.contains("aarch64")) {
                score += 10;
            }
        }

        scored.push((
            score,
            UpdateAssetInfo {
                name: asset.name.clone(),
                download_url: asset.browser_download_url.clone(),
                size_bytes: asset.size,
                is_installer,
                kind: kind.to_string(),
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().next().map(|(_, info)| info)
}

fn sanitize_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("update_package");
    base.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn emit_update_progress(
    app: &AppHandle,
    status: &str,
    percent: f64,
    downloaded_bytes: u64,
    total_bytes: u64,
    message: &str,
    file_path: Option<String>,
) {
    let _ = app.emit(
        "update-download-progress",
        UpdateProgressPayload {
            status: status.to_string(),
            percent,
            downloaded_bytes,
            total_bytes,
            message: message.to_string(),
            file_path,
        },
    );
}

fn decode_percent_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_human_size_to_bytes(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let mut parts = trimmed.split_whitespace();
    let num: f64 = parts.next()?.replace(',', ".").parse().ok()?;
    let unit = parts.next()?.to_ascii_uppercase();
    let mult: f64 = match unit.as_str() {
        "B" | "BYTES" => 1.0,
        "KB" | "KIB" => 1024.0,
        "MB" | "MIB" => 1024.0 * 1024.0,
        "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((num * mult).round().max(0.0) as u64)
}

fn parse_assets_from_expanded_html(html: &str) -> Vec<GhAsset> {
    let mut assets = Vec::new();
    let mut cursor = 0usize;
    while let Some(pos) = html[cursor..].find("href=\"") {
        let href_start = cursor + pos + 6;
        let Some(end_rel) = html[href_start..].find('"') else {
            break;
        };
        let href = &html[href_start..href_start + end_rel];
        cursor = href_start + end_rel + 1;

        if !href.contains("/releases/download/") {
            continue;
        }
        let full_url = if href.starts_with("https://") {
            href.to_string()
        } else if href.starts_with('/') {
            format!("https://github.com{}", href)
        } else {
            continue;
        };
        if !is_allowed_github_url(&full_url) {
            continue;
        }

        let raw_name = href.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
        if raw_name.is_empty() {
            continue;
        }
        let decoded_name = decode_percent_basic(raw_name);

        let li_end = html[cursor..].find("</li>").map(|idx| cursor + idx).unwrap_or((cursor + 2400).min(html.len()));
        let block = &html[cursor..li_end];
        let mut parsed_size = 0u64;
        for span_chunk in block.split('>') {
            let candidate = span_chunk.split('<').next().unwrap_or("").trim();
            if candidate.ends_with(" MB")
                || candidate.ends_with(" GB")
                || candidate.ends_with(" KB")
                || candidate.ends_with(" Bytes")
            {
                if let Some(sz) = parse_human_size_to_bytes(candidate) {
                    parsed_size = sz;
                    break;
                }
            }
        }

        if !assets.iter().any(|a: &GhAsset| a.browser_download_url == full_url) {
            assets.push(GhAsset {
                name: decoded_name,
                browser_download_url: full_url,
                size: parsed_size,
            });
        }
    }
    assets
}

fn extract_xml_tag_value(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let start_pos = xml.find(&open)?;
    let after_open = xml[start_pos..].find('>')? + start_pos + 1;
    let end_pos = xml[after_open..].find(&close)? + after_open;
    Some(xml[after_open..end_pos].trim().to_string())
}

async fn fetch_release_via_github_web(
    client: &reqwest::Client,
    repo: &str,
) -> AppResult<Option<GhRelease>> {
    let latest_web_url = format!("https://github.com/{}/releases/latest", repo);
    let resp = client
        .get(&latest_web_url)
        .header("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .send()
        .await
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Не удалось подключиться к github.com: {}", e)))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(AppError::Anyhow(anyhow::anyhow!(
            "GitHub вернул ошибку HTTP {}",
            resp.status()
        )));
    }

    let final_url = resp.url().as_str().to_string();
    let tag_raw = match final_url.split_once("/releases/tag/") {
        Some((_, after)) => after.split(['?', '#']).next().unwrap_or("").trim().to_string(),
        None => return Ok(None),
    };
    if tag_raw.is_empty() {
        return Ok(None);
    }
    let tag_name = decode_percent_basic(&tag_raw);

    let canonical_repo = final_url
        .strip_prefix("https://github.com/")
        .and_then(|s| s.split("/releases/tag/").next())
        .filter(|s| !s.is_empty())
        .unwrap_or(repo)
        .to_string();

    let expanded_url = format!(
        "https://github.com/{}/releases/expanded_assets/{}",
        canonical_repo, tag_raw
    );
    let assets = match client
        .get(&expanded_url)
        .header("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .header("Accept", "text/html,*/*")
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            let html = r.text().await.unwrap_or_default();
            parse_assets_from_expanded_html(&html)
        }
        _ => Vec::new(),
    };

    let mut release_name: Option<String> = None;
    let mut published_at: Option<String> = None;
    let atom_url = format!("https://github.com/{}/releases.atom", canonical_repo);
    if let Ok(atom_resp) = client
        .get(&atom_url)
        .header("User-Agent", "Mozilla/5.0 (compatible; VideoCutterPro/2.3)")
        .header("Accept", "application/atom+xml,application/xml,text/xml")
        .send()
        .await
    {
        if atom_resp.status().is_success() {
            if let Ok(xml) = atom_resp.text().await {
                let tag_marker = format!("/releases/tag/{}", tag_raw);
                for entry in xml.split("<entry>").skip(1) {
                    if entry.contains(&tag_marker) || entry.contains(&tag_name) {
                        release_name = extract_xml_tag_value(entry, "title");
                        published_at = extract_xml_tag_value(entry, "updated");
                        break;
                    }
                }
            }
        }
    }

    Ok(Some(GhRelease {
        tag_name,
        name: release_name,
        body: None,
        html_url: final_url,
        published_at,
        assets,
    }))
}

#[tauri::command]
pub async fn check_for_updates(
    app_handle: AppHandle,
    state: State<'_, UpdaterState>,
    repo_override: Option<String>,
    ignore_skipped: Option<bool>,
) -> AppResult<UpdateCheckResult> {
    let settings = load_runtime_settings(&app_handle);
    let repo = normalize_github_repo(
        repo_override
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&settings.github_repo),
    );
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let now_ts = current_unix_ts();
    let force_live = ignore_skipped.unwrap_or(false);

    // Для автоматических фоновых проверок используем локальный кэш (TTL 10 минут), чтобы не расходовать лимит GitHub API
    let (cached_for_repo, cached_etag) = {
        let guard = state.cached_release.lock().await;
        match guard.as_ref() {
            Some(entry) if entry.repo.eq_ignore_ascii_case(&repo) => {
                let is_fresh = now_ts.saturating_sub(entry.checked_at) < 600;
                (
                    if !force_live && is_fresh {
                        Some(entry.release.clone())
                    } else {
                        None
                    },
                    entry.etag.clone(),
                )
            }
            _ => (None, None),
        }
    };

    let release_opt: Option<GhRelease> = if let Some(cached) = cached_for_repo {
        Some(cached)
    } else {
        let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
        let client = reqwest::Client::builder()
            .user_agent(format!(
                "VideoCutterPro/{} (+https://github.com/{})",
                current_version, repo
            ))
            .redirect(reqwest::redirect::Policy::limited(8))
            .connect_timeout(std::time::Duration::from_secs(12))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Ошибка создания HTTP-клиента: {}", e)))?;

        let mut req = client
            .get(&api_url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(ref etag) = cached_etag {
            req = req.header("If-None-Match", etag);
        }

        let mut fetched_release: Option<GhRelease> = None;
        let mut api_err_msg: Option<String> = None;
        let mut try_web_fallback = false;
        let mut new_etag: Option<String> = cached_etag.clone();

        match req.send().await {
            Ok(response) => {
                let status = response.status();
                if status == reqwest::StatusCode::NOT_MODIFIED {
                    let guard = state.cached_release.lock().await;
                    if let Some(entry) = guard.as_ref().filter(|e| e.repo.eq_ignore_ascii_case(&repo)) {
                        fetched_release = Some(entry.release.clone());
                    } else {
                        try_web_fallback = true;
                    }
                } else if status.is_success() {
                    new_etag = response
                        .headers()
                        .get(reqwest::header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.to_string());
                    match response.json::<GhRelease>().await {
                        Ok(rel) => fetched_release = Some(rel),
                        Err(e) => {
                            api_err_msg = Some(format!("Не удалось разобрать ответ GitHub Releases: {}", e));
                            try_web_fallback = true;
                        }
                    }
                } else if status == reqwest::StatusCode::NOT_FOUND {
                    // Проверяем веб-страницу на случай редиректа/кэша GitHub; если и там нет — релизов пока нет
                    try_web_fallback = true;
                } else {
                    // HTTP 403 Forbidden / 429 Too Many Requests (лимит API 60 req/hr) или 5xx -> переключаемся на прямой веб-запрос github.com
                    api_err_msg = Some(format!("GitHub API вернул ошибку HTTP {}", status));
                    try_web_fallback = true;
                }
            }
            Err(e) => {
                api_err_msg = Some(format!(
                    "Не удалось связаться с GitHub API для проверки обновлений: {}",
                    e
                ));
                try_web_fallback = true;
            }
        }

        let final_release = if try_web_fallback {
            match fetch_release_via_github_web(&client, &repo).await {
                Ok(Some(web_rel)) => Some(web_rel),
                Ok(None) => None,
                Err(web_err) => {
                    return Err(AppError::Anyhow(anyhow::anyhow!(
                        "{}. Резервная проверка github.com тоже не удалась: {}",
                        api_err_msg.unwrap_or_else(|| "GitHub API недоступен".to_string()),
                        web_err
                    )));
                }
            }
        } else {
            fetched_release
        };

        if let Some(ref rel) = final_release {
            let mut guard = state.cached_release.lock().await;
            *guard = Some(CachedReleaseEntry {
                repo: repo.clone(),
                etag: new_etag,
                checked_at: now_ts,
                release: rel.clone(),
            });
        }

        final_release
    };

    let Some(release) = release_opt else {
        return Ok(UpdateCheckResult {
            current_version: current_version.clone(),
            latest_version: current_version,
            has_update: false,
            release_name: String::new(),
            release_notes: String::new(),
            release_url: format!("https://github.com/{}/releases", repo),
            published_at: String::new(),
            skipped: false,
            asset: None,
            github_repo: repo,
            checked_at: now_ts,
        });
    };

    let latest_version = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let has_update = is_newer_version(&latest_version, &current_version);
    let skipped = !force_live
        && settings
            .skipped_version
            .as_deref()
            .map(|s| s.trim_start_matches(['v', 'V']) == latest_version)
            .unwrap_or(false);

    let asset = select_best_asset_for_platform(&release.assets);
    let release_notes = release
        .body
        .unwrap_or_default()
        .lines()
        .take(28)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    let release_url = if release.html_url.trim().is_empty() {
        format!("https://github.com/{}/releases/latest", repo)
    } else {
        release.html_url
    };

    Ok(UpdateCheckResult {
        current_version,
        latest_version,
        has_update,
        release_name: release.name.unwrap_or_else(|| release.tag_name.clone()),
        release_notes,
        release_url,
        published_at: release.published_at.unwrap_or_default(),
        skipped,
        asset,
        github_repo: repo,
        checked_at: now_ts,
    })
}

#[tauri::command]
pub async fn skip_update_version(app_handle: AppHandle, version: Option<String>) -> AppResult<()> {
    let mut settings = load_runtime_settings(&app_handle);
    settings.skipped_version = version
        .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|s| !s.is_empty());
    let _ = save_runtime_settings_to_disk(&app_handle, &settings)?;
    Ok(())
}

#[tauri::command]
pub async fn cancel_update_download(state: State<'_, UpdaterState>) -> AppResult<()> {
    let mut flag = state.downloading.lock().await;
    *flag = false;
    Ok(())
}

#[tauri::command]
pub async fn open_external_url(url: String) -> AppResult<()> {
    if !is_allowed_github_url(&url) {
        return Err(AppError::Anyhow(anyhow::anyhow!(
            "Разрешено открывать только ссылки GitHub."
        )));
    }
    open_path_or_url(&url)
}

fn open_path_or_url(target: &str) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    let res = std::process::Command::new("cmd")
        .args(["/C", "start", "", target])
        .spawn();
    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open").arg(target).spawn();
    #[cfg(target_os = "linux")]
    let res = std::process::Command::new("xdg-open").arg(target).spawn();

    res.map(|_| ()).map_err(|e| {
        AppError::Anyhow(anyhow::anyhow!(
            "Не удалось открыть '{}' средствами системы: {}",
            target,
            e
        ))
    })
}

fn reveal_file_in_folder(path: &Path) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    let res = std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.display()))
        .spawn();
    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open")
        .args(["-R", &path.to_string_lossy()])
        .spawn();
    #[cfg(target_os = "linux")]
    let res = {
        let dir = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open").arg(dir).spawn()
    };

    res.map(|_| ()).map_err(|e| {
        AppError::Anyhow(anyhow::anyhow!(
            "Не удалось открыть папку с обновлением: {}",
            e
        ))
    })
}

fn launch_downloaded_update(path: &Path, kind: &str) -> AppResult<String> {
    #[cfg(target_os = "windows")]
    {
        if kind == "exe" {
            std::process::Command::new(path).spawn().map_err(|e| {
                AppError::Anyhow(anyhow::anyhow!("Не удалось запустить установщик: {}", e))
            })?;
            return Ok("Установщик запущен. Закройте приложение, если потребуется завершить замену файлов.".to_string());
        }
        if kind == "msi" {
            std::process::Command::new("msiexec")
                .args(["/i", &path.to_string_lossy()])
                .spawn()
                .map_err(|e| {
                    AppError::Anyhow(anyhow::anyhow!("Не удалось запустить MSI-установщик: {}", e))
                })?;
            return Ok("MSI-установщик запущен.".to_string());
        }
        reveal_file_in_folder(path)?;
        return Ok("Портативный архив скачан и открыт в проводнике.".to_string());
    }

    #[cfg(target_os = "linux")]
    {
        if kind == "appimage" {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(path, perms);
            }
            reveal_file_in_folder(path)?;
            return Ok("Новый AppImage скачан, отмечен как исполняемый и показан в файловом менеджере.".to_string());
        }
        if kind == "deb" {
            open_path_or_url(&path.to_string_lossy())?;
            return Ok("Пакет .deb открыт в системном установщике.".to_string());
        }
        reveal_file_in_folder(path)?;
        return Ok("Архив обновления скачан и показан в файловом менеджере.".to_string());
    }

    #[cfg(target_os = "macos")]
    {
        if kind == "dmg" {
            open_path_or_url(&path.to_string_lossy())?;
            return Ok("Образ .dmg открыт для установки новой версии.".to_string());
        }
        reveal_file_in_folder(path)?;
        return Ok("Архив обновления скачан и показан в Finder.".to_string());
    }
}

#[tauri::command]
pub async fn download_and_launch_update(
    app_handle: AppHandle,
    state: State<'_, UpdaterState>,
    asset: UpdateAssetInfo,
) -> AppResult<String> {
    if !is_allowed_github_url(&asset.download_url) {
        return Err(AppError::Anyhow(anyhow::anyhow!(
            "Отклонён недоверенный адрес загрузки (разрешён только GitHub)."
        )));
    }

    {
        let mut active = state.downloading.lock().await;
        if *active {
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "Загрузка обновления уже выполняется."
            )));
        }
        *active = true;
    }

    let safe_name = sanitize_filename(&asset.name);
    let updates_dir = std::env::temp_dir().join("video_cutter_updates");
    let dest_path = updates_dir.join(&safe_name);
    let part_path = updates_dir.join(format!("{}.part", safe_name));
    let _ = tokio::fs::create_dir_all(&updates_dir).await;

    let app_clone = app_handle.clone();
    let flag_arc = state.downloading.clone();
    let asset_clone = asset.clone();

    let result: AppResult<String> = async {
        emit_update_progress(
            &app_clone,
            "downloading",
            0.0,
            0,
            asset_clone.size_bytes,
            &format!("Подключение к GitHub: {}", safe_name),
            None,
        );

        let client = reqwest::Client::builder()
            .user_agent(format!("VideoCutterPro/{}", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::limited(12))
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(3600))
            .build()
            .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Ошибка создания HTTP-клиента: {}", e)))?;

        let response = client
            .get(&asset_clone.download_url)
            .send()
            .await
            .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Ошибка загрузки обновления: {}", e)))?;

        if !response.status().is_success() {
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "GitHub вернул ошибку HTTP {} при скачивании пакета.",
                response.status()
            )));
        }

        let total_bytes = response.content_length().unwrap_or(asset_clone.size_bytes);
        let mut file = File::create(&part_path).await.map_err(AppError::Io)?;
        let mut stream = response.bytes_stream();
        let mut downloaded = 0u64;
        let mut last_pct = -1.0f64;

        while let Some(chunk_res) = stream.next().await {
            if !*flag_arc.lock().await {
                let _ = tokio::fs::remove_file(&part_path).await;
                emit_update_progress(
                    &app_clone,
                    "cancelled",
                    0.0,
                    downloaded,
                    total_bytes,
                    "Загрузка обновления отменена.",
                    None,
                );
                return Err(AppError::Anyhow(anyhow::anyhow!("Отменено пользователем")));
            }
            let chunk = chunk_res
                .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Сбой потока загрузки: {}", e)))?;
            file.write_all(&chunk).await.map_err(AppError::Io)?;
            downloaded += chunk.len() as u64;
            if total_bytes > 0 {
                let pct = (downloaded as f64 / total_bytes as f64 * 100.0).clamp(0.0, 99.9);
                if pct - last_pct >= 0.8 || pct >= 99.9 {
                    last_pct = pct;
                    emit_update_progress(
                        &app_clone,
                        "downloading",
                        pct,
                        downloaded,
                        total_bytes,
                        &format!("Скачивание {}: {:.0}%", safe_name, pct),
                        None,
                    );
                }
            }
        }

        file.flush().await.map_err(AppError::Io)?;
        drop(file);

        emit_update_progress(
            &app_clone,
            "verifying",
            100.0,
            downloaded,
            total_bytes,
            "Проверка скачанного файла...",
            None,
        );

        if downloaded < 100_000 || (total_bytes > 0 && downloaded < total_bytes) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "Файл обновления скачался не полностью ({} из {} байт).",
                downloaded,
                total_bytes
            )));
        }

        if dest_path.exists() {
            let _ = tokio::fs::remove_file(&dest_path).await;
        }
        tokio::fs::rename(&part_path, &dest_path)
            .await
            .map_err(AppError::Io)?;

        let dest_str = dest_path.to_string_lossy().to_string();
        emit_update_progress(
            &app_clone,
            "launching",
            100.0,
            downloaded,
            total_bytes,
            "Запуск установщика обновления...",
            Some(dest_str.clone()),
        );

        let launch_msg = launch_downloaded_update(&dest_path, &asset_clone.kind)?;
        emit_update_progress(
            &app_clone,
            "completed",
            100.0,
            downloaded,
            total_bytes,
            &launch_msg,
            Some(dest_str),
        );
        Ok(launch_msg)
    }
    .await;

    {
        let mut active = state.downloading.lock().await;
        *active = false;
    }

    if let Err(ref e) = result {
        if !e.to_string().contains("Отменено пользователем") {
            let _ = tokio::fs::remove_file(&part_path).await;
            emit_update_progress(
                &app_handle,
                "failed",
                0.0,
                0,
                asset.size_bytes,
                &e.to_string(),
                None,
            );
        }
    }

    result
}
