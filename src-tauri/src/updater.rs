// src-tauri/src/updater.rs
//! Проверка, автоскачивание и запуск обновлений через GitHub Releases API.
//! Работает напрямую с существующими релизами (Windows NSIS/MSI/ZIP, Linux AppImage/DEB/tar.gz, macOS DMG/ZIP)
//! без необходимости хранить приватные ключи цифровой подписи.

use std::path::{Path, PathBuf};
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

#[derive(Clone)]
pub struct UpdaterState {
    pub downloading: Arc<Mutex<bool>>,
}

pub fn init_updater_state() -> UpdaterState {
    UpdaterState {
        downloading: Arc::new(Mutex::new(false)),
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

#[derive(Deserialize, Debug)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize, Debug)]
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
        let mut score: i32 = 0;
        let (kind, is_installer) = if os == "windows" {
            if lower.ends_with(".exe") {
                score = 100;
                if lower.contains("setup") || lower.contains("nsis") {
                    score += 20;
                }
                ("exe", true)
            } else if lower.ends_with(".msi") {
                score = 90;
                ("msi", true)
            } else if lower.ends_with(".zip") && (lower.contains("win") || lower.contains("portable")) {
                score = 60;
                ("zip", false)
            } else {
                continue;
            }
        } else if os == "linux" {
            if lower.ends_with(".appimage") {
                score = 100;
                ("appimage", true)
            } else if lower.ends_with(".deb") {
                score = 90;
                ("deb", true)
            } else if lower.ends_with(".tar.gz") && lower.contains("linux") {
                score = 55;
                ("tar.gz", false)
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
                score = 100 + arch_bonus;
                ("dmg", true)
            } else if lower.ends_with(".zip") && (lower.contains("mac") || lower.contains("darwin") || is_arm_asset || is_x64_asset) {
                score = 70 + arch_bonus;
                ("zip", false)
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

#[tauri::command]
pub async fn check_for_updates(
    app_handle: AppHandle,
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
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);

    let client = reqwest::Client::builder()
        .user_agent(format!("VideoCutterPro/{}", current_version))
        .connect_timeout(std::time::Duration::from_secs(12))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Ошибка создания HTTP-клиента: {}", e)))?;

    let response = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| {
            AppError::Anyhow(anyhow::anyhow!(
                "Не удалось связаться с GitHub для проверки обновлений: {}",
                e
            ))
        })?;

    if response.status() == reqwest::StatusCode::NOT_FOUND {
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
            checked_at: current_unix_ts(),
        });
    }

    if !response.status().is_success() {
        return Err(AppError::Anyhow(anyhow::anyhow!(
            "GitHub API вернул ошибку HTTP {}",
            response.status()
        )));
    }

    let release: GhRelease = response.json().await.map_err(|e| {
        AppError::Anyhow(anyhow::anyhow!(
            "Не удалось разобрать ответ GitHub Releases: {}",
            e
        ))
    })?;

    let latest_version = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let has_update = is_newer_version(&latest_version, &current_version);
    let skipped = !ignore_skipped.unwrap_or(false)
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
        checked_at: current_unix_ts(),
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
