// src-tauri/src/main.rs
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod error;
mod ffmpeg;
mod whisper;
mod analyzer;
pub mod audio_analyzer;
pub mod virality_ranker;
mod text_analyzer;
pub mod subtitles_parser;
pub mod bumpers;
pub mod ass_subtitles;
mod render;
pub mod pipeline;
pub mod logger;
mod commands;
mod models;
pub mod runtime_settings;
pub mod updater;

#[cfg(target_os = "windows")]
use tauri::Manager;

pub struct AppState {
    pub cancel_tx: tokio::sync::broadcast::Sender<()>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    
    log::info!("Запуск бэкенда видеорезака на Tauri 2 + Tokio рантайме...");

    const MAX_BROADCAST_RECEIVERS: usize = 16;
    let (cancel_tx, _) = tokio::sync::broadcast::channel(MAX_BROADCAST_RECEIVERS);

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(AppState { cancel_tx })
        .manage(models::init_models_state())
        .manage(updater::init_updater_state())
        .invoke_handler(tauri::generate_handler![
            commands::extract_audio,
            commands::transcribe_audio,
            commands::analyze_video,
            commands::start_pipeline,
            commands::render_clips_from_fragments,
            commands::repair_selected_fragments,
            commands::get_project_smm_metadata,
            commands::regenerate_clip_smm,
            commands::generate_subtitles_only,
            commands::parse_custom_subtitles,
            commands::parse_custom_subtitles_content,
            commands::render_bumper_preview,
            commands::save_bumper_config,
            commands::load_bumper_config,
            commands::probe_audio_file_duration,
            commands::export_bumper_preset_bundle,
            commands::import_bumper_preset_bundle,
            commands::get_video_metadata,
            commands::cancel_pipeline,
            commands::open_folder,
            commands::get_openai_profiles,
            commands::save_openai_profiles,
            commands::fetch_openai_models,
            models::get_models_status,
            models::download_model,
            models::delete_model,
            models::cancel_model_download,
            models::add_custom_model,
            models::remove_custom_model,
            runtime_settings::get_runtime_settings,
            runtime_settings::save_runtime_settings,
            runtime_settings::reset_runtime_settings,
            runtime_settings::get_default_app_paths,
            updater::check_for_updates,
            updater::download_and_launch_update,
            updater::cancel_update_download,
            updater::skip_update_version,
            updater::open_external_url
        ])
        .setup(|app| {
            let augmented_path = logger::build_sidecar_env_path(app.handle());
            std::env::set_var("PATH", &augmented_path);

            // На Windows гарантируем наличие DLL рядом с бинарниками sidecar
            #[cfg(target_os = "windows")]
            {
                if let (Ok(exe_path), Ok(res_dir)) = (std::env::current_exe(), app.path().resource_dir()) {
                    if let Some(exe_dir) = exe_path.parent() {
                        for candidate_dir in [res_dir.clone(), res_dir.join("resources"), exe_dir.join("resources")] {
                            if let Ok(entries) = std::fs::read_dir(&candidate_dir) {
                                for entry in entries.flatten() {
                                    let p = entry.path();
                                    if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("dll")).unwrap_or(false) {
                                        if let Some(fname) = p.file_name() {
                                            if fname != "placeholder.dll" {
                                                let dest = exe_dir.join(fname);
                                                if !dest.exists() {
                                                    let _ = std::fs::copy(&p, &dest);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            log::info!("Приложение проинициализировано. Ожидание команд...");
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("Критическая ошибка работы Tauri: {}", e))?;

    Ok(())
}
