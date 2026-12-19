// src-tauri/src/runtime_settings.rs
//! Централизованное хранилище настроек запуска приложения и локальных ИИ-движков.
//! Все параметры хранятся в `app_data_dir()/runtime_settings.json` и безопасно применяются
//! к `llama-cli`, `llama-vision`, `whisper`, директориям моделей, кэша и готовых клипов.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use crate::error::{AppError, AppResult};

pub const DEFAULT_GITHUB_REPO: &str = "svatowl-tech/Free-local-shorts-cutter";

fn default_compute_backend() -> String {
    "auto".to_string()
}

fn default_gpu_layers() -> i32 {
    99
}

fn default_context_size() -> u32 {
    4096
}

fn default_auto_check_updates() -> bool {
    true
}

fn default_github_repo() -> String {
    DEFAULT_GITHUB_REPO.to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RuntimeSettings {
    /// Режим ускорения: "auto" | "cpu" | "cuda" | "vulkan"
    #[serde(default = "default_compute_backend")]
    pub compute_backend: String,
    /// Количество слоёв, выгружаемых на GPU (`-ngl`, 0..=99)
    #[serde(default = "default_gpu_layers")]
    pub gpu_layers: i32,
    /// Количество потоков CPU (`-t`, 0 = автоматический подбор)
    #[serde(default)]
    pub cpu_threads: u32,
    /// Размер контекстного окна LLM / Vision (`-c`, 1024..=32768)
    #[serde(default = "default_context_size")]
    pub context_size: u32,
    /// Дополнительные флаги CLI для `llama-cli` / `llama-vision`
    #[serde(default)]
    pub extra_llama_args: String,
    /// Пользовательская папка хранения/загрузки моделей ИИ
    #[serde(default)]
    pub custom_models_dir: Option<String>,
    /// Пользовательская папка кэша проектов (субтитры, оценки, аудиопрофиль, Vision v3)
    #[serde(default)]
    pub custom_cache_dir: Option<String>,
    /// Пользовательская папка сохранения готовых клипов
    #[serde(default)]
    pub custom_output_dir: Option<String>,
    /// Автоматически проверять обновления на GitHub при запуске
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
    /// GitHub-репозиторий для проверки релизов в формате `owner/repo`
    #[serde(default = "default_github_repo")]
    pub github_repo: String,
    /// Версия, которую пользователь попросил пропустить для уведомлений
    #[serde(default)]
    pub skipped_version: Option<String>,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            compute_backend: default_compute_backend(),
            gpu_layers: default_gpu_layers(),
            cpu_threads: 0,
            context_size: default_context_size(),
            extra_llama_args: String::new(),
            custom_models_dir: None,
            custom_cache_dir: None,
            custom_output_dir: None,
            auto_check_updates: default_auto_check_updates(),
            github_repo: default_github_repo(),
            skipped_version: None,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct DefaultPathsInfo {
    pub models_dir: String,
    pub cache_dir: String,
    pub output_dir: String,
    pub settings_file: String,
    pub cpu_logical_cores: usize,
}

fn clean_opt_path(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn normalize_github_repo(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_end_matches('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() == 2
        && parts[0].chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && parts[1].chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        format!("{}/{}", parts[0], parts[1])
    } else {
        DEFAULT_GITHUB_REPO.to_string()
    }
}

pub fn sanitize_runtime_settings(mut s: RuntimeSettings) -> RuntimeSettings {
    let backend_lower = s.compute_backend.trim().to_lowercase();
    s.compute_backend = match backend_lower.as_str() {
        "cpu" | "cuda" | "vulkan" | "auto" => backend_lower,
        _ => "auto".to_string(),
    };
    s.gpu_layers = s.gpu_layers.clamp(0, 99);
    s.cpu_threads = s.cpu_threads.min(128);
    s.context_size = s.context_size.clamp(1024, 32768);
    s.extra_llama_args = s.extra_llama_args.trim().to_string();
    s.custom_models_dir = clean_opt_path(s.custom_models_dir);
    s.custom_cache_dir = clean_opt_path(s.custom_cache_dir);
    s.custom_output_dir = clean_opt_path(s.custom_output_dir);
    s.github_repo = normalize_github_repo(&s.github_repo);
    s.skipped_version = clean_opt_path(s.skipped_version);
    s
}

pub fn get_settings_file_path(app_handle: &AppHandle) -> PathBuf {
    let base = app_handle
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("VideoCutterPro"));
    base.join("runtime_settings.json")
}

pub fn load_runtime_settings(app_handle: &AppHandle) -> RuntimeSettings {
    let path = get_settings_file_path(app_handle);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<RuntimeSettings>(&raw) {
            return sanitize_runtime_settings(parsed);
        }
    }
    RuntimeSettings::default()
}

pub fn save_runtime_settings_to_disk(
    app_handle: &AppHandle,
    settings: &RuntimeSettings,
) -> AppResult<RuntimeSettings> {
    let clean = sanitize_runtime_settings(settings.clone());
    let path = get_settings_file_path(app_handle);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(AppError::Io)?;
    }
    let json = serde_json::to_string_pretty(&clean)
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!("Ошибка сериализации настроек: {}", e)))?;
    std::fs::write(&path, json).map_err(AppError::Io)?;
    Ok(clean)
}

/// Проверяет доступность папки для записи (при необходимости создаёт её)
pub fn is_dir_writable_safe(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".vc_write_probe");
    match std::fs::write(&probe, b"ok") {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Возвращает эффективный флаг `-t` (потоки CPU)
pub fn effective_cpu_threads(settings: &RuntimeSettings) -> usize {
    if settings.cpu_threads > 0 {
        settings.cpu_threads as usize
    } else {
        std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4)
    }
}

/// Возвращает `(effective_use_gpu, ngl_string)` с учётом выбранного режима ускорения
pub fn effective_gpu_config(settings: &RuntimeSettings, caller_requests_gpu: bool) -> (bool, String) {
    match settings.compute_backend.as_str() {
        "cpu" => (false, "0".to_string()),
        "cuda" | "vulkan" => {
            if !caller_requests_gpu {
                (false, "0".to_string())
            } else {
                let layers = settings.gpu_layers.clamp(0, 99);
                (layers > 0, layers.to_string())
            }
        }
        _ => {
            if !caller_requests_gpu {
                (false, "0".to_string())
            } else {
                let layers = settings.gpu_layers.clamp(0, 99);
                (layers > 0, layers.to_string())
            }
        }
    }
}

/// Возвращает безопасный контекст для `llama-cli` (не ниже `min_ctx`)
pub fn effective_context_size(settings: &RuntimeSettings, min_ctx: u32) -> String {
    settings.context_size.max(min_ctx).min(32768).to_string()
}

/// Разбирает строку дополнительных флагов `llama` в безопасный вектор аргументов без вызова shell.
/// Блокирует опасные разделители команд (`;`, `|`, `&`, `` ` ``, `$`, `<`, `>`, переводы строк).
pub fn parse_safe_extra_llama_args(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let forbidden = [';', '|', '&', '`', '$', '>', '<', '\n', '\r'];
    if trimmed.chars().any(|c| forbidden.contains(&c)) {
        return Err(
            "Дополнительные флаги не могут содержать символы ; | & ` $ < > или переводы строк."
                .to_string(),
        );
    }

    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quote: Option<char> = None;

    for ch in trimmed.chars() {
        match in_quote {
            Some(q) if ch == q => {
                in_quote = None;
            }
            Some(_) => {
                current.push(ch);
            }
            None if ch == '"' || ch == '\'' => {
                in_quote = Some(ch);
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            None => {
                current.push(ch);
            }
        }
    }

    if in_quote.is_some() {
        return Err("В дополнительных флагах не закрыта кавычка.".to_string());
    }
    if !current.is_empty() {
        args.push(current);
    }

    Ok(args)
}

/// Возвращает дополнительные переменные окружения для выбранного бэкенда ускорения
pub fn backend_env_overrides(settings: &RuntimeSettings, use_gpu: bool) -> Vec<(&'static str, &'static str)> {
    let mut envs = Vec::new();
    if !use_gpu || settings.compute_backend == "cpu" {
        envs.push(("CUDA_VISIBLE_DEVICES", ""));
        envs.push(("GGML_CUDA_NO_PINNED", "1"));
        envs.push(("GGML_VK_VISIBLE_DEVICES", ""));
    } else if settings.compute_backend == "cuda" {
        envs.push(("GGML_VK_VISIBLE_DEVICES", ""));
    } else if settings.compute_backend == "vulkan" {
        envs.push(("CUDA_VISIBLE_DEVICES", ""));
    }
    envs
}

/// Возвращает пользовательскую папку кэша для конкретного видео (если задана в настройках и доступна)
pub fn resolve_project_cache_dir(
    app_handle: &AppHandle,
    video_parent_dir: &Path,
    file_stem: &str,
) -> PathBuf {
    let settings = load_runtime_settings(app_handle);
    if let Some(ref custom) = settings.custom_cache_dir {
        let base = PathBuf::from(custom);
        let candidate = base.join(format!("{}_Проект", file_stem));
        if is_dir_writable_safe(&candidate) {
            return candidate;
        }
    }
    let fallback = video_parent_dir.join(format!("{}_Проект", file_stem));
    let _ = std::fs::create_dir_all(&fallback);
    fallback
}

/// Возвращает пользовательскую папку сохранения готовых клипов (приоритет: параметр запуска -> Настройки запуска -> папка проекта)
pub fn resolve_clips_output_dir(
    app_handle: &AppHandle,
    config_output_dir: Option<&str>,
    video_parent_dir: &Path,
    default_clips_root: &Path,
) -> PathBuf {
    if let Some(custom) = config_output_dir.map(str::trim) {
        if !custom.is_empty() && custom != "output_cuts/" && custom != "output_cuts" {
            let p = PathBuf::from(custom);
            return if p.is_absolute() {
                p
            } else {
                video_parent_dir.join(p)
            };
        }
    }
    let settings = load_runtime_settings(app_handle);
    if let Some(ref global_out) = settings.custom_output_dir {
        let p = PathBuf::from(global_out);
        if is_dir_writable_safe(&p) {
            return p;
        }
    }
    default_clips_root.to_path_buf()
}

#[tauri::command]
pub async fn get_runtime_settings(app_handle: AppHandle) -> AppResult<RuntimeSettings> {
    Ok(load_runtime_settings(&app_handle))
}

#[tauri::command]
pub async fn save_runtime_settings(
    app_handle: AppHandle,
    settings: RuntimeSettings,
) -> AppResult<RuntimeSettings> {
    if let Err(msg) = parse_safe_extra_llama_args(&settings.extra_llama_args) {
        return Err(AppError::Anyhow(anyhow::anyhow!(msg)));
    }
    if let Some(ref dir_str) = settings.custom_models_dir {
        let trimmed = dir_str.trim();
        if !trimmed.is_empty() && !is_dir_writable_safe(Path::new(trimmed)) {
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "Папка моделей недоступна для записи: {}",
                trimmed
            )));
        }
    }
    if let Some(ref dir_str) = settings.custom_cache_dir {
        let trimmed = dir_str.trim();
        if !trimmed.is_empty() && !is_dir_writable_safe(Path::new(trimmed)) {
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "Папка кэша недоступна для записи: {}",
                trimmed
            )));
        }
    }
    if let Some(ref dir_str) = settings.custom_output_dir {
        let trimmed = dir_str.trim();
        if !trimmed.is_empty() && !is_dir_writable_safe(Path::new(trimmed)) {
            return Err(AppError::Anyhow(anyhow::anyhow!(
                "Папка готовых клипов недоступна для записи: {}",
                trimmed
            )));
        }
    }
    let saved = save_runtime_settings_to_disk(&app_handle, &settings)?;
    crate::logger::emit_log(
        &app_handle,
        "System",
        "info",
        &format!(
            "✓ Сохранены настройки запуска: режим={}, -ngl={}, -t={}, -c={}, автообновление={}",
            saved.compute_backend,
            saved.gpu_layers,
            if saved.cpu_threads == 0 {
                "auto".to_string()
            } else {
                saved.cpu_threads.to_string()
            },
            saved.context_size,
            if saved.auto_check_updates { "вкл" } else { "выкл" }
        ),
    );
    Ok(saved)
}

#[tauri::command]
pub async fn reset_runtime_settings(app_handle: AppHandle) -> AppResult<RuntimeSettings> {
    let defaults = RuntimeSettings::default();
    save_runtime_settings_to_disk(&app_handle, &defaults)
}

#[tauri::command]
pub async fn get_default_app_paths(app_handle: AppHandle) -> AppResult<DefaultPathsInfo> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("VideoCutterPro"));
    let logical_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    Ok(DefaultPathsInfo {
        models_dir: app_data.join("models").to_string_lossy().to_string(),
        cache_dir: "Рядом с исходным видео (<имя>_Проект)".to_string(),
        output_dir: "Внутри папки проекта (Готовые клипы)".to_string(),
        settings_file: get_settings_file_path(&app_handle).to_string_lossy().to_string(),
        cpu_logical_cores: logical_cores,
    })
}
