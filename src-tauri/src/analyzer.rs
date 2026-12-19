// src-tauri/src/analyzer.rs
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tauri_plugin_shell::ShellExt;
use tauri_plugin_shell::process::CommandEvent;
use serde::{Deserialize, Serialize};
use crate::error::{AppResult, AppError};
use tokio::sync::broadcast::Receiver;

/// Структурированная визуальная оценка ключевого кадра от локальной Vision-модели
/// (сырые признаки независимы от темы/пресета ИИ, чтобы кэш позволял мгновенное перевзвешивание)
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct VisionAssessment {
    /// Интенсивность экшена, боя, погони или взрыва (0..=10)
    pub action: u8,
    /// Накал эмоции, шока, смеха или драмы (0..=10)
    pub emotion: u8,
    /// Визуальная зацепка / хук кадра (0..=10)
    pub hook: u8,
    /// Диалог, крупный план или спор
    pub is_dialogue: bool,
    /// Технический кадр (титры, заставка, пауза, чёрный/статичный экран)
    pub is_technical: bool,
    /// Скрин интерфейса, график или реклама
    pub is_ui_or_ad: bool,
    /// Короткая фактическая подпись кадра (1 предложение)
    #[serde(default)]
    pub summary: String,
    /// Режим разбора ответа модели: "kv" | "json" | "fallback"
    #[serde(default)]
    pub parse_mode: String,
}

/// Профиль весов визуальных признаков под выбранную тему / пресет ИИ
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisionWeightProfile {
    AnimeAction,
    HumorDrama,
    DialogueDebate,
    MoneyCases,
    Universal,
}

impl VisionWeightProfile {
    pub fn label(self) -> &'static str {
        match self {
            VisionWeightProfile::AnimeAction => "Аниме / Экшен",
            VisionWeightProfile::HumorDrama => "Юмор / Драма",
            VisionWeightProfile::DialogueDebate => "Спор / Подкаст",
            VisionWeightProfile::MoneyCases => "Деньги / Кейсы",
            VisionWeightProfile::Universal => "Универсальный",
        }
    }
}

/// Результат взвешивания сырой карточки VisionAssessment под конкретную тему/пресет ИИ
#[derive(Clone, Debug)]
pub struct VisionWeightResult {
    pub profile: VisionWeightProfile,
    pub profile_label: &'static str,
    /// Итоговая поправка рейтинга клипа/сцены
    pub total_delta: f64,
    /// Поправка компоненты визуального хука в ранжировщике виральности
    pub hook_delta: f64,
    /// Поправка эмоциональной компоненты в ранжировщике виральности
    pub emotion_delta: f64,
    /// Поправка/штраф за технический кадр или нерелевантный UI/рекламу
    pub penalty_delta: f64,
    /// Короткое пояснение для подробных логов
    pub note: Option<&'static str>,
}

/// Определяет профиль весов визуального анализа по тексту активного пресета или пользовательского промпта ИИ
pub fn detect_vision_weight_profile(ai_prompt: Option<&str>) -> VisionWeightProfile {
    let raw = ai_prompt.unwrap_or("").trim().to_lowercase().replace('ё', "е");
    if raw.is_empty() {
        return VisionWeightProfile::Universal;
    }

    let has_any = |keys: &[&str]| keys.iter().any(|k| raw.contains(k));

    // Деньги / цифры / кейсы / бизнес проверяем рано, чтобы графики не штрафовались как реклама
    if has_any(&[
        "деньг", "доход", "прибыл", "выручк", "заработ", "крипт", "инвест", "бирж",
        "график", "кейс", "цифр", "бизнес", "маркетинг", "финанс", "метрик", "аналитик",
        "экономик", "продаж", "стартап", "money", "business", "finance", "chart", "metric",
        "case", "revenue", "profit",
    ]) {
        return VisionWeightProfile::MoneyCases;
    }

    let is_action = has_any(&[
        "экшен", "экшн", "бой", "битв", "драк", "сражен", "погон", "взрыв", "боев",
        "файтинг", "сакуга", "action", "fight", "battle", "chase", "explosion", "sakuga",
        "shonen", "сенен",
    ]);
    let is_anime = has_any(&["аниме", "анимаци", "anime", "manga", "манг", "тайтл"]);
    let is_humor_drama = has_any(&[
        "юмор", "смешн", "смех", "шутк", "комеди", "прикол", "драм", "шок", "эмоци",
        "сенсац", "слез", "реакци", "трогательн", "humor", "funny", "comedy", "drama",
        "shock", "emotion", "meme", "мем",
    ]);
    let is_dialogue = has_any(&[
        "спор", "дебат", "подкаст", "интервью", "разговор", "обсужд", "мнен", "конфликт",
        "разбор", "лекци", "диалог", "цитат", "podcast", "interview", "debate", "talk",
    ]);

    if is_action || (is_anime && !is_humor_drama && !is_dialogue) {
        VisionWeightProfile::AnimeAction
    } else if is_humor_drama {
        VisionWeightProfile::HumorDrama
    } else if is_dialogue {
        VisionWeightProfile::DialogueDebate
    } else {
        VisionWeightProfile::Universal
    }
}

/// Прозрачно рассчитывает поправку рейтинга по сырым оценкам VisionAssessment и активному профилю темы
pub fn evaluate_vision_assessment(
    v: &VisionAssessment,
    profile: VisionWeightProfile,
) -> VisionWeightResult {
    // Центрируем оценки 0..10 вокруг нейтрального уровня 4.0:
    // спокойные сцены (2–4) дают небольшой минус/ноль, яркие (7–10) — ощутимый плюс.
    let a_n = (((v.action.min(10) as f64) - 4.0) / 6.0).clamp(-0.65, 1.0);
    let e_n = (((v.emotion.min(10) as f64) - 4.0) / 6.0).clamp(-0.65, 1.0);
    let h_n = (((v.hook.min(10) as f64) - 4.0) / 6.0).clamp(-0.65, 1.0);

    let (hook_delta, emotion_delta, dialogue_bonus, tech_penalty, ui_penalty, mut note) =
        match profile {
            VisionWeightProfile::AnimeAction => (
                (a_n * 0.14 + h_n * 0.10).clamp(-0.10, 0.22),
                (e_n * 0.08).clamp(-0.05, 0.09),
                if v.is_dialogue { 0.0 } else { 0.01 },
                if v.is_technical { -0.32 } else { 0.0 },
                if v.is_ui_or_ad { -0.22 } else { 0.0 },
                None,
            ),
            VisionWeightProfile::HumorDrama => (
                (h_n * 0.09 + a_n * 0.04).clamp(-0.08, 0.14),
                (e_n * 0.16).clamp(-0.08, 0.18),
                if v.is_dialogue { 0.05 } else { 0.0 },
                if v.is_technical { -0.30 } else { 0.0 },
                if v.is_ui_or_ad { -0.18 } else { 0.0 },
                None,
            ),
            VisionWeightProfile::DialogueDebate => (
                (h_n * 0.08 + a_n * 0.02).clamp(-0.06, 0.11),
                (e_n * 0.13).clamp(-0.06, 0.14),
                if v.is_dialogue { 0.09 } else { -0.02 },
                if v.is_technical { -0.30 } else { 0.0 },
                if v.is_ui_or_ad { -0.08 } else { 0.0 },
                None,
            ),
            VisionWeightProfile::MoneyCases => {
                // В бизнес/кейс-видео графики и интерфейсы не штрафуются как реклама
                let (ui_adj, ui_note) = if v.is_ui_or_ad {
                    if v.hook >= 5 {
                        (0.04, Some("график не оштрафован"))
                    } else {
                        (0.0, Some("UI/график допущен"))
                    }
                } else {
                    (0.0, None)
                };
                (
                    (h_n * 0.11 + a_n * 0.03).clamp(-0.06, 0.15),
                    (e_n * 0.08).clamp(-0.05, 0.10),
                    if v.is_dialogue { 0.04 } else { 0.0 },
                    if v.is_technical { -0.30 } else { 0.0 },
                    ui_adj,
                    ui_note,
                )
            }
            VisionWeightProfile::Universal => (
                (h_n * 0.09 + a_n * 0.07).clamp(-0.08, 0.16),
                (e_n * 0.10).clamp(-0.06, 0.12),
                if v.is_dialogue { 0.03 } else { 0.0 },
                if v.is_technical { -0.28 } else { 0.0 },
                if v.is_ui_or_ad { -0.16 } else { 0.0 },
                None,
            ),
        };

    if v.is_technical {
        note = Some("штраф за титры/паузу");
    } else if v.is_ui_or_ad && ui_penalty < -0.05 {
        note = Some("штраф за UI/рекламу");
    }

    let penalty_delta = tech_penalty + ui_penalty;
    let total_delta = (hook_delta + emotion_delta + dialogue_bonus + penalty_delta).clamp(-0.36, 0.25);

    VisionWeightResult {
        profile,
        profile_label: profile.label(),
        total_delta,
        hook_delta,
        emotion_delta,
        penalty_delta,
        note,
    }
}

/// Форматирует наглядную строку подробного лога со всеми 6 признаками и сдвигом рейтинга
pub fn format_vision_assessment_log(
    v: &VisionAssessment,
    weight: &VisionWeightResult,
    old_score: f64,
    new_score: f64,
) -> String {
    let yn = |b: bool| if b { "да" } else { "нет" };
    let delta = new_score - old_score;
    let note_prefix = match weight.note {
        Some(n) => format!("{} ", n),
        None => "рейтинг ".to_string(),
    };
    let mode_suffix = if v.parse_mode == "fallback" {
        " [резервный разбор]"
    } else {
        ""
    };
    format!(
        "Vision [ЭКШЕН {}/10 | ЭМОЦИЯ {}/10 | ХУК {}/10 | ДИАЛОГ: {} | ТЕХ: {} | UI/РЕКЛАМА: {}] — профиль «{}» → {}{:.2} -> {:.2} ({:+.2}){}",
        v.action,
        v.emotion,
        v.hook,
        yn(v.is_dialogue),
        yn(v.is_technical),
        yn(v.is_ui_or_ad),
        weight.profile_label,
        note_prefix,
        old_score,
        new_score,
        delta,
        mode_suffix
    )
}

/// Формирует машинночитаемые теги сцены для поля `SceneCandidate::actions`
pub fn build_vision_action_tags(v: &VisionAssessment) -> Vec<String> {
    let mut tags = vec!["vision_verified".to_string()];
    if v.action >= 7 {
        tags.push("action_high".to_string());
    } else if v.action >= 4 {
        tags.push("action_mid".to_string());
    }
    if v.emotion >= 7 {
        tags.push("emotion_peak".to_string());
    } else if v.emotion >= 4 {
        tags.push("emotion_mid".to_string());
    }
    if v.hook >= 7 {
        tags.push("visual_hook".to_string());
    }
    if v.is_dialogue {
        tags.push("dialogue_closeup".to_string());
    }
    if v.is_technical {
        tags.push("tech_frame".to_string());
    }
    if v.is_ui_or_ad {
        tags.push("ui_or_ad".to_string());
    }
    tags
}

/// Превращает структурированную визуальную оценку в понятные русские теги для SMM-названий, описаний и хештегов
pub fn vision_assessment_to_ru_tags(v: &VisionAssessment) -> Vec<&'static str> {
    let mut tags = Vec::new();
    if v.action >= 8 {
        tags.push("взрывной экшен и динамичный бой");
    } else if v.action >= 6 {
        tags.push("динамичная экшен-сцена");
    }
    if v.emotion >= 8 {
        tags.push("яркий эмоциональный пик и шок");
    } else if v.emotion >= 6 {
        tags.push("выразительные эмоции крупным планом");
    }
    if v.hook >= 8 {
        tags.push("цепляющий визуальный кадр-зацепка");
    }
    if v.is_dialogue {
        tags.push("крупный план диалога");
    }
    if v.is_ui_or_ad {
        tags.push("разбор интерфейса и графиков");
    }
    if v.is_technical {
        tags.push("заставка или титры");
    }
    tags
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SceneCandidate {
    pub timestamp_sec: f64,
    pub description: String,
    pub intensity: f64,
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_assessment: Option<VisionAssessment>,
}

#[derive(Serialize, Clone, Debug)]
pub struct AnalyzerProgressPayload {
    pub percent: f64,
    pub stage: String,
    pub current_frame: u32,
    pub total_frames: u32,
}

#[derive(Deserialize, Debug)]
struct LlamaOutput {
    #[serde(default)]
    description: String,
    #[serde(default)]
    intensity: f64,
    #[serde(default)]
    #[allow(dead_code)]
    actions: Vec<String>,
}

/// Выполняет комплексный мультимодальный анализ видео:
/// 1) Двухфакторный поиск динамичных сцен по всей длительности видео (FFmpeg Scene Detect + Audio Energy).
/// 2) Если установлена совместимая Vision-модель (Moondream 2 / LLaVA Phi-3 Mini + mmproj) —
///    извлекает точные кадры в точках лучших сцен-кандидатов и проводит нейросетевой визуальный анализ каждого кадра через `llama-vision`.
pub async fn analyze_video(
    video_path: PathBuf,
    model_path: Option<PathBuf>,
    app_handle: AppHandle,
    cancel_rx: Receiver<()>,
) -> AppResult<Vec<SceneCandidate>> {
    analyze_video_with_prompt(video_path, model_path, None, app_handle, cancel_rx).await
}

pub async fn analyze_video_with_prompt(
    video_path: PathBuf,
    model_path: Option<PathBuf>,
    ai_prompt: Option<&str>,
    app_handle: AppHandle,
    mut cancel_rx: Receiver<()>,
) -> AppResult<Vec<SceneCandidate>> {
    let active_profile = detect_vision_weight_profile(ai_prompt);
    crate::logger::emit_log(
        &app_handle,
        "Analyzer",
        "info",
        &format!(
            "Запуск анализа видео-сцен: '{}' (профиль визуальных весов: «{}»)",
            video_path.display(),
            active_profile.label()
        ),
    );

    // 1. Сначала выполняем полноразмерный двухфакторный поиск сцен-хайлайтов по всей длине видео (00:00 .. конец серии)
    let mut base_scenes = run_two_factor_scene_analysis(
        video_path.clone(),
        app_handle.clone(),
        cancel_rx.resubscribe(),
    )
    .await?;

    if base_scenes.is_empty() {
        return Ok(base_scenes);
    }

    let shell = app_handle.shell();
    let vision_pair = crate::models::resolve_vision_model_and_projector(
        &app_handle,
        model_path.as_deref().and_then(|p| p.to_str()),
    );
    let has_vision_sidecar = shell.sidecar("llama-vision").is_ok()
        || shell.sidecar("llama-cli").is_ok();

    if vision_pair.is_none() || !has_vision_sidecar {
        if vision_pair.is_none() {
            let pref_str = model_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if pref_str.contains("qwen2-vl") || pref_str.contains("qwen-vl") {
                crate::logger::emit_log(
                    &app_handle,
                    "Analyzer",
                    "warn",
                    "Модель Qwen2-VL использует архитектуру 'qwen2vl', несовместимую с движком llama-vision (llava-cli). Скачайте в Менеджере ИИ-Моделей совместимую Vision-модель 'Moondream 2 Vision' или 'LLaVA Phi-3 Mini'.",
                );
            }
        }
        return Ok(base_scenes);
    }

    let (resolved_model, resolved_mmproj) = vision_pair.unwrap();
    crate::logger::emit_log(
        &app_handle,
        "Analyzer",
        "info",
        &format!(
            "Обнаружена совместимая Vision-модель: '{}' с проектором '{}'. Запуск нейросетевого визуального анализа топ-сцен...",
            resolved_model.file_name().unwrap_or_default().to_string_lossy(),
            resolved_mmproj.file_name().unwrap_or_default().to_string_lossy()
        ),
    );

    // Полный нейросетевой анализ всех найденных сцен-кандидатов через Vision AI (Moondream2 / LLaVA)
    // без искусственных ограничений (если найдено 15 сцен — анализируются все 15)
    let mut top_indices: Vec<usize> = (0..base_scenes.len()).collect();
    top_indices.sort_unstable();

    crate::logger::emit_log(
        &app_handle,
        "Analyzer",
        "info",
        &format!(
            "Полный нейросетевой Vision AI анализ всех {} найденных сцен-кандидатов (без искусственных ограничений)...",
            base_scenes.len()
        ),
    );

    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros();
    let pid = std::process::id();
    let temp_dir = std::env::temp_dir().join(format!("video_cutter_frames_{}_{}", pid, ts));
    let _ = tokio::fs::create_dir_all(&temp_dir).await;

    let sidecar_name = if shell.sidecar("llama-vision").is_ok() {
        "llama-vision"
    } else {
        "llama-cli"
    };

    // Компактная плоская рубрика «КЛЮЧ: значение» — надёжнее JSON на компактных локальных VLM (Moondream 2 / LLaVA Phi-3 Mini)
    let vqa_prompt = "\n\nQuestion: Rate this video frame strictly in this exact format:\nACTION: 0-10 (fight, chase, explosion, fast motion)\nEMOTION: 0-10 (shock, laugh, anger, crying, drama)\nHOOK: 0-10 (striking visual hook or climax)\nDIALOGUE: yes or no (close-up talk, debate, faces)\nTECH: yes or no (credits, title card, pause, black screen)\nUI_AD: yes or no (app screen, chart, banner, ad)\nDESC: one short sentence.\n\nAnswer:";
    let total_vision = top_indices.len() as u32;
    let mut enriched_count = 0usize;

    for (step_idx, &scene_idx) in top_indices.iter().enumerate() {
        if cancel_rx.try_recv().is_ok() {
            let _ = tokio::fs::remove_dir_all(&temp_dir).await;
            return Err(AppError::Pipeline("Анализ отменен пользователем.".to_string()));
        }

        let scene_ts = base_scenes[scene_idx].timestamp_sec;
        let frame_path = temp_dir.join(format!("scene_{:02}.jpg", step_idx + 1));

        // 1. Быстрое точечное извлечение кадра в точке сцены (-ss перед -i)
        if let Ok(ffmpeg_cmd) = shell.sidecar("ffmpeg") {
            let cmd = ffmpeg_cmd
                .env("PATH", crate::logger::build_sidecar_env_path(&app_handle))
                .args([
                    "-nostdin",
                    "-y",
                    "-ss",
                    &format!("{:.2}", scene_ts),
                    "-i",
                    &video_path.to_string_lossy(),
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=384:-2",
                    "-q:v",
                    "4",
                    &frame_path.to_string_lossy(),
                ]);
            if let Ok((mut rx, _child)) = cmd.spawn() {
                while let Some(ev) = rx.recv().await {
                    if matches!(ev, CommandEvent::Terminated(_)) {
                        break;
                    }
                }
            }
        }

        if !frame_path.exists() {
            continue;
        }

        let current_frame = (step_idx + 1) as u32;
        let percent = 90.0 + (current_frame as f64 / total_vision as f64) * 10.0;
        let _ = app_handle.emit(
            "analyzer-progress",
            AnalyzerProgressPayload {
                percent,
                stage: "analyzing_keyframes".to_string(),
                current_frame,
                total_frames: total_vision,
            },
        );

        let rt_settings = crate::runtime_settings::load_runtime_settings(&app_handle);
        let (eff_gpu, vision_ngl) = crate::runtime_settings::effective_gpu_config(&rt_settings, true);
        let vision_threads = crate::runtime_settings::effective_cpu_threads(&rt_settings).to_string();
        let vision_ctx = crate::runtime_settings::effective_context_size(&rt_settings, 2048);

        let llama_cmd = match shell.sidecar(sidecar_name) {
            Ok(cmd) => {
                let mut builder = cmd.env("PATH", crate::logger::build_sidecar_env_path(&app_handle));
                for (k, v) in crate::runtime_settings::backend_env_overrides(&rt_settings, eff_gpu) {
                    builder = builder.env(k, v);
                }
                let mut args = vec![
                    "-m".to_string(),
                    resolved_model.to_string_lossy().to_string(),
                    "--mmproj".to_string(),
                    resolved_mmproj.to_string_lossy().to_string(),
                    "--image".to_string(),
                    frame_path.to_string_lossy().to_string(),
                    "-e".to_string(),
                    "-p".to_string(),
                    vqa_prompt.to_string(),
                    "-ngl".to_string(),
                    vision_ngl,
                    "-t".to_string(),
                    vision_threads,
                    "--temp".to_string(),
                    "0.1".to_string(),
                    "-c".to_string(),
                    vision_ctx,
                    "-n".to_string(),
                    "110".to_string(),
                ];
                if let Ok(extra) = crate::runtime_settings::parse_safe_extra_llama_args(&rt_settings.extra_llama_args) {
                    args.extend(extra);
                }
                builder.args(args)
            }
            Err(_) => break,
        };

        if let Ok((mut rx, child)) = llama_cmd.spawn() {
            let app_handle_clone = app_handle.clone();
            let analyze_future = async {
                let mut stdout_accum = String::new();
                let mut stderr_accum = String::new();
                while let Some(event) = rx.recv().await {
                    match event {
                        CommandEvent::Stdout(bytes) => {
                            stdout_accum.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        CommandEvent::Stderr(bytes) => {
                            crate::logger::emit_stream_lines(&app_handle_clone, "Analyzer", "debug", &bytes);
                            stderr_accum.push_str(&String::from_utf8_lossy(&bytes));
                        }
                        CommandEvent::Terminated(payload) => {
                            if payload.code == Some(0) {
                                return Ok(stdout_accum);
                            } else {
                                let err_msg = format!(
                                    "llama-vision завершился с кодом {:?}: {}",
                                    payload.code,
                                    stderr_accum.lines().last().unwrap_or("")
                                );
                                return Err(AppError::Pipeline(err_msg));
                            }
                        }
                        _ => {}
                    }
                }
                Err(AppError::Pipeline("Процесс анализа кадра прервался".to_string()))
            };

            let output_raw = tokio::select! {
                res = analyze_future => res.ok(),
                _ = cancel_rx.recv() => {
                    let _ = child.kill();
                    let _ = tokio::fs::remove_dir_all(&temp_dir).await;
                    return Err(AppError::Pipeline("Анализ отменен пользователем.".to_string()));
                }
            };

            if let Some(out) = output_raw {
                if let Some(assessment) = parse_vision_assessment(&out) {
                    enriched_count += 1;
                    let weight = evaluate_vision_assessment(&assessment, active_profile);
                    let old_int = base_scenes[scene_idx].intensity;
                    let new_int = (old_int + weight.total_delta).clamp(0.15, 0.98);
                    base_scenes[scene_idx].intensity = new_int;

                    let desc_piece = if !assessment.summary.trim().is_empty() {
                        assessment.summary.trim().to_string()
                    } else {
                        vision_assessment_to_ru_tags(&assessment).join(", ")
                    };
                    if !desc_piece.is_empty() {
                        base_scenes[scene_idx].description = format!(
                            "{} | Vision: {}",
                            base_scenes[scene_idx].description, desc_piece
                        );
                    }

                    for tag in build_vision_action_tags(&assessment) {
                        if !base_scenes[scene_idx].actions.contains(&tag) {
                            base_scenes[scene_idx].actions.push(tag);
                        }
                    }

                    let log_line = format_vision_assessment_log(&assessment, &weight, old_int, new_int);
                    base_scenes[scene_idx].vision_assessment = Some(assessment);

                    crate::logger::emit_log(
                        &app_handle,
                        "Analyzer",
                        "info",
                        &format!(
                            "✓ [кадр {}/{} @ {:.1}с] {}",
                            current_frame, total_vision, scene_ts, log_line
                        ),
                    );
                } else {
                    crate::logger::emit_log(
                        &app_handle,
                        "Analyzer",
                        "debug",
                        &format!(
                            "Vision AI [кадр {}/{} @ {:.1}с]: ответ модели отфильтрован как нерелевантный/отказ («{}»)",
                            current_frame, total_vision, scene_ts, out.trim().replace(['\r', '\n'], " ")
                        ),
                    );
                }
            }
        }
    }

    let _ = tokio::fs::remove_dir_all(&temp_dir).await;

    if enriched_count > 0 {
        crate::logger::emit_log(
            &app_handle,
            "Analyzer",
            "info",
            &format!(
                "✓ Vision AI успешно проанализировал и обогатил {} ключевых сцен.",
                enriched_count
            ),
        );
    }

    let _ = app_handle.emit(
        "analyzer-progress",
        AnalyzerProgressPayload {
            percent: 100.0,
            stage: "complete".to_string(),
            current_frame: total_vision,
            total_frames: total_vision,
        },
    );

    Ok(base_scenes)
}

/// Парсит числовой рейтинг `0..=10` из фрагмента вида `"8"`, `"8/10"`, `"8.5 out of 10"`
fn parse_score_0_10(raw: &str) -> Option<u8> {
    let cleaned = raw.trim().replace(',', ".");
    let mut num_buf = String::new();
    let mut started = false;
    for ch in cleaned.chars() {
        if ch.is_ascii_digit() || (ch == '.' && started) {
            num_buf.push(ch);
            started = true;
        } else if started {
            break;
        }
    }
    if num_buf.is_empty() {
        return None;
    }
    let val: f64 = num_buf.parse().ok()?;
    Some(val.round().clamp(0.0, 10.0) as u8)
}

/// Парсит бинарный флаг из английских и русских вариантов (`yes/no`, `да/нет`, `true/false`, `1/0`)
fn parse_bool_flag(raw: &str) -> Option<bool> {
    let lower = raw
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
        .replace('ё', "е");
    let first_word = lower
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty())
        .unwrap_or("");
    match first_word {
        "yes" | "y" | "true" | "1" | "да" => Some(true),
        "no" | "n" | "false" | "0" | "нет" => Some(false),
        _ => None,
    }
}

/// Уровень 1 парсера: плоский формат `ACTION: 8`, `EMOTION: 6`, `HOOK: 7`, `DIALOGUE: no`, `TECH: no`, `UI_AD: no`, `DESC: ...`
fn parse_vision_kv(raw_out: &str) -> Option<VisionAssessment> {
    let mut text = raw_out.trim().to_string();
    if let Some(ans_pos) = text.rfind("Answer:") {
        text = text[ans_pos + 7..].trim().to_string();
    }
    // Если модель выдала поля в одну строку через `|` или `;`, разбиваем на строки
    let normalized = text.replace(['|', ';'], "\n");

    let mut action: Option<u8> = None;
    let mut emotion: Option<u8> = None;
    let mut hook: Option<u8> = None;
    let mut is_dialogue: Option<bool> = None;
    let mut is_technical: Option<bool> = None;
    let mut is_ui_or_ad: Option<bool> = None;
    let mut summary = String::new();
    let mut matched_fields = 0usize;

    for line in normalized.lines() {
        let trimmed = line.trim().trim_start_matches(['-', '*', '•', ' ']);
        let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k_raw
            .trim()
            .to_uppercase()
            .replace([' ', '-', '_'], "");
        let val = v_raw.trim();
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "ACTION" | "FIGHT" | "ЭКШЕН" | "ЭКШН" => {
                if let Some(s) = parse_score_0_10(val) {
                    action = Some(s);
                    matched_fields += 1;
                }
            }
            "EMOTION" | "EMO" | "ЭМОЦИЯ" | "ЭМОЦИИ" => {
                if let Some(s) = parse_score_0_10(val) {
                    emotion = Some(s);
                    matched_fields += 1;
                }
            }
            "HOOK" | "IMPACT" | "ХУК" => {
                if let Some(s) = parse_score_0_10(val) {
                    hook = Some(s);
                    matched_fields += 1;
                }
            }
            "DIALOGUE" | "DIALOG" | "TALK" | "ДИАЛОГ" => {
                if let Some(b) = parse_bool_flag(val) {
                    is_dialogue = Some(b);
                    matched_fields += 1;
                }
            }
            "TECH" | "TECHNICAL" | "CREDITS" | "ТЕХ" => {
                if let Some(b) = parse_bool_flag(val) {
                    is_technical = Some(b);
                    matched_fields += 1;
                }
            }
            "UIAD" | "UI" | "AD" | "ADS" | "CHART" | "UIРЕКЛАМА" | "РЕКЛАМА" => {
                if let Some(b) = parse_bool_flag(val) {
                    is_ui_or_ad = Some(b);
                    matched_fields += 1;
                }
            }
            "DESC" | "DESCRIPTION" | "SUMMARY" | "ОПИСАНИЕ" => {
                let clean_desc = format_clean_vision_summary(val.trim_matches(['"', '\'', '`', ' ']), 112);
                if clean_desc.len() >= 8 {
                    summary = clean_desc;
                    matched_fields += 1;
                }
            }
            _ => {}
        }
    }

    // Требуем хотя бы 2 распознанных поля рубрики, чтобы случайный текст с двоеточием не дал ложного срабатывания
    if matched_fields < 2 {
        return None;
    }

    // Если часть полей модель не дописала — аккуратно дополняем их из текстового описания (если есть)
    let fallback_from_desc = if !summary.is_empty() {
        Some(derive_assessment_from_text(&summary))
    } else {
        None
    };

    let act_val = action
        .or_else(|| fallback_from_desc.as_ref().map(|f| f.action))
        .unwrap_or(4);
    let emo_val = emotion
        .or_else(|| fallback_from_desc.as_ref().map(|f| f.emotion))
        .unwrap_or(4);
    let hook_val = hook
        .or_else(|| fallback_from_desc.as_ref().map(|f| f.hook))
        .unwrap_or(((act_val as u16 + emo_val as u16) / 2) as u8);

    Some(VisionAssessment {
        action: act_val.min(10),
        emotion: emo_val.min(10),
        hook: hook_val.min(10),
        is_dialogue: is_dialogue
            .or_else(|| fallback_from_desc.as_ref().map(|f| f.is_dialogue))
            .unwrap_or(false),
        is_technical: is_technical
            .or_else(|| fallback_from_desc.as_ref().map(|f| f.is_technical))
            .unwrap_or(false),
        is_ui_or_ad: is_ui_or_ad
            .or_else(|| fallback_from_desc.as_ref().map(|f| f.is_ui_or_ad))
            .unwrap_or(false),
        summary,
        parse_mode: "kv".to_string(),
    })
}

/// Уровень 2 парсера: JSON-объект (поддерживает и новую схему оценок, и устаревший `LlamaOutput`)
fn parse_vision_json(raw_out: &str) -> Option<VisionAssessment> {
    let trimmed = raw_out.trim();
    let json_start = trimmed.find('{')?;
    let json_end = trimmed.rfind('}')?;
    if json_start >= json_end {
        return None;
    }
    let slice = &trimmed[json_start..=json_end];
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(slice) {
        let obj = val.as_object()?;
        let get_u8 = |keys: &[&str]| -> Option<u8> {
            for k in keys {
                if let Some(v) = obj.get(*k) {
                    if let Some(n) = v.as_f64() {
                        return Some(n.round().clamp(0.0, 10.0) as u8);
                    }
                    if let Some(s) = v.as_str() {
                        if let Some(n) = parse_score_0_10(s) {
                            return Some(n);
                        }
                    }
                }
            }
            None
        };
        let get_bool = |keys: &[&str]| -> Option<bool> {
            for k in keys {
                if let Some(v) = obj.get(*k) {
                    if let Some(b) = v.as_bool() {
                        return Some(b);
                    }
                    if let Some(s) = v.as_str() {
                        if let Some(b) = parse_bool_flag(s) {
                            return Some(b);
                        }
                    }
                    if let Some(n) = v.as_i64() {
                        return Some(n != 0);
                    }
                }
            }
            None
        };
        let summary = ["desc", "description", "summary"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(|v| v.as_str()))
            .map(|s| format_clean_vision_summary(s.trim(), 112))
            .unwrap_or_default();

        let action = get_u8(&["action", "action_score"]);
        let emotion = get_u8(&["emotion", "emotion_score"]);
        let hook = get_u8(&["hook", "hook_score"]);
        let is_dialogue = get_bool(&["dialogue", "is_dialogue"]);
        let is_technical = get_bool(&["tech", "technical", "is_technical"]);
        let is_ui_or_ad = get_bool(&["ui_ad", "ui", "ad", "is_ui_or_ad"]);

        if action.is_some() || emotion.is_some() || hook.is_some() || is_technical.is_some() || is_ui_or_ad.is_some() {
            let derived = if !summary.is_empty() {
                Some(derive_assessment_from_text(&summary))
            } else {
                None
            };
            let act_v = action.or_else(|| derived.as_ref().map(|d| d.action)).unwrap_or(4);
            let emo_v = emotion.or_else(|| derived.as_ref().map(|d| d.emotion)).unwrap_or(4);
            let hook_v = hook
                .or_else(|| derived.as_ref().map(|d| d.hook))
                .unwrap_or(((act_v as u16 + emo_v as u16) / 2) as u8);
            return Some(VisionAssessment {
                action: act_v,
                emotion: emo_v,
                hook: hook_v,
                is_dialogue: is_dialogue.or_else(|| derived.as_ref().map(|d| d.is_dialogue)).unwrap_or(false),
                is_technical: is_technical.or_else(|| derived.as_ref().map(|d| d.is_technical)).unwrap_or(false),
                is_ui_or_ad: is_ui_or_ad.or_else(|| derived.as_ref().map(|d| d.is_ui_or_ad)).unwrap_or(false),
                summary,
                parse_mode: "json".to_string(),
            });
        }
    }

    // Совместимость со старым JSON-форматом { description, intensity, actions }
    if let Ok(parsed) = serde_json::from_str::<LlamaOutput>(slice) {
        if !parsed.description.trim().is_empty() {
            let mut derived = derive_assessment_from_text(&parsed.description);
            if parsed.intensity > 0.0 {
                let scaled = (parsed.intensity * 10.0).round().clamp(0.0, 10.0) as u8;
                derived.hook = scaled.max(derived.hook);
            }
            derived.summary = format_clean_vision_summary(parsed.description.trim(), 112);
            derived.parse_mode = "json".to_string();
            return Some(derived);
        }
    }
    None
}

/// Детерминированно извлекает гибридную оценку `0..=10` + `Да/Нет` из текстового описания кадра (для резервного режима)
fn derive_assessment_from_text(clean: &str) -> VisionAssessment {
    let lower = clean.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();

    let count_hits = |terms: &[&str]| -> usize {
        terms.iter().filter(|&&t| words.contains(&t)).count()
    };

    let action_high = [
        "fight", "fighting", "battle", "attack", "explosion", "exploding", "fire", "flame",
        "blood", "monster", "kaiju", "laser", "lightning", "chase", "chasing", "crash", "leaps",
    ];
    let action_mid = [
        "weapon", "sword", "blade", "gun", "pistol", "rifle", "knife", "running", "runs",
        "jumping", "flying", "smoke", "marching", "aircraft", "plane", "motorcycle", "robot", "cyber",
    ];
    let emotion_high = [
        "scream", "screaming", "angry", "furious", "shock", "shocked", "crying", "cry",
        "tears", "terrified", "horror", "laughing", "laugh", "skull", "intense", "dramatic",
    ];
    let emotion_mid = [
        "smiling", "smiles", "smile", "smirk", "surprised", "sad", "happy", "eyes", "glowing", "face",
    ];
    let dialogue_terms = [
        "talking", "speaks", "speaking", "conversation", "interview", "podcast", "microphone",
        "arguing", "debate", "closeup", "portrait", "sitting", "sits", "desk", "table",
    ];
    let ui_terms = [
        "screenshot", "chart", "graph", "spreadsheet", "dashboard", "website", "webpage",
        "interface", "browser", "banner", "advertisement", "logo", "slide", "presentation",
        "menu", "app", "monitor", "software",
    ];

    let is_technical = lower.contains("opening song")
        || lower.contains("ending song")
        || lower.contains("opening credits")
        || lower.contains("end credits")
        || lower.contains("title screen")
        || lower.contains("title card")
        || lower.contains("black screen")
        || lower.contains("blank screen")
        || lower.contains("loading screen")
        || lower.contains("pause screen");

    let is_ui_or_ad = count_hits(&ui_terms) >= 1
        || lower.contains("user interface")
        || lower.contains("bar chart")
        || lower.contains("line graph")
        || lower.contains("subscribe button")
        || lower.contains("qr code");

    let is_dialogue = !is_technical && (count_hits(&dialogue_terms) >= 1 || lower.contains("close-up") || lower.contains("close up"));

    let act_h = count_hits(&action_high);
    let act_m = count_hits(&action_mid);
    let emo_h = count_hits(&emotion_high);
    let emo_m = count_hits(&emotion_mid);

    let action = if is_technical {
        0
    } else {
        (2 + act_h * 3 + act_m * 2).min(10) as u8
    };
    let emotion = if is_technical {
        1
    } else {
        (2 + emo_h * 3 + emo_m).min(10) as u8
    };
    let hook = if is_technical {
        1
    } else {
        let base = action.max(emotion);
        let boost = if lower.contains("glowing") || lower.contains("neon") || lower.contains("explosion") || is_ui_or_ad {
            1
        } else {
            0
        };
        (base + boost).min(10)
    };

    VisionAssessment {
        action,
        emotion,
        hook,
        is_dialogue,
        is_technical,
        is_ui_or_ad,
        summary: format_clean_vision_summary(clean, 112),
        parse_mode: "fallback".to_string(),
    }
}

/// Трёхуровневый отказоустойчивый парсер ответа `llama-vision` (Moondream 2 / LLaVA Phi-3 Mini):
/// 1) плоская рубрика `KEY: value`, 2) JSON-объект, 3) резервный разбор очищенного описания.
pub fn parse_vision_assessment(raw_out: &str) -> Option<VisionAssessment> {
    let trimmed = raw_out.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(kv) = parse_vision_kv(trimmed) {
        return Some(kv);
    }

    if let Some(json_res) = parse_vision_json(trimmed) {
        return Some(json_res);
    }

    parse_vision_description_fallback(trimmed)
}

/// Уровень 3 парсера: очищает свободное описание кадра VQA-модели от галлюцинаций и отказов
/// и выводит структурированную оценку `VisionAssessment` по визуальному словарю.
fn parse_vision_description_fallback(raw_out: &str) -> Option<VisionAssessment> {
    let trimmed = raw_out.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 2. Очищаем текстовый ответ VQA-модели от эха промпта и вводных шаблонов
    let mut clean = trimmed
        .replace(['\r', '\n'], " ")
        .replace("towards the Assistant", "towards the camera")
        .replace("the Assistant", "the viewer");
    if let Some(ans_pos) = clean.rfind("Answer:") {
        clean = clean[ans_pos + 7..].trim().to_string();
    }

    // Очищаем префиксы персонажей вроде 'ASSISTANT: ', 'CHILD: ', 'USER: '
    for prefix in ["ASSISTANT:", "CHILD:", "USER:", "BOT:", "SYSTEM:"] {
        if let Some(pos) = clean.find(prefix) {
            clean = clean[pos + prefix.len()..].trim().to_string();
        }
    }

    // Если модель выдала шаблонный отказ про видео, но в конце описала сам кадр ("...It is a still image of a skull...")
    for marker in [
        "It is a still image of ",
        "The image shows ",
        "In this image, ",
        "This image shows ",
    ] {
        if let Some(pos) = clean.find(marker) {
            clean = clean[pos..].trim().to_string();
            break;
        }
    }

    let mut clean = clean.trim().to_string();

    // Если модель начала ответ с выдуманного заголовка в кавычках
    // (например «"LEGENDARY PICTURE OF THE COMMANDER" A person's hand holds a piece of paper...»
    // или «"SAGA OF TANGA THE ENLIGHTENED" album cover, featuring a dark gray background...»),
    // вырезаем закавыченный заголовок, сохраняя реальное описание кадра
    if clean.starts_with('"') {
        if let Some(close_q) = clean[1..].find('"') {
            if close_q <= 55 {
                let after_q = clean[close_q + 2..].trim_start_matches([':', '-', ',', ' ']);
                if after_q.len() >= 18 {
                    let mut chars = after_q.chars();
                    clean = match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => after_q.to_string(),
                    };
                }
            }
        }
    }

    let mut clean = clean
        .trim()
        .trim_matches(['"', '\'', '`', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    // Если модель поставила в начало выдуманный КАПС-заголовок через двоеточие
    // (например «OASIAN MARITIME HOPES: A bustling harbor scene in OASIAN MARITIME HOPES, featuring...»),
    // вырезаем этот заголовок и его повтор внутри предложения
    if let Some(colon_idx) = clean.find(':') {
        let prefix = clean[..colon_idx].trim();
        let prefix_alphas: Vec<char> = prefix.chars().filter(|c| c.is_alphabetic()).collect();
        if !prefix_alphas.is_empty()
            && prefix.len() <= 42
            && prefix_alphas.iter().all(|c| c.is_uppercase())
            && !matches!(
                prefix,
                "PIT" | "MAN" | "WOMAN" | "GIRL" | "BOY" | "SOLDIER" | "VOICE" | "TITLE" | "TEXT"
            )
        {
            let mut rest = clean[colon_idx + 1..].trim().to_string();
            let in_pat_comma = format!(" in {},", prefix);
            let in_pat_plain = format!(" in {}", prefix);
            rest = rest.replace(&in_pat_comma, ",");
            rest = rest.replace(&in_pat_plain, "");
            rest = rest.replace(prefix, "").split_whitespace().collect::<Vec<_>>().join(" ");
            clean = rest;
        }
    }

    // Если модель поставила КАПС-заголовок в начале без двоеточия перед стандартным зачином
    // (например «HISTORIC TRAIN STATION The image depicts a historic train station...»)
    for start_marker in [" The image ", " This image ", " In this ", " A ", " An "] {
        if let Some(pos) = clean.find(start_marker) {
            if (4..=42).contains(&pos) {
                let prefix = clean[..pos].trim();
                let prefix_alphas: Vec<char> = prefix.chars().filter(|c| c.is_alphabetic()).collect();
                if prefix_alphas.len() >= 4 && prefix_alphas.iter().all(|c| c.is_uppercase()) {
                    clean = clean[pos + 1..].trim().to_string();
                    break;
                }
            }
        }
    }

    // Если модель после валидного описания кадра попыталась процитировать нечитаемый текст на бумаге/вывеске в кавычках
    // (например «A person's hand holds a piece of paper with German text, "Абзагания КАРОСТА...»),
    // отрезаем цитату после запятой и очищаем одиночные кавычки вокруг коротких названий («sign reading "HOMA" in Japanese»)
    if let Some(q_comma_pos) = clean.find(", \"") {
        if q_comma_pos >= 24 {
            clean = format!("{}.", clean[..q_comma_pos].trim_end_matches(['.', ',', ' ']));
        }
    }
    if clean.contains('"') {
        clean = clean.replace('"', "");
    }

    // Если модель после валидного описания кадра дописала псевдо-диалог («...casting a warm glow. GUEST: A figure...», «...hand on his head. MAN: ...», «...ASSISTANT'S GUESSER: ...»),
    // отрезаем этот хвост до проверки стоп-слов
    for role_tail in [
        " GUEST:",
        " HOST:",
        " SPEAKER:",
        " USER:",
        " ASSISTANT:",
        " ASSISTANT'S",
        " QUESTION:",
        " ANSWER:",
        " MAN:",
        " WOMAN:",
        " FRIEND:",
        " GIRL:",
        " BOY:",
        " SOLDIER:",
        " VOICE:",
        " PIT:",
        " TITLE:",
        " TEXT:",
    ] {
        if let Some(pos) = clean.find(role_tail) {
            let prefix = clean[..pos].trim();
            if prefix.len() >= 20 {
                clean = prefix.to_string();
            }
        }
    }

    let lower = clean.to_lowercase();
    if clean.len() < 8 {
        return None;
    }

    // Отсекаем капслок-галлюцинации и псевдо-субтитры вроде «DADDISH THIEF" PIT: "UNDERMANDED GENRES»
    let alpha_total = clean.chars().filter(|c| c.is_alphabetic()).count();
    let upper_total = clean.chars().filter(|c| c.is_uppercase()).count();
    if alpha_total < 6 || (upper_total * 100 / alpha_total.max(1)) > 35 {
        return None;
    }
    if clean.contains("PIT:")
        || clean.contains("MAN:")
        || clean.contains("WOMAN:")
        || clean.contains("GIRL:")
        || clean.contains("BOY:")
        || clean.contains("SOLDIER:")
        || clean.contains("VOICE:")
        || clean.contains("TITLE:")
        || clean.contains("TEXT:")
    {
        return None;
    }

    // 3. Строгий фильтр отказов, галлюцинаций и шаблонных ответов VQA-моделей
    let refusal_signatures = [
        "i'm sorry", "i am sorry", "sorry, but", "sorry, i",
        "can't help", "cannot help", "can't assist", "cannot assist",
        "not a real assistant", "computer generated", "i am an ai", "as an ai",
        "i am a language model", "as a language model",
        "don't know what to do", "do not know what to do",
        "i cannot ", "i can't ", "unable to ", "i am unable",
        "i don't have access", "i do not have access",
        "as an assistant", "just a computer",
        "i don't want", "i do not want", "go to the party",
        "guest:", "host:", "speaker:", "undermanded", "daddish",
    ];

    if refusal_signatures.iter().any(|&sig| lower.contains(sig)) {
        return None;
    }

    // Отсекаем ответы, целиком заключенные в круглые или квадратные скобки (например «(holding headphones)»),
    // либо начинающиеся со сценической ремарки эмоции в скобках («(angry) I don't...», «(sad) ...»)
    if (clean.starts_with('(') && clean.ends_with(')'))
        || (clean.starts_with('[') && clean.ends_with(']'))
        || lower.starts_with("(angry)")
        || lower.starts_with("(sad)")
        || lower.starts_with("(happy)")
        || lower.starts_with("(laugh")
        || lower.starts_with("(cry")
        || lower.starts_with("(holding")
    {
        return None;
    }

    // Защита от зацикливаний повтора («sorry, sorry...», «child: child:» или «THE GRAFFITI" (THE GRAFFITI) GRAFFITI: ...»)
    if lower.matches("sorry").count() > 1 || lower.matches("assistant").count() > 1 {
        return None;
    }

    let all_words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();

    let alpha_words: Vec<&str> = all_words
        .iter()
        .copied()
        .filter(|w| w.len() >= 4 && !matches!(*w, "with" | "that" | "from" | "this" | "they" | "have" | "wearing" | "background"))
        .collect();
    if !alpha_words.is_empty() {
        for &w in &alpha_words {
            let count = alpha_words.iter().filter(|&&x| x == w).count();
            if count >= 3 && count * 2 >= alpha_words.len() {
                return None;
            }
        }
    }

    // Проверяем, что в ответе есть хотя бы одно реальное визуальное существительное или глагол описания кадра
    let valid_visual_vocab = [
        "image", "scene", "frame", "shot", "person", "people", "character", "characters",
        "man", "men", "woman", "women", "girl", "boy", "soldier", "soldiers", "officer",
        "face", "eyes", "hair", "mouth", "hand", "hands", "arm", "arms", "leg", "legs",
        "uniform", "suit", "shirt", "coat", "jacket", "hoodie", "sleeve", "hat", "helmet",
        "cap", "glasses", "sunglasses", "goggles", "visor", "mask", "armor", "room", "wall",
        "table", "desk", "chair", "couch", "bed", "window", "door", "corridor", "hallway",
        "map", "sky", "cloud", "clouds", "field", "tree", "trees", "forest", "building",
        "city", "cityscape", "street", "alley", "roof", "rooftop", "bridge", "tower",
        "train", "car", "vehicle", "motorcycle", "plane", "aircraft", "spaceship", "moon",
        "earth", "space", "astronaut", "spacesuit", "robot", "robotic", "cyber", "cyborg",
        "implant", "camera", "screen", "monitor", "hologram", "neon", "weapon", "gun",
        "pistol", "rifle", "sword", "blade", "knife", "fire", "smoke", "explosion", "blood",
        "wound", "light", "dark", "night", "rain", "shadow", "red", "blue", "green", "black",
        "white", "yellow", "silver", "gold", "purple", "pink", "background", "foreground",
        "standing", "stands", "sitting", "sits", "kneels", "kneeling", "crouching", "looking",
        "looks", "wearing", "wears", "holding", "holds", "reaching", "suspended", "pointing",
        "aiming", "walking", "walks", "running", "runs", "marching", "march", "talking",
        "speaks", "speaking", "screaming", "smiling", "smiles", "smile", "smoking", "saluting",
        "leaps", "jumping", "flying", "fighting", "anime", "cartoon", "animated",
        "illustration", "creature", "creatures", "orb", "glowing", "glow", "landscape",
        "circle", "circles", "figure", "figures", "bird", "water",
        "chart", "graph", "screenshot", "dashboard", "spreadsheet", "website", "interface",
        "browser", "banner", "advertisement", "logo", "slide", "presentation", "credits",
        "title", "blank", "software", "menu", "app", "microphone", "podcast", "interview",
    ];
    if !all_words.iter().any(|w| valid_visual_vocab.contains(w)) {
        return None;
    }

    let short_desc = format_clean_vision_summary(&clean, 112);
    if short_desc.len() < 8 {
        return None;
    }

    Some(derive_assessment_from_text(&short_desc))
}

/// Форматирует описание кадра от Vision AI без обрыва слов на полуслове и без висячих артиклей/предлогов
fn format_clean_vision_summary(clean: &str, max_chars: usize) -> String {
    let char_count = clean.chars().count();
    if char_count <= max_chars {
        return clean.trim().to_string();
    }

    let prefix: String = clean.chars().take(max_chars).collect();
    if let Some(dot_byte_idx) = prefix.find(". ") {
        let dot_char_idx = prefix[..=dot_byte_idx].chars().count();
        if dot_char_idx >= 28 {
            return prefix[..=dot_byte_idx].trim().to_string();
        }
    }

    let mut cut = if let Some(last_space) = prefix.rfind(' ') {
        prefix[..last_space]
            .trim_end_matches([',', ';', ':', '-'])
            .trim()
            .to_string()
    } else {
        prefix.trim().to_string()
    };

    // Убираем висячие служебные слова в самом конце усеченной фразы ("...in the", "...as if in a", "...with a")
    let dangling_tail_words = [
        "a", "an", "the", "with", "in", "on", "at", "of", "to", "for", "from", "by", "and",
        "or", "as", "if", "into", "towards", "his", "her", "their", "its", "is", "are",
    ];
    loop {
        if let Some(last_sp) = cut.rfind(' ') {
            let last_w = cut[last_sp + 1..]
                .trim_matches(|c: char| !c.is_alphabetic())
                .to_lowercase();
            if dangling_tail_words.contains(&last_w.as_str()) {
                cut = cut[..last_sp]
                    .trim_end_matches([',', ';', ':', '-'])
                    .trim()
                    .to_string();
                continue;
            }
        }
        break;
    }

    cut
}

/// Двухфакторный алгоритм анализа видео-хайлайтов (смена планов FFmpeg + энергетические пики аудиодорожки)
async fn run_two_factor_scene_analysis(
    video_path: PathBuf,
    app_handle: AppHandle,
    cancel_rx: Receiver<()>,
) -> AppResult<Vec<SceneCandidate>> {
    crate::logger::emit_log(
        &app_handle,
        "Analyzer",
        "info",
        "Запуск двухфакторного алгоритма анализа хайлайтов (смена сцен FFmpeg + звуковая активность)...",
    );

    let _ = app_handle.emit("analyzer-progress", AnalyzerProgressPayload {
        percent: 10.0,
        stage: "detecting_scene_cuts".to_string(),
        current_frame: 10,
        total_frames: 100,
    });

    // 1. Получаем реальную длительность видео
    let duration = match crate::ffmpeg::probe_video(video_path.clone(), app_handle.clone()).await {
        Ok(meta) if meta.duration > 3.0 => meta.duration,
        _ => 180.0,
    };

    // 2. Детектируем точки смены сцен через FFmpeg
    let scene_cuts = crate::ffmpeg::detect_scene_changes(
        video_path.clone(),
        app_handle.clone(),
        cancel_rx.resubscribe(),
    ).await.unwrap_or_default();

    let _ = app_handle.emit("analyzer-progress", AnalyzerProgressPayload {
        percent: 60.0,
        stage: "detecting_audio_energy".to_string(),
        current_frame: 60,
        total_frames: 100,
    });

    // 3. Детектируем участки с эмоциональной звуковой активностью и строим 20-мс профиль громкости (RMS/Peak/OP-ED)
    let audio_ranges = crate::ffmpeg::detect_audio_activity(
        video_path.clone(),
        duration,
        app_handle.clone(),
        cancel_rx.resubscribe(),
    ).await.unwrap_or_default();

    let audio_profile_opt = crate::audio_analyzer::get_or_create_audio_profile(
        &video_path,
        &[],
        &app_handle,
        cancel_rx.resubscribe(),
    )
    .await
    .ok();

    let _ = app_handle.emit("analyzer-progress", AnalyzerProgressPayload {
        percent: 90.0,
        stage: "ranking_highlights".to_string(),
        current_frame: 90,
        total_frames: 100,
    });

    let mut candidate_scenes = Vec::new();

    // А. Многофакторная оценка динамики сцен с честным разбросом весов (0.48 .. 0.92):
    // обычные диалоговые склейки получают 0.52–0.68, динамичные сцены 0.70–0.82, и только взрывной экшен с высокой плотностью склеек — 0.85+
    for (idx, &scene_t) in scene_cuts.iter().enumerate() {
        if scene_t < 3.0 || scene_t >= duration - 3.0 {
            continue;
        }

        // Исключаем склейки внутри распознанных зон Опенинга и Эндинга (OP/ED), чтобы Vision AI не тратил время на заставку
        if let Some(ref prof) = audio_profile_opt {
            if prof.overlaps_op_ed((scene_t - 2.0).max(0.0), scene_t + 2.0) {
                continue;
            }
        }

        // 1. Плотность монтажных склеек в 15-секундном окне вокруг точки (в обычном разговоре 2–5 склеек, в экшене 10–25+)
        let local_cuts = scene_cuts
            .iter()
            .filter(|&&t| (t - scene_t).abs() <= 7.5)
            .count();
        let cut_density_bonus = if local_cuts <= 3 {
            (local_cuts as f64 - 1.0).max(0.0) * 0.02
        } else {
            0.04 + ((local_cuts as f64 - 3.0) / 22.0).clamp(0.0, 0.24)
        };

        // 2. Сопоставление со звуковой активностью и пиковой громкостью из 20-мс аудио-профиля
        let matching_audio = audio_ranges.iter().find(|(a_start, a_end)| {
            scene_t >= (*a_start - 1.2) && scene_t <= (*a_end + 1.2)
        });

        let is_near_audio = matching_audio.is_some();
        let mut audio_bonus = if let Some((a_start, a_end)) = matching_audio {
            let seg_len = (a_end - a_start).max(1.0);
            let rel_pos = ((scene_t - a_start) / seg_len).clamp(0.0, 1.0);
            let focus = 1.0 - (rel_pos - 0.35).abs();
            0.06 + (focus * 0.05).clamp(0.0, 0.05)
        } else {
            0.0
        };

        // Дополнительный бонус за экстремальный пик громкости (взрыв, выстрел, крик, экшн-кульминация) в радиусе ±1.5с
        if let Some(ref prof) = audio_profile_opt {
            let s_idx = prof.time_to_idx((scene_t - 1.5).max(0.0));
            let e_idx = prof.time_to_idx((scene_t + 1.5).min(duration));
            if e_idx > s_idx {
                let local_rms_max = prof.rms_db[s_idx..=e_idx]
                    .iter()
                    .copied()
                    .fold(-90.0f32, f32::max);
                if local_rms_max >= prof.loud_peak_db {
                    audio_bonus += 0.055;
                }
            }
        }

        // 3. Защита от перекоса в сторону начальной заставки и конечных титров в длинных видео > 10 мин
        let narrative_factor = if duration > 600.0 && (scene_t < 60.0 || scene_t > duration - 60.0) {
            0.85
        } else {
            1.0
        };

        let raw_intensity = (0.48 + cut_density_bonus + audio_bonus) * narrative_factor;
        let intensity = raw_intensity.clamp(0.45, 0.91);

        let actions = if is_near_audio && local_cuts >= 8 {
            vec!["экшен/кульминация".to_string(), "эмоциональная речь".to_string()]
        } else if is_near_audio {
            vec!["динамика".to_string(), "реплика/эмоция".to_string()]
        } else {
            vec!["смена плана".to_string(), "движение".to_string()]
        };

        candidate_scenes.push(SceneCandidate {
            timestamp_sec: scene_t,
            description: format!("Сцена #{} (динамика {:.1}с, склеек: {})", idx + 1, scene_t, local_cuts),
            intensity,
            actions,
            vision_assessment: None,
        });
    }

    // Б. Включаем самые мощные звуковые экшн-пики серии (взрывы, сражения, магия в сочетании со сменой планов, вне OP/ED),
    // чтобы они гарантированно прошли визуальную верификацию через Vision AI и попали в кандидаты даже без субтитров!
    if let Some(ref prof) = audio_profile_opt {
        let intro_skip = if duration > 180.0 { 4.0 } else { 0.0 };
        let outro_limit = if duration > 300.0 { (duration - 25.0).max(10.0) } else { duration };
        let action_peaks = crate::audio_analyzer::extract_high_intensity_action_windows(
            prof,
            &scene_cuts,
            &[],
            &[],
            8.0,
            11.0,
            15.0,
            intro_skip,
            outro_limit,
        );
        for (a_idx, (w_start, w_end, a_score, _, _)) in action_peaks.into_iter().enumerate() {
            let mid_ts = (w_start + w_end) * 0.5;
            if !candidate_scenes.iter().any(|c| (c.timestamp_sec - mid_ts).abs() < 6.0) {
                candidate_scenes.push(SceneCandidate {
                    timestamp_sec: mid_ts,
                    description: format!("Экшн-пик звука #{} ({:.1}с)", a_idx + 1, mid_ts),
                    intensity: a_score.clamp(0.72, 0.91),
                    actions: vec!["экшен/кульминация".to_string(), "звуковой пик".to_string()],
                    vision_assessment: None,
                });
            }
        }
    }

    // Б2. Если смен сцен мало, добавляем центры самых громких участков звука
    if candidate_scenes.len() < 5 {
        for (idx, (a_start, a_end)) in audio_ranges.iter().enumerate() {
            let mid = ((a_start + a_end) / 2.0).min(duration - 2.0);
            if !candidate_scenes.iter().any(|c| (c.timestamp_sec - mid).abs() < 10.0) {
                candidate_scenes.push(SceneCandidate {
                    timestamp_sec: mid,
                    description: format!("Звуковой пик #{} (активная речь {:.1}с)", idx + 1, mid),
                    intensity: 0.68,
                    actions: vec!["диалог".to_string(), "активность".to_string()],
                    vision_assessment: None,
                });
            }
        }
    }

    // В. Сортируем по весу и устраняем скученность (адаптивный шаг для равномерного охвата всего видео)
    candidate_scenes.sort_by(|a, b| b.intensity.partial_cmp(&a.intensity).unwrap_or(std::cmp::Ordering::Equal));

    let min_scene_dist = (duration / 35.0).clamp(15.0, 42.0);
    let target_scene_limit = (duration / 65.0).clamp(15.0, 30.0).round() as usize;
    let mut filtered_scenes = Vec::new();
    for sc in candidate_scenes {
        let too_close = filtered_scenes.iter().any(|f: &SceneCandidate| (f.timestamp_sec - sc.timestamp_sec).abs() < min_scene_dist);
        if !too_close {
            filtered_scenes.push(sc);
        }
        if filtered_scenes.len() >= target_scene_limit {
            break;
        }
    }

    // Г. Если всё ещё пусто (крайне тихое и статичное видео) - создаем 3 ключевые точки
    if filtered_scenes.is_empty() {
        let step = duration / 4.0;
        for i in 1..=3 {
            let t = (step * (i as f64)).min(duration - 2.0);
            filtered_scenes.push(SceneCandidate {
                timestamp_sec: t,
                description: format!("Ключевая сцена #{} ({:.0}с)", i, t),
                intensity: 0.70,
                actions: vec!["динамика".to_string()],
                vision_assessment: None,
            });
        }
    }

    filtered_scenes.sort_by(|a, b| a.timestamp_sec.partial_cmp(&b.timestamp_sec).unwrap_or(std::cmp::Ordering::Equal));

    crate::logger::emit_log(
        &app_handle,
        "Analyzer",
        "info",
        &format!("✓ Двухфакторный анализ завершен: найдено {} качественных сцен-хайлайтов.", filtered_scenes.len()),
    );

    let _ = app_handle.emit("analyzer-progress", AnalyzerProgressPayload {
        percent: 100.0,
        stage: "complete".to_string(),
        current_frame: filtered_scenes.len() as u32,
        total_frames: filtered_scenes.len() as u32,
    });

    Ok(filtered_scenes)
}

