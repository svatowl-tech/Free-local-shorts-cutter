// src-tauri/src/audio_analyzer.rs
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_shell::ShellExt;
use tauri_plugin_shell::process::CommandEvent;
use tokio::sync::broadcast::Receiver;
use crate::error::{AppError, AppResult};
use crate::text_analyzer::SubtitleFragment;

/// Тип акустической реакции / события внутри аудиодорожки
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum ReactionKind {
    Laughter,
    Applause,
    ActionBurst,
}

/// Обнаруженный интервал живой реакции аудитории или эмоционального/экшен-всплеска
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioReactionZone {
    pub start_sec: f64,
    pub end_sec: f64,
    pub kind: ReactionKind,
    pub score: f64,
}

fn default_profile_version() -> u32 {
    1
}

/// Профиль звуковой энергии видеодорожки с высоким разрешением (шаг 20 мс = 50 отсчётов/сек)
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioEnergyProfile {
    #[serde(default = "default_profile_version")]
    pub profile_version: u32,
    pub step_sec: f64,
    pub duration_sec: f64,
    pub rms_db: Vec<f32>,
    pub peak_db: Vec<f32>,
    pub zcr: Vec<f32>,
    pub noise_floor_db: f32,
    pub quiet_valley_db: f32,
    pub speech_threshold_db: f32,
    pub loud_peak_db: f32,
    pub op_ed_zones: Vec<(f64, f64)>,
    #[serde(default)]
    pub reaction_zones: Vec<AudioReactionZone>,
}

/// Статистика выравнивания границ клипов по тихим местам
#[derive(Clone, Debug, Default)]
pub struct BoundaryRefinementStats {
    pub total_clips: usize,
    pub adjusted_clips: usize,
    pub rescued_speech_starts: usize,
    pub rescued_speech_ends: usize,
    pub max_shift_sec: f64,
}

#[inline]
fn safe_clamp_f64(val: f64, lo: f64, hi: f64) -> f64 {
    let min_v = if lo.is_finite() { lo } else { 0.0 };
    let max_v = if hi.is_finite() { hi.max(min_v) } else { min_v };
    if !val.is_finite() {
        return min_v;
    }
    val.clamp(min_v, max_v)
}

impl AudioEnergyProfile {
    /// Возвращает индекс 20-мс фрейма для заданной секунды
    #[inline]
    pub fn time_to_idx(&self, t_sec: f64) -> usize {
        if self.rms_db.is_empty() || !t_sec.is_finite() || !self.step_sec.is_finite() || self.step_sec <= 0.0 || t_sec <= 0.0 {
            return 0;
        }
        let idx = (t_sec / self.step_sec).round().max(0.0) as usize;
        idx.min(self.rms_db.len().saturating_sub(1))
    }

    /// Возвращает время в секундах для индекса фрейма
    #[inline]
    pub fn idx_to_time(&self, idx: usize) -> f64 {
        (idx as f64) * self.step_sec
    }

    /// Проверяет, попадает ли временной интервал `[start, end]` в зону опенинга или эндинга
    pub fn overlaps_op_ed(&self, start: f64, end: f64) -> bool {
        for &(z_start, z_end) in &self.op_ed_zones {
            let overlap_start = start.max(z_start);
            let overlap_end = end.min(z_end);
            if overlap_end > overlap_start {
                let overlap_len = overlap_end - overlap_start;
                let clip_len = (end - start).max(0.1);
                if overlap_len >= 2.5 || overlap_len / clip_len >= 0.30 {
                    return true;
                }
            }
        }
        false
    }

    /// Сглаженный уровень RMS dBFS в окрестности кадра `idx` (по 3 соседним отсчётам = 60 мс)
    #[inline]
    pub fn smoothed_rms_at(&self, idx: usize) -> f32 {
        if self.rms_db.is_empty() {
            return -90.0;
        }
        let i0 = idx.saturating_sub(1);
        let i1 = (idx + 1).min(self.rms_db.len() - 1);
        let mut sum = 0.0f32;
        let mut cnt = 0usize;
        for k in i0..=i1 {
            sum += self.rms_db[k];
            cnt += 1;
        }
        sum / (cnt.max(1) as f32)
    }

    /// Возвращает нормализованную пиковую энергию [0.0..1.0] в заданном интервале времени
    pub fn get_peak_energy_between(&self, start_sec: f64, end_sec: f64) -> f64 {
        if self.rms_db.is_empty() || end_sec <= start_sec {
            return 0.0;
        }
        let s_idx = self.time_to_idx(start_sec);
        let e_idx = self.time_to_idx(end_sec).min(self.rms_db.len().saturating_sub(1));
        if s_idx > e_idx {
            return 0.0;
        }
        let peak_db = self.rms_db[s_idx..=e_idx]
            .iter()
            .copied()
            .fold(-90.0f32, f32::max);
        let speech_span = (self.loud_peak_db - self.speech_threshold_db).max(6.0);
        (((peak_db - self.speech_threshold_db) / speech_span) as f64).clamp(0.0, 1.0)
    }

    /// Возвращает бонус за живые реакции (смех, аплодисменты, эмоциональные/экшен-всплески) внутри окна `[start_sec, end_sec]`
    /// в формате `(bonus_score [0.0..=0.12], laughter_count, applause_count, action_burst_count)`.
    pub fn get_reaction_bonus_between(&self, start_sec: f64, end_sec: f64) -> (f64, usize, usize, usize) {
        if self.reaction_zones.is_empty() || end_sec <= start_sec {
            return (0.0, 0, 0, 0);
        }
        let mut best_l = 0.0_f64;
        let mut best_a = 0.0_f64;
        let mut best_b = 0.0_f64;
        let mut l_cnt = 0usize;
        let mut a_cnt = 0usize;
        let mut b_cnt = 0usize;

        for rz in &self.reaction_zones {
            let o_start = start_sec.max(rz.start_sec);
            let o_end = end_sec.min(rz.end_sec);
            if o_end - o_start >= 0.40 {
                match rz.kind {
                    ReactionKind::Laughter => {
                        l_cnt += 1;
                        if rz.score > best_l {
                            best_l = rz.score;
                        }
                    }
                    ReactionKind::Applause => {
                        a_cnt += 1;
                        if rz.score > best_a {
                            best_a = rz.score;
                        }
                    }
                    ReactionKind::ActionBurst => {
                        b_cnt += 1;
                        if rz.score > best_b {
                            best_b = rz.score;
                        }
                    }
                }
            }
        }

        let bonus = (best_l * 0.085 + best_a * 0.055 + best_b * 0.065).clamp(0.0, 0.12);
        (bonus, l_cnt, a_cnt, b_cnt)
    }
}

/// Возвращает путь к кэшированному аудио-профилю в папке проекта `<Видео>_Проект/<Видео>.audio_profile.json`
pub fn get_project_audio_profile_path(video_path: &Path) -> PathBuf {
    let parent = video_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    parent
        .join(format!("{}_Проект", stem))
        .join(format!("{}.audio_profile.json", stem))
}

/// Извлекает или загружает из кэша проекта 20-мс профиль звуковой энергии всей видеодорожки
pub async fn get_or_create_audio_profile(
    video_path: &Path,
    fragments: &[SubtitleFragment],
    app_handle: &AppHandle,
    mut cancel_rx: Receiver<()>,
) -> AppResult<AudioEnergyProfile> {
    let profile_path = get_project_audio_profile_path(video_path);

    if profile_path.exists() {
        if let Ok(content) = tokio::fs::read_to_string(&profile_path).await {
            if let Ok(mut cached) = serde_json::from_str::<AudioEnergyProfile>(&content) {
                if cached.rms_db.len() > 50 && cached.profile_version >= 2 {
                    // Обновляем зоны OP/ED с учетом актуальных очищенных субтитров, если они переданы
                    if !fragments.is_empty() {
                        cached.op_ed_zones = detect_op_ed_zones(&cached, fragments);
                    }
                    let (l_cnt, a_cnt, b_cnt) = count_reactions_by_kind(&cached.reaction_zones);
                    crate::logger::emit_log(
                        app_handle,
                        "Audio",
                        "info",
                        &format!(
                            "✓ Загружен кэшированный профиль аудио-энергии 16 кГц ({} отсчётов, порог тишины {:.1} dB, речь {:.1} dB, пик {:.1} dB, OP/ED: {}, реакции: смех {}, аплодисменты {}, экшен-всплески {})",
                            cached.rms_db.len(),
                            cached.quiet_valley_db,
                            cached.speech_threshold_db,
                            cached.loud_peak_db,
                            cached.op_ed_zones.len(),
                            l_cnt,
                            a_cnt,
                            b_cnt
                        ),
                    );
                    return Ok(cached);
                }
            }
        }
    }

    crate::logger::emit_log(
        app_handle,
        "Audio",
        "info",
        "Построение карты интенсивности и спектрального детектора реакций (16 кГц, шаг 20 мс, смех / аплодисменты / всплески)...",
    );

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros())
        .unwrap_or(0);
    let temp_wav = std::env::temp_dir().join(format!(
        "vc_audio_env_{}_{}.wav",
        std::process::id(),
        ts
    ));

    let shell = app_handle.shell();
    let command = shell
        .sidecar("ffmpeg")
        .map_err(|e| AppError::Pipeline(format!("FFmpeg sidecar не найден: {}", e)))?
        .env("PATH", crate::logger::build_sidecar_env_path(app_handle))
        .args([
            "-nostdin",
            "-y",
            "-vn",
            "-i",
            &video_path.to_string_lossy(),
            "-acodec",
            "pcm_s16le",
            "-ar",
            "16000",
            "-ac",
            "1",
            &temp_wav.to_string_lossy(),
        ]);

    let (mut rx, child) = command
        .spawn()
        .map_err(|e| AppError::Pipeline(format!("Не удалось запустить FFmpeg для аудио-профиля: {}", e)))?;

    let extract_fut = async {
        while let Some(ev) = rx.recv().await {
            if let CommandEvent::Terminated(payload) = ev {
                if payload.code == Some(0) {
                    return Ok(());
                } else {
                    return Err(AppError::Pipeline(format!(
                        "FFmpeg завершился с кодом {:?} при построении аудио-профиля",
                        payload.code
                    )));
                }
            }
        }
        Err(AppError::Pipeline(
            "Поток FFmpeg прервался при построении аудио-профиля".to_string(),
        ))
    };

    let res = tokio::select! {
        r = extract_fut => r,
        _ = cancel_rx.recv() => {
            let _ = child.kill();
            let _ = tokio::fs::remove_file(&temp_wav).await;
            return Err(AppError::Pipeline("Анализ аудио отменен пользователем.".to_string()));
        }
    };

    if let Err(e) = res {
        let _ = tokio::fs::remove_file(&temp_wav).await;
        return Err(e);
    }

    let raw_bytes = tokio::fs::read(&temp_wav).await.map_err(AppError::Io)?;
    let _ = tokio::fs::remove_file(&temp_wav).await;

    let profile = build_profile_from_wav_bytes(&raw_bytes, 16000, 0.020, fragments);

    if let Some(parent) = profile_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    if let Ok(json_str) = serde_json::to_string(&profile) {
        let _ = tokio::fs::write(&profile_path, json_str).await;
    }

    let op_ed_summary = if profile.op_ed_zones.is_empty() {
        "не обнаружены".to_string()
    } else {
        profile
            .op_ed_zones
            .iter()
            .map(|(s, e)| format!("[{:.1}с..{:.1}с]", s, e))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let (l_cnt, a_cnt, b_cnt) = count_reactions_by_kind(&profile.reaction_zones);
    crate::logger::emit_log(
        app_handle,
        "Audio",
        "info",
        &format!(
            "✓ Профиль аудио 16 кГц построен ({:.1} сек, {} окон по 20 мс): фон {:.1} dB, пауза <= {:.1} dB, речь >= {:.1} dB, пик >= {:.1} dB | OP/ED: {} | Реакции: смех {}, аплодисменты {}, экшен-всплески {}",
            profile.duration_sec,
            profile.rms_db.len(),
            profile.noise_floor_db,
            profile.quiet_valley_db,
            profile.speech_threshold_db,
            profile.loud_peak_db,
            op_ed_summary,
            l_cnt,
            a_cnt,
            b_cnt
        ),
    );

    Ok(profile)
}

/// Строит профиль энергии из байтов WAV 16-bit PCM mono
fn build_profile_from_wav_bytes(
    wav_bytes: &[u8],
    sample_rate: usize,
    step_sec: f64,
    fragments: &[SubtitleFragment],
) -> AudioEnergyProfile {
    // Находим секцию "data" в заголовке WAV (стандартно 44 байта, но с LIST/INFO может быть до 256 байт)
    let mut data_offset = 44usize.min(wav_bytes.len());
    let search_limit = wav_bytes.len().min(512);
    for i in 12..search_limit.saturating_sub(8) {
        if &wav_bytes[i..i + 4] == b"data" {
            data_offset = i + 8;
            break;
        }
    }

    let pcm_slice = &wav_bytes[data_offset..];
    let samples_per_frame = ((sample_rate as f64) * step_sec).round().max(1.0) as usize;
    let bytes_per_frame = samples_per_frame * 2;
    let num_frames = pcm_slice.len() / bytes_per_frame;

    let mut rms_db = Vec::with_capacity(num_frames);
    let mut peak_db = Vec::with_capacity(num_frames);
    let mut zcr = Vec::with_capacity(num_frames);

    for frame_bytes in pcm_slice.chunks_exact(bytes_per_frame) {
        let mut sum_sq = 0.0f64;
        let mut max_abs = 0i32;
        let mut crossings = 0usize;
        let mut prev_sign = 0i8;

        for pair in frame_bytes.chunks_exact(2) {
            let sample = i16::from_le_bytes([pair[0], pair[1]]) as i32;
            let abs_s = sample.abs();
            if abs_s > max_abs {
                max_abs = abs_s;
            }
            let norm = (sample as f64) / 32768.0;
            sum_sq += norm * norm;

            let sign = if sample > 96 {
                1
            } else if sample < -96 {
                -1
            } else {
                0
            };
            if sign != 0 {
                if prev_sign != 0 && sign != prev_sign {
                    crossings += 1;
                }
                prev_sign = sign;
            }
        }

        let rms = (sum_sq / (samples_per_frame as f64)).sqrt();
        let peak = (max_abs as f64) / 32768.0;

        let r_db = (20.0 * rms.max(1e-5).log10() as f32).clamp(-90.0, 0.0);
        let p_db = (20.0 * peak.max(1e-5).log10() as f32).clamp(-90.0, 0.0);
        let z_rate = (crossings as f32) / (samples_per_frame as f32);

        rms_db.push(r_db);
        peak_db.push(p_db);
        zcr.push(z_rate);
    }

    // Вычисляем адаптивные пороги по перцентилям непустых фреймов (> -82 dB)
    let mut sorted_rms: Vec<f32> = rms_db.iter().copied().filter(|&v| v > -82.0).collect();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let (noise_floor_db, quiet_valley_db, speech_threshold_db, loud_peak_db) =
        if sorted_rms.len() >= 20 {
            let p18 = sorted_rms[sorted_rms.len() * 18 / 100];
            let p32 = sorted_rms[sorted_rms.len() * 32 / 100];
            let p48 = sorted_rms[sorted_rms.len() * 48 / 100];
            let p88 = sorted_rms[sorted_rms.len() * 88 / 100];

            let floor = p18.clamp(-58.0, -27.0);
            let valley = p32.clamp(floor + 2.5, -23.0);
            let speech = p48.clamp(valley + 3.0, -16.0);
            let loud = p88.clamp(speech + 4.5, -4.0);
            (floor, valley, speech, loud)
        } else {
            (-45.0, -36.0, -28.0, -14.0)
        };

    let duration_sec = (rms_db.len() as f64) * step_sec;

    let mut profile = AudioEnergyProfile {
        profile_version: 2,
        step_sec,
        duration_sec,
        rms_db,
        peak_db,
        zcr,
        noise_floor_db,
        quiet_valley_db,
        speech_threshold_db,
        loud_peak_db,
        op_ed_zones: Vec::new(),
        reaction_zones: Vec::new(),
    };

    profile.op_ed_zones = detect_op_ed_zones(&profile, fragments);
    if sample_rate >= 16000 {
        profile.reaction_zones = detect_audio_reactions_from_pcm(pcm_slice, sample_rate, &profile.op_ed_zones);
    }
    profile
}

/// Автоматическое распознавание зон опенинга (OP) и эндинга (ED) в длинных видео (>= 8 мин):
/// Ищет 65–100-секундные участки непрерывного музыкального плато (высокая плотность громких фреймов без глубоких разговорных пауз
/// и низкая плотность обычных диалоговых субтитров) в первых 5.5 минутах и последних 4.5 минутах серии.
pub fn detect_op_ed_zones(
    profile: &AudioEnergyProfile,
    fragments: &[SubtitleFragment],
) -> Vec<(f64, f64)> {
    let mut zones = Vec::new();
    if profile.duration_sec < 480.0 || profile.rms_db.is_empty() {
        return zones;
    }

    let window_sec = 76.0;
    let win_frames = (window_sec / profile.step_sec).round() as usize;
    let step_frames = (2.0 / profile.step_sec).round().max(1.0) as usize;

    // 1. Поиск Опенинга в диапазоне [0.0с .. 330.0с]
    let op_max_end_sec = 330.0_f64.min(profile.duration_sec * 0.35);
    if let Some(op_zone) = find_music_plateau_in_range(
        profile,
        fragments,
        0.0,
        op_max_end_sec,
        win_frames,
        step_frames,
    ) {
        zones.push(op_zone);
    }

    // 2. Поиск Эндинга в диапазоне [duration - 260.0с .. duration]
    let ed_min_start_sec = (profile.duration_sec - 260.0).max(op_max_end_sec + 60.0);
    if let Some(ed_zone) = find_music_plateau_in_range(
        profile,
        fragments,
        ed_min_start_sec,
        profile.duration_sec,
        win_frames,
        step_frames,
    ) {
        zones.push(ed_zone);
    }

    zones
}

fn find_music_plateau_in_range(
    profile: &AudioEnergyProfile,
    fragments: &[SubtitleFragment],
    range_start_sec: f64,
    range_end_sec: f64,
    win_frames: usize,
    step_frames: usize,
) -> Option<(f64, f64)> {
    let start_idx = profile.time_to_idx(range_start_sec);
    let end_idx = profile.time_to_idx(range_end_sec);
    if end_idx <= start_idx + win_frames {
        return None;
    }

    let music_floor_db = (profile.quiet_valley_db + 1.5).min(profile.speech_threshold_db - 1.0);
    let mut best_score = 0.0f64;
    let mut best_bounds: Option<(f64, f64)> = None;

    let mut i = start_idx;
    while i + win_frames <= end_idx {
        let slice = &profile.rms_db[i..i + win_frames];
        let active_cnt = slice.iter().filter(|&&v| v >= music_floor_db).count();
        let active_ratio = (active_cnt as f64) / (win_frames as f64);

        // Считаем максимальную непрерывную тихую паузу внутри 76-секундного окна
        let mut max_quiet_run = 0usize;
        let mut curr_quiet_run = 0usize;
        for &v in slice {
            if v < profile.quiet_valley_db - 1.0 {
                curr_quiet_run += 1;
                if curr_quiet_run > max_quiet_run {
                    max_quiet_run = curr_quiet_run;
                }
            } else {
                curr_quiet_run = 0;
            }
        }
        let max_quiet_sec = (max_quiet_run as f64) * profile.step_sec;

        let w_start = profile.idx_to_time(i);
        let w_end = profile.idx_to_time(i + win_frames);

        // Проверяем количество реальных диалоговых реплик внутри окна
        let mut dialogue_cues = 0usize;
        let mut song_cues = 0usize;
        for (f_idx, f) in fragments.iter().enumerate() {
            if f.end > w_start + 2.0 && f.start < w_end - 2.0 {
                if crate::whisper::is_whisper_hallucination(&f.text)
                    || crate::text_analyzer::is_opening_or_song_fragment(fragments, f_idx)
                {
                    song_cues += 1;
                } else {
                    dialogue_cues += 1;
                }
            }
        }

        // Опенинг/эндинг характеризуется высокой непрерывной заполненностью звуком (>= 78%),
        // отсутствием длинных пауз тишины (<= 2.2с) и малым числом разговорных реплик (<= 5 за 76 секунд)
        let is_musical_plateau = active_ratio >= 0.78
            && max_quiet_sec <= 2.2
            && (dialogue_cues <= 5 || song_cues >= 2);

        if is_musical_plateau {
            let score = active_ratio * 1.5
                + (song_cues as f64) * 0.15
                - (dialogue_cues as f64) * 0.08
                - max_quiet_sec * 0.12;
            if score > best_score {
                best_score = score;
                best_bounds = Some((w_start, w_end));
            }
        }

        i += step_frames;
    }

    // Расширяем найденное ядро плато (76с) до стандартных 88–90с границ музыкальной темы (до ближайшей глубокой паузы)
    if let Some((mut z_start, mut z_end)) = best_bounds {
        let s_idx = profile.time_to_idx(z_start);
        let min_s_idx = profile.time_to_idx((z_start - 10.0).max(range_start_sec));
        for k in (min_s_idx..s_idx).rev() {
            if profile.smoothed_rms_at(k) < profile.quiet_valley_db {
                z_start = profile.idx_to_time(k);
                break;
            }
        }

        let e_idx = profile.time_to_idx(z_end);
        let max_e_idx = profile.time_to_idx((z_end + 12.0).min(range_end_sec));
        for k in e_idx..=max_e_idx {
            if profile.smoothed_rms_at(k) < profile.quiet_valley_db {
                z_end = profile.idx_to_time(k);
                break;
            }
        }

        return Some((z_start, z_end));
    }

    None
}

/// Вычисляет локальный порог тихой впадины (22-й перцентиль RMS в окне ±3.5с вокруг `center_sec`),
/// чтобы во время боевых сцен с фоновой музыкой / гулом двигателей (-21 dB) алгоритм не путал фоновую музыку с оборванной речью!
fn compute_local_valley_db(profile: &AudioEnergyProfile, center_sec: f64) -> f32 {
    let idx_s = profile.time_to_idx((center_sec - 3.5).max(0.0));
    let idx_e = profile.time_to_idx((center_sec + 3.5).min(profile.duration_sec));
    if idx_e <= idx_s + 6 {
        return profile.quiet_valley_db;
    }
    let mut local_vals: Vec<f32> = profile.rms_db[idx_s..=idx_e]
        .iter()
        .copied()
        .filter(|&v| v > -82.0)
        .collect();
    if local_vals.len() < 8 {
        return profile.quiet_valley_db;
    }
    local_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p22 = local_vals[local_vals.len() * 22 / 100];
    p22.max(profile.quiet_valley_db).min(profile.loud_peak_db - 3.5)
}

/// Выравнивает начало и конец клипа по тихим местам в широком окне до `±2.5 сек` (`max_shift_sec = 2.5`):
/// 1) Исключает обрыв начала голосовой фразы (если актёр начал говорить раньше таймкода Whisper — сдвигает старт назад в тишину перед атакой голоса).
/// 2) Исключает обрыв конца фразы (если в расчетной точке `end_sec` голос ещё звучит — доводит границу вперёд до реального спада звука в тихую паузу).
/// 3) Если же на хвосте `end_sec` случайно захвачен первый слог/вдох следующей чужой фразы после паузы — подтягивает `end_sec` назад в центр этой тихой паузы.
pub fn refine_clip_bounds_by_audio(
    profile: &AudioEnergyProfile,
    raw_start: f64,
    raw_end: f64,
    fragments: &[SubtitleFragment],
    max_shift_sec: f64,
    min_clip_dur: f64,
    max_clip_dur: f64,
) -> (f64, f64, bool, bool) {
    if profile.rms_db.len() < 25
        || !raw_start.is_finite()
        || !raw_end.is_finite()
        || !profile.duration_sec.is_finite()
        || raw_end <= raw_start + 1.0
    {
        return (raw_start, raw_end, false, false);
    }

    let max_shift = safe_clamp_f64(max_shift_sec, 0.15, 2.5);
    let safe_min_clip_dur = if min_clip_dur.is_finite() { min_clip_dur.max(1.0) } else { 4.0 };
    let safe_max_clip_dur = if max_clip_dur.is_finite() { max_clip_dur.max(safe_min_clip_dur) } else { (raw_end - raw_start).max(10.0) };

    // Определяем первую и последнюю реплики внутри клипа (если есть субтитры), чтобы знать безопасные границы соседних чужих фраз
    let first_cue_idx = fragments
        .iter()
        .position(|f| f.end > raw_start + 0.20 && f.start < raw_end - 0.20);
    let last_cue_idx = fragments
        .iter()
        .rposition(|f| f.end > raw_start + 0.20 && f.start < raw_end - 0.20);

    // --- 1. ВЫРАВНИВАНИЕ НАЧАЛА КЛИПА (`new_start`) ---
    let mut min_allowed_start = (raw_start - max_shift).max(0.0);
    let max_start_cap = (raw_end - safe_min_clip_dur.max(3.5)).max(min_allowed_start);
    let mut max_allowed_start = (raw_start + max_shift.min(0.45)).min(max_start_cap).max(min_allowed_start);

    if let Some(f_idx) = first_cue_idx {
        let first_cue = &fragments[f_idx];
        // Не сдвигаем старт позже, чем за 0.08с до начала первой реплики клипа,
        // и разрешаем откат до 1.15с до первой реплики (если голос стартовал раньше таймкода Whisper),
        // не выталкивая минимальную границу вправо за исходный raw_start (иначе короткие паузы перед репликой инвертируют min > max).
        if first_cue.start.is_finite() {
            max_allowed_start = max_allowed_start.min((first_cue.start - 0.08).max(raw_start));
            min_allowed_start = min_allowed_start.max((first_cue.start - max_shift.min(1.15)).max(0.0).min(raw_start));

            if f_idx > 0 {
                let prev_cue = &fragments[f_idx - 1];
                if prev_cue.end.is_finite() {
                    let gap_before = (first_cue.start - prev_cue.end).max(0.0);
                    if gap_before <= max_shift + 0.5 {
                        min_allowed_start = min_allowed_start.max((prev_cue.end + 0.04).min(raw_start));
                    }
                }
            }
        }
    }
    if max_allowed_start < min_allowed_start {
        max_allowed_start = min_allowed_start;
    }

    let raw_start_idx = profile.time_to_idx(raw_start);
    let mut start_peak_rms = profile.smoothed_rms_at(raw_start_idx);
    let start_scan_lo = raw_start_idx.saturating_sub(5);
    let start_scan_hi = (raw_start_idx + 3).min(profile.rms_db.len().saturating_sub(1));
    for idx_s in start_scan_lo..=start_scan_hi {
        start_peak_rms = start_peak_rms.max(profile.smoothed_rms_at(idx_s));
    }
    let local_start_valley_db = compute_local_valley_db(profile, raw_start);
    let mut rescued_start = false;

    let new_start = if start_peak_rms > local_start_valley_db + 2.0 && start_peak_rms > profile.quiet_valley_db + 1.6 {
        // В окне [-100мс .. +60мс] вокруг `raw_start` уже звучит голос поверх локального фона (фраза началась раньше таймкода)!
        rescued_start = true;
        find_quiet_valley_before_onset(
            profile,
            raw_start,
            min_allowed_start,
            max_allowed_start,
            local_start_valley_db,
        )
    } else {
        // В точке `raw_start` относительно тихо — даём 140 мс предзапаса перед взрывным согласным и находим чистую тишину
        let local_min_bound = (raw_start - max_shift.min(0.60))
            .max(min_allowed_start)
            .min(max_allowed_start);
        let safe_target = safe_clamp_f64(raw_start - 0.14, local_min_bound, max_allowed_start);
        find_cleanest_quiet_point(profile, safe_target, local_min_bound, max_allowed_start)
    };

    // --- 2. ВЫРАВНИВАНИЕ КОНЦА КЛИПА (`new_end`) ---
    let mut min_allowed_end = (raw_end - max_shift.min(0.12)).max(new_start + safe_min_clip_dur.max(4.0));
    let mut max_allowed_end = (raw_end + max_shift)
        .min(profile.duration_sec)
        .min(new_start + safe_max_clip_dur + 3.8);

    if let Some(l_idx) = last_cue_idx {
        let last_cue = &fragments[l_idx];
        // Никогда не отступаем назад внутрь последнего слова субтитра (`last_cue.end - 0.02`),
        // а вперед разрешаем договорить хвост фразы до `last_cue.end + 1.35с`!
        if last_cue.start.is_finite() && last_cue.end.is_finite() {
            min_allowed_end = min_allowed_end
                .max(last_cue.start + 0.65)
                .max(last_cue.end - 0.02)
                .min(profile.duration_sec);
            max_allowed_end = max_allowed_end.min((last_cue.end + max_shift.min(1.35)).min(profile.duration_sec));

            if l_idx + 1 < fragments.len() {
                let next_cue = &fragments[l_idx + 1];
                if next_cue.start.is_finite() {
                    let gap_after = (next_cue.start - last_cue.end).max(0.0);
                    if gap_after >= 0.12 {
                        // Строго не залезаем на начало следующей реплики, но оставляем запас до `next_cue.start - 0.03`
                        max_allowed_end = max_allowed_end.min((next_cue.start - 0.03).max(last_cue.end + 0.06));
                    }
                }
            }
        }
    }
    min_allowed_end = min_allowed_end.min(profile.duration_sec);
    if max_allowed_end < min_allowed_end {
        max_allowed_end = min_allowed_end;
    }

    let raw_end_idx = profile.time_to_idx(raw_end);
    let end_rms = profile.smoothed_rms_at(raw_end_idx);
    let local_end_valley_db = compute_local_valley_db(profile, raw_end);
    let mut rescued_end = false;

    // Проверяем также ближайшие 200 мс (10 фреймов) после `raw_end`: если внутри слова была смычка взрывного согласного ('г', 'к', 'п', 'т', 'в'),
    // в самой точке `raw_end` энергия могла кратковременно просесть, а через 40-160 мс звучит ударный/заключительный слог слова!
    let mut post_end_max_rms = end_rms;
    for lookahead in 1..=10 {
        let idx_la = (raw_end_idx + lookahead).min(profile.rms_db.len().saturating_sub(1));
        if profile.idx_to_time(idx_la) <= max_allowed_end {
            post_end_max_rms = post_end_max_rms.max(profile.smoothed_rms_at(idx_la));
        }
    }

    let new_end = if post_end_max_rms > local_end_valley_db + 1.5 && post_end_max_rms > profile.quiet_valley_db + 1.2 {
        rescued_end = true;
        resolve_active_end_boundary(
            profile,
            raw_end,
            min_allowed_end,
            max_allowed_end,
            local_end_valley_db,
        )
    } else {
        let safe_forward_min = min_allowed_end.max(raw_end - 0.04).min(max_allowed_end);
        let local_max_bound = (raw_end + max_shift.min(0.65)).min(max_allowed_end).max(safe_forward_min);
        find_cleanest_quiet_point(
            profile,
            safe_clamp_f64(raw_end + 0.12, safe_forward_min, local_max_bound),
            safe_forward_min,
            local_max_bound,
        )
    };

    let final_start = (new_start * 100.0).round() / 100.0;
    let final_end = (new_end * 100.0).round() / 100.0;

    if !final_start.is_finite() || !final_end.is_finite() || final_end <= final_start + 3.0 {
        return (raw_start, raw_end, false, false);
    }

    (final_start, final_end, rescued_start, rescued_end)
}

/// Если в точке `raw_start` уже звучит голос, сканирует назад до `min_start`,
/// чтобы найти тихую впадину перед началом этой фразы и поставить точку старта за ~100 мс до голосовой атаки.
fn find_quiet_valley_before_onset(
    profile: &AudioEnergyProfile,
    raw_start: f64,
    min_start: f64,
    max_start: f64,
    local_valley_db: f32,
) -> f64 {
    let idx_raw = profile.time_to_idx(raw_start);
    let idx_min = profile.time_to_idx(min_start);
    let idx_max = profile.time_to_idx(max_start);

    // 1. Сначала проверим, нет ли тихой паузы чуть правее `raw_start` (до `idx_max`),
    // если `raw_start` зацепил самый последний затухающий хвост предыдущего шума перед паузой!
    for k in idx_raw..=idx_max {
        if k + 2 < profile.rms_db.len()
            && profile.rms_db[k] <= local_valley_db + 0.5
            && profile.rms_db[k + 1] <= local_valley_db + 0.5
        {
            let valley_center = (k + 1).min(idx_max);
            return profile.idx_to_time(valley_center);
        }
    }

    // 2. Иначе шагаем назад от `idx_raw` к `idx_min`, пока длится непрерывная звуковая атака начавшейся раньше фразы
    let mut best_idx = idx_raw;
    let mut best_db = profile.smoothed_rms_at(idx_raw);

    for k in (idx_min..=idx_raw).rev() {
        let db = profile.smoothed_rms_at(k);
        if db < best_db {
            best_db = db;
            best_idx = k;
        }
        // Если нашли устойчивую тихую паузу (>= 4 фреймов = 80 мс подряд ниже локального порога тихой впадины)
        if k >= idx_min + 3
            && profile.rms_db[k] <= local_valley_db + 0.8
            && profile.rms_db[k - 1] <= local_valley_db + 0.8
            && profile.rms_db[k - 2] <= local_valley_db + 1.0
            && profile.rms_db[k - 3] <= local_valley_db + 1.2
        {
            let target_idx = (k.saturating_sub(2)).max(idx_min);
            return profile.idx_to_time(target_idx);
        }
    }

    profile.idx_to_time(best_idx)
}

/// Когда в точке `raw_end` уровень звука высокий (голос ещё звучит):
/// - Проверяет, не начался ли прямо перед `raw_end` (после длительной межфразовой паузы >= 180 мс) первый слог СЛЕДУЮЩЕЙ фразы.
///   Короткие провалы 40–100 мс игнорируются, так как это смычки согласных ('г', 'к', 'п', 'т', 'в') внутри одного слова!
/// - Иначе (текущая фраза ещё договаривается за пределами таймкода субтитра) — идет вперёд до первой устойчивой тихой паузы (>= 140 мс) после окончания слова!
fn resolve_active_end_boundary(
    profile: &AudioEnergyProfile,
    raw_end: f64,
    min_end: f64,
    max_end: f64,
    local_valley_db: f32,
) -> f64 {
    let idx_raw = profile.time_to_idx(raw_end);
    let idx_min = profile.time_to_idx(min_end);
    let idx_max = profile.time_to_idx(max_end);

    // 1. Отступаем назад ТОЛЬКО если перед `raw_end` (не ближе `idx_min`) была настоящая межфразовая пауза >= 9 фреймов (180 мс тишины подряд),
    // после которой случайно зацепился самый первый слог новой фразы (< 180 мс).
    let lookback_start = idx_raw.saturating_sub(18).max(idx_min);
    if idx_raw > lookback_start + 9 {
        for k in (lookback_start + 8..idx_raw.saturating_sub(1)).rev() {
            let is_sustained_pause = (0..=8).all(|off| {
                let idx_check = k.saturating_sub(off);
                profile.rms_db[idx_check] <= local_valley_db + 0.9
            });
            let tail_speech_frames = idx_raw.saturating_sub(k);
            if is_sustained_pause && tail_speech_frames <= 9 {
                let cut_idx = k.saturating_sub(2).max(idx_min);
                return profile.idx_to_time(cut_idx);
            }
        }
    }

    // 2. Текущая фраза/слово продолжается в точке `raw_end` — идем вперед до `idx_max`,
    // пока слово полностью не договорится и не наступит устойчивая пауза (>= 7 фреймов = 140 мс тишины подряд)!
    let mut quiet_run = 0usize;
    let mut lowest_idx = idx_raw;
    let mut lowest_db = profile.smoothed_rms_at(idx_raw);

    for k in idx_raw..=idx_max {
        let db = profile.smoothed_rms_at(k);
        if db < lowest_db {
            lowest_db = db;
            lowest_idx = k;
        }

        if profile.rms_db[k] <= local_valley_db + 1.1 {
            quiet_run += 1;
            if quiet_run >= 7 {
                // Оставляем 6 фреймов (120 мс) мягкого послезвучия после окончания фонемы, чтобы afade=out 40мс не съел глухую согласную
                let speech_end_idx = k.saturating_sub(quiet_run);
                let target_idx = (speech_end_idx + 6).min(k).min(idx_max);
                return profile.idx_to_time(target_idx);
            }
        } else {
            quiet_run = 0;
        }
    }

    // 3. Если на фоне играет музыка и абсолютной тишины нет — выбираем самый тихий локальный минимум энергии ВПЕРЕДИ `[idx_raw .. idx_max]`
    let post_speech_idx = (lowest_idx + 2).min(idx_max);
    profile.idx_to_time(post_speech_idx)
}

/// Находит самую тихую и свободную от пиков точку в заданном интервале `[min_sec .. max_sec]` вблизи `target_sec`
fn find_cleanest_quiet_point(
    profile: &AudioEnergyProfile,
    target_sec: f64,
    min_sec: f64,
    max_sec: f64,
) -> f64 {
    let idx_target = profile.time_to_idx(target_sec);
    let idx_min = profile.time_to_idx(min_sec);
    let idx_max = profile.time_to_idx(max_sec);
    if idx_max <= idx_min {
        return target_sec;
    }

    let mut best_idx = idx_target.clamp(idx_min, idx_max);
    let mut best_cost = f32::MAX;

    for k in idx_min..=idx_max {
        let rms = profile.smoothed_rms_at(k);
        let peak = profile.peak_db[k];
        // Небольшой штраф за удаление от исходной точки, чтобы при равной тишине не уводить границу далеко
        let dist_sec = ((k as isize - idx_target as isize).abs() as f32) * (profile.step_sec as f32);
        let cost = rms * 0.70 + peak * 0.30 + dist_sec * 3.2;
        if cost < best_cost {
            best_cost = cost;
            best_idx = k;
        }
    }

    profile.idx_to_time(best_idx)
}

/// Выравнивает список готовых интервалов клипов по карте аудио-интенсивности (в окне до ±2.5 сек),
/// гарантируя отсутствие нахлестов соседних клипов и возвращая подробную статистику коррекции.
pub fn refine_selected_intervals_with_audio(
    profile: &AudioEnergyProfile,
    intervals: &mut [(f64, f64, f64, String, String)],
    fragments: &[SubtitleFragment],
    min_dur: f64,
    max_dur: f64,
) -> BoundaryRefinementStats {
    let mut stats = BoundaryRefinementStats {
        total_clips: intervals.len(),
        ..Default::default()
    };

    for idx in 0..intervals.len() {
        let (orig_s, orig_e, _, _, _) = intervals[idx];
        let (mut new_s, mut new_e, r_start, r_end) = refine_clip_bounds_by_audio(
            profile,
            orig_s,
            orig_e,
            fragments,
            2.5,
            min_dur,
            max_dur,
        );

        // Предотвращаем нахлест на предыдущий уже выровненный клип
        if idx > 0 {
            let prev_end = intervals[idx - 1].1;
            if new_s < prev_end + 0.5 {
                new_s = orig_s.max(prev_end + 0.5);
            }
        }
        // Предотвращаем нахлест на следующий клип
        if idx + 1 < intervals.len() {
            let next_start = intervals[idx + 1].0;
            if new_e > next_start - 0.5 {
                new_e = orig_e.min(next_start - 0.5);
            }
        }

        if new_e > new_s + 3.5 {
            let shift_s = (new_s - orig_s).abs();
            let shift_e = (new_e - orig_e).abs();
            let max_s = shift_s.max(shift_e);
            if max_s >= 0.04 {
                stats.adjusted_clips += 1;
                if max_s > stats.max_shift_sec {
                    stats.max_shift_sec = max_s;
                }
            }
            if r_start {
                stats.rescued_speech_starts += 1;
            }
            if r_end {
                stats.rescued_speech_ends += 1;
            }
            intervals[idx].0 = new_s;
            intervals[idx].1 = new_e;
        }
    }

    stats
}

/// Выравнивает границы речевых блоков для Разговорного видео (Ток-видео), персонажных Демок и Хайлайтов
/// по естественным точкам тишины и затухания звука с расширенным окном удержания вдоха (-0.8с) и хвоста речи (+1.5с).
/// Предотвращает обрезание фраз поперек, если субтитры не совпадают с реальной озвучкой по таймингу.
pub fn refine_speech_intervals_by_silence(
    profile: &AudioEnergyProfile,
    intervals: &mut Vec<(f64, f64)>,
    min_dur: f64,
) {
    if intervals.is_empty() || profile.rms_db.is_empty() {
        return;
    }

    for idx in 0..intervals.len() {
        let (raw_s, raw_e) = intervals[idx];
        if !raw_s.is_finite() || !raw_e.is_finite() || raw_e <= raw_s + 0.15 {
            continue;
        }

        // Пределы расширения: до 0.8с до начала (захват тихого вдоха) и до 1.5с после конца (хвост реплики/затухание)
        let min_s_limit = if idx > 0 {
            // Не залезаем на окончание предыдущей фразы (оставляем зазор 0.05с)
            (raw_s - 0.80).max(intervals[idx - 1].1 + 0.05).max(0.0)
        } else {
            (raw_s - 0.80).max(0.0)
        };
        let max_s_limit = (raw_s + 0.35).min(raw_e - min_dur.min(0.20));

        let min_e_limit = (raw_s + min_dur.min(0.25)).max(raw_e - 0.35);
        let max_e_limit = if idx + 1 < intervals.len() {
            // Не залезаем на начало следующей реплики (оставляем зазор 0.05с)
            (raw_e + 1.50).min(intervals[idx + 1].0 - 0.05).min(profile.duration_sec)
        } else {
            (raw_e + 1.50).min(profile.duration_sec)
        };

        if max_s_limit < min_s_limit || max_e_limit < min_e_limit {
            continue;
        }

        let local_s_valley = compute_local_valley_db(profile, raw_s);
        let raw_s_idx = profile.time_to_idx(raw_s);
        let s_rms = profile.smoothed_rms_at(raw_s_idx);

        let new_s = if s_rms > local_s_valley + 1.8 && s_rms > profile.quiet_valley_db + 1.2 {
            // В точке `raw_s` уже звучит голос — ищем тихую паузу перед атакой звука
            find_quiet_valley_before_onset(profile, raw_s, min_s_limit, max_s_limit, local_s_valley)
        } else {
            find_cleanest_quiet_point(profile, raw_s, min_s_limit, max_s_limit)
        };

        let local_e_valley = compute_local_valley_db(profile, raw_e);
        let raw_e_idx = profile.time_to_idx(raw_e);
        let e_rms = profile.smoothed_rms_at(raw_e_idx);

        let new_e = if e_rms > local_e_valley + 1.6 && e_rms > profile.quiet_valley_db + 1.0 {
            // В точке `raw_e` речь еще продолжается — удерживаем до затухания звука
            resolve_active_end_boundary(profile, raw_e, min_e_limit, max_e_limit, local_e_valley)
        } else {
            find_cleanest_quiet_point(profile, raw_e, min_e_limit, max_e_limit)
        };

        let final_s = (new_s * 100.0).round() / 100.0;
        let final_e = (new_e * 100.0).round() / 100.0;

        if final_e > final_s + 0.20 {
            intervals[idx].0 = final_s;
            intervals[idx].1 = final_e;
        }
    }
}

/// Находит самые громкие и динамичные экшн-сцены в серии (взрывы, сражения, магия, боевой саундтрек),
/// которые могли не попасть в текстовый отбор из-за отсутствия субтитров или малого числа слов.
/// Строго комбинирует пики звуковой интенсивности + плотность смены кадров (`scene_cuts`) и автоматически отсекает OP/ED!
#[allow(clippy::too_many_arguments)]
pub fn extract_high_intensity_action_windows(
    profile: &AudioEnergyProfile,
    scene_cuts: &[f64],
    fragments: &[SubtitleFragment],
    scenes: &[crate::analyzer::SceneCandidate],
    min_dur: f64,
    target_dur: f64,
    max_dur: f64,
    intro_skip: f64,
    outro_limit: f64,
) -> Vec<(f64, f64, f64, String, String)> {
    let mut action_windows = Vec::new();
    if profile.rms_db.len() < 100 || profile.duration_sec < min_dur {
        return action_windows;
    }

    let win_sec = safe_clamp_f64(target_dur, min_dur, max_dur);
    let win_frames = (win_sec / profile.step_sec).round().max(20.0) as usize;
    let step_frames = (2.5 / profile.step_sec).round().max(5.0) as usize;

    let start_idx = profile.time_to_idx(intro_skip);
    let end_idx = profile.time_to_idx(outro_limit.min(profile.duration_sec));
    if end_idx <= start_idx + win_frames {
        return action_windows;
    }

    // Кандидаты: (raw_start, raw_end, action_score, local_cuts, peak_db_90)
    let mut raw_candidates: Vec<(f64, f64, f64, usize)> = Vec::new();

    let mut i = start_idx;
    while i + win_frames <= end_idx {
        let w_start = profile.idx_to_time(i);
        let w_end = profile.idx_to_time(i + win_frames);

        // 1. Строго исключаем зоны Опенинга и Эндинга (OP/ED)
        if profile.overlaps_op_ed(w_start, w_end) {
            i += step_frames;
            continue;
        }

        // Дополнительная защита от неразмеченного эндинга в последних 95 секундах 20+-минутной серии
        if profile.duration_sec >= 1200.0 && w_end >= profile.duration_sec - 95.0 {
            i += step_frames;
            continue;
        }

        // 2. Проверяем плотность визуальных монтажных склеек (`scene_cuts`) внутри окна `[w_start - 1.5 .. w_end + 1.5]`
        let local_cuts = scene_cuts
            .iter()
            .filter(|&&t| t >= w_start - 1.5 && t <= w_end + 1.5)
            .count();

        // Для настоящего экшена (чтобы не брать статичный экран с громким гулом) требуется минимум 3 смены кадра
        if local_cuts < 3 {
            i += step_frames;
            continue;
        }

        // 3. Оцениваем энергетический профиль окна (громкость пиков + динамический перепад взрывов/ударов)
        let rms_slice = &profile.rms_db[i..i + win_frames];
        let peak_slice = &profile.peak_db[i..i + win_frames];

        let loud_frames = rms_slice
            .iter()
            .filter(|&&db| db >= profile.loud_peak_db - 2.0)
            .count();
        let loud_ratio = (loud_frames as f64) / (win_frames as f64);

        // Требуем, чтобы окно действительно содержало мощный звуковой пик (хотя бы 18% времени на пиковой мощности)
        if loud_ratio < 0.18 {
            i += step_frames;
            continue;
        }

        // Считаем динамическую взрывную атаку (средний скачок громкости между соседними 60-мс интервалами)
        let mut transient_jumps = 0.0f64;
        for k in (i + 3)..(i + win_frames) {
            let diff = (profile.rms_db[k] - profile.rms_db[k - 3]).abs() as f64;
            if diff >= 4.5 {
                transient_jumps += diff;
            }
        }
        let transient_norm = (transient_jumps / (win_frames as f64 * 2.2)).clamp(0.0, 1.0);

        let max_peak = peak_slice
            .iter()
            .copied()
            .fold(-90.0f32, f32::max);

        // Требуем реальный пик громкости вблизи максимума дорожки
        if max_peak < profile.loud_peak_db + 1.0 {
            i += step_frames;
            continue;
        }

        // Вычисляем итоговый рейтинг экшн-сцены (0.72 .. 0.94)
        let cut_bonus = ((local_cuts as f64 - 2.0) * 0.022).clamp(0.02, 0.16);
        let loud_bonus = (loud_ratio * 0.22).clamp(0.04, 0.16);
        let transient_bonus = (transient_norm * 0.12).clamp(0.01, 0.10);

        // Проверяем, есть ли подтверждение от Vision AI (`scenes`) в этом интервале
        let vision_bonus = scenes
            .iter()
            .filter(|s| s.timestamp_sec >= w_start - 2.0 && s.timestamp_sec <= w_end + 2.0)
            .map(|s| ((s.intensity - 0.72) * 0.18).clamp(0.0, 0.06))
            .fold(0.0f64, f64::max);

        let action_score = (0.64 + cut_bonus + loud_bonus + transient_bonus + vision_bonus).clamp(0.70, 0.94);

        raw_candidates.push((w_start, w_end, action_score, local_cuts));
        i += step_frames;
    }

    // Сортируем по убыванию силы экшн-пика и выбираем до 8 независимых экшн-кульминаций серии
    raw_candidates.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    let min_action_dist = (profile.duration_sec / 35.0).clamp(18.0, 40.0);
    let mut chosen_raw: Vec<(f64, f64, f64, usize)> = Vec::new();
    for cand in raw_candidates {
        let too_close = chosen_raw
            .iter()
            .any(|c| (c.0 - cand.0).abs() < min_action_dist);
        if !too_close {
            chosen_raw.push(cand);
        }
        if chosen_raw.len() >= 8 {
            break;
        }
    }

    for (raw_s, raw_e, score, cuts) in chosen_raw {
        // Выравниваем границы экшн-сцены по тихим местам в окне до ±2.5 сек!
        let (clean_s, clean_e, _, _) = refine_clip_bounds_by_audio(
            profile,
            raw_s,
            raw_e,
            fragments,
            2.5,
            min_dur,
            max_dur,
        );

        if clean_e - clean_s < min_dur * 0.85 || profile.overlaps_op_ed(clean_s, clean_e) {
            continue;
        }

        // Если внутри экшн-сцены есть реплики, берем их для превью в логе; иначе помечаем как «Экшн-кульминация (пик звука)»
        let cues_inside: Vec<&SubtitleFragment> = fragments
            .iter()
            .filter(|f| {
                f.end > clean_s + 0.3
                    && f.start < clean_e - 0.3
                    && !crate::whisper::is_whisper_hallucination(&f.text)
            })
            .collect();

        let (first_label, last_label) = if let (Some(first_f), Some(last_f)) = (cues_inside.first(), cues_inside.last()) {
            let f_str: String = first_f.text.chars().take(36).collect();
            let l_str: String = last_f.text.chars().take(36).collect();
            (format!("[Экшн] {}", f_str), l_str)
        } else {
            (
                format!("Экшн-пик звука ({} склеек)", cuts),
                "Боевая/динамичная сцена".to_string(),
            )
        };

        action_windows.push((clean_s, clean_e, score, first_label, last_label));
    }

    action_windows
}

/// Метрики голосовой экспрессии, динамики хука (первые 3 сек), финального панчлайна и «мертвых пауз» внутри кандидата
#[derive(Clone, Debug, Default)]
pub struct VocalEmotionMetrics {
    pub vocal_expressiveness: f64,
    pub hook_energy_score: f64,
    pub punchline_energy_score: f64,
    pub dead_air_ratio: f64,
    pub max_dead_pause_sec: f64,
}

/// Вычисляет мультимодальные акустические метрики для окна кандидата `[start_sec, end_sec]`:
/// - `hook_energy_score`: сила звуковой атаки и динамики голоса в первых 3.2 сек ролика,
/// - `punchline_energy_score`: эмоциональный пик (смех, возглас, кульминация) в финальной трети ролика,
/// - `vocal_expressiveness`: интонационная выразительность (перепад громкости + модуляция ZCR, отличающая живую эмоцию от монотонного бубнежа),
/// - `dead_air_ratio` и `max_dead_pause_sec`: доля пустой тишины и длина самой затянутой технической паузы.
pub fn compute_vocal_emotion_metrics(
    profile: &AudioEnergyProfile,
    start_sec: f64,
    end_sec: f64,
) -> VocalEmotionMetrics {
    let dur = (end_sec - start_sec).max(0.1);
    if profile.rms_db.len() < 20 || end_sec <= start_sec + 0.5 {
        return VocalEmotionMetrics {
            vocal_expressiveness: 0.5,
            hook_energy_score: 0.5,
            punchline_energy_score: 0.5,
            dead_air_ratio: 0.0,
            max_dead_pause_sec: 0.0,
        };
    }

    let s_idx = profile.time_to_idx(start_sec);
    let e_idx = profile.time_to_idx(end_sec);
    if e_idx <= s_idx + 4 {
        return VocalEmotionMetrics::default();
    }

    let slice_rms = &profile.rms_db[s_idx..=e_idx];
    let slice_zcr = &profile.zcr[s_idx..=e_idx];
    let total_frames = slice_rms.len().max(1);

    let speech_span = (profile.loud_peak_db - profile.speech_threshold_db).max(4.0);

    // 1. Оценка «мертвых пауз» (Dead Air)
    let mut dead_frames = 0usize;
    let mut curr_dead_run = 0usize;
    let mut max_dead_run = 0usize;
    for &db in slice_rms {
        if db <= profile.quiet_valley_db - 1.2 {
            dead_frames += 1;
            curr_dead_run += 1;
            if curr_dead_run > max_dead_run {
                max_dead_run = curr_dead_run;
            }
        } else {
            curr_dead_run = 0;
        }
    }
    let dead_air_ratio = (dead_frames as f64) / (total_frames as f64);
    let max_dead_pause_sec = (max_dead_run as f64) * profile.step_sec;

    // 2. Интонационная выразительность (динамический размах активной речи + скачки громкости + ZCR смеха/эмоций)
    let mut active_rms: Vec<f32> = slice_rms
        .iter()
        .copied()
        .filter(|&v| v > profile.quiet_valley_db + 1.0)
        .collect();
    active_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let dynamic_spread_norm = if active_rms.len() >= 10 {
        let p20 = active_rms[active_rms.len() * 20 / 100];
        let p90 = active_rms[active_rms.len() * 90 / 100];
        (((p90 - p20) as f64) / 11.0).clamp(0.0, 1.0)
    } else {
        0.25
    };

    let mut bursts = 0usize;
    for k in 2..slice_rms.len() {
        let jump = (slice_rms[k] - slice_rms[k - 2]).abs();
        if jump >= 3.8 && slice_rms[k] >= profile.speech_threshold_db {
            bursts += 1;
        }
    }
    let burst_rate_norm = ((bursts as f64) / (dur * 2.4)).clamp(0.0, 1.0);

    let expressive_zcr_frames = slice_zcr
        .iter()
        .zip(slice_rms.iter())
        .filter(|(&z, &r)| r >= profile.speech_threshold_db && z >= 0.18)
        .count();
    let zcr_norm = ((expressive_zcr_frames as f64) / (total_frames as f64 * 0.28)).clamp(0.0, 1.0);

    let vocal_expressiveness =
        (dynamic_spread_norm * 0.45 + burst_rate_norm * 0.35 + zcr_norm * 0.20).clamp(0.0, 1.0);

    // 3. Оценка Хука первых 3.2 секунд
    let hook_end_sec = (start_sec + 3.2).min(end_sec);
    let h_end_idx = profile.time_to_idx(hook_end_sec).max(s_idx + 1).min(e_idx);
    let hook_slice = &profile.rms_db[s_idx..=h_end_idx];
    let hook_max_db = hook_slice.iter().copied().fold(-90.0f32, f32::max);
    let hook_active_cnt = hook_slice
        .iter()
        .filter(|&&db| db >= profile.speech_threshold_db - 1.0)
        .count();
    let hook_active_ratio = (hook_active_cnt as f64) / (hook_slice.len().max(1) as f64);
    let hook_peak_norm =
        (((hook_max_db - profile.speech_threshold_db) / speech_span) as f64).clamp(0.0, 1.0);
    let hook_energy_score = (hook_peak_norm * 0.60 + hook_active_ratio * 0.40).clamp(0.0, 1.0);

    // 4. Оценка Панчлайна (финальные 32% длительности клипа, от 2.5 до 5.5 сек до конца)
    let punch_win = safe_clamp_f64(dur * 0.32, 2.5, 5.5);
    let punch_start_sec = (end_sec - punch_win).max(start_sec);
    let p_start_idx = profile.time_to_idx(punch_start_sec).clamp(s_idx, e_idx.saturating_sub(1).max(s_idx));
    let punch_slice = &profile.rms_db[p_start_idx..=e_idx];
    let punch_max_db = punch_slice.iter().copied().fold(-90.0f32, f32::max);
    let punch_loud_cnt = punch_slice
        .iter()
        .filter(|&&db| db >= profile.speech_threshold_db + 1.5)
        .count();
    let punch_loud_ratio = (punch_loud_cnt as f64) / (punch_slice.len().max(1) as f64);
    let punch_peak_norm =
        (((punch_max_db - profile.speech_threshold_db) / speech_span) as f64).clamp(0.0, 1.0);
    let punchline_energy_score =
        (punch_peak_norm * 0.65 + punch_loud_ratio * 0.35).clamp(0.0, 1.0);

    VocalEmotionMetrics {
        vocal_expressiveness,
        hook_energy_score,
        punchline_energy_score,
        dead_air_ratio,
        max_dead_pause_sec,
    }
}

fn count_reactions_by_kind(zones: &[AudioReactionZone]) -> (usize, usize, usize) {
    let mut l = 0usize;
    let mut a = 0usize;
    let mut b = 0usize;
    for z in zones {
        match z.kind {
            ReactionKind::Laughter => l += 1,
            ReactionKind::Applause => a += 1,
            ReactionKind::ActionBurst => b += 1,
        }
    }
    (l, a, b)
}

/// Вычисляет спектр мощности для 512 вещественных отсчетов (окно Ханна уже применено).
/// Возвращает первые 257 бинов `[0..=256]` (`DC .. Nyquist`).
fn compute_fft_512_power(windowed_samples: &[f64; 512]) -> [f64; 257] {
    const N: usize = 512;
    let mut re = *windowed_samples;
    let mut im = [0.0_f64; N];

    // Bit-reversal permutation для N = 512 (9 бит)
    let mut j = 0usize;
    for i in 1..N {
        let mut bit = N >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Итеративный алгоритм Кули — Тьюки (radix-2)
    let mut len = 2usize;
    while len <= N {
        let half = len >> 1;
        let angle_step = -2.0 * std::f64::consts::PI / (len as f64);
        let wlen_re = angle_step.cos();
        let wlen_im = angle_step.sin();

        let mut start = 0usize;
        while start < N {
            let mut w_re = 1.0_f64;
            let mut w_im = 0.0_f64;
            for k in 0..half {
                let u_idx = start + k;
                let v_idx = u_idx + half;
                let t_re = re[v_idx] * w_re - im[v_idx] * w_im;
                let t_im = re[v_idx] * w_im + im[v_idx] * w_re;
                re[v_idx] = re[u_idx] - t_re;
                im[v_idx] = im[u_idx] - t_im;
                re[u_idx] += t_re;
                im[u_idx] += t_im;

                let next_w_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_w_re;
            }
            start += len;
        }
        len <<= 1;
    }

    let mut power = [0.0_f64; 257];
    for k in 0..=256 {
        power[k] = re[k] * re[k] + im[k] * im[k];
    }
    power
}

#[derive(Clone, Copy)]
struct SpectralFrameFeat {
    rms: f64,
    flatness: f64,
    high_ratio: f64,
    zcr: f64,
}

/// Детектор акустических реакций по методике ViralCut с OST-компенсацией для аниме:
/// - Смех (`Laughter`): 4–7 Гц модуляция ВЧ-огибающей (`modulation > 0.38`, `high_ratio > 0.30`)
/// - Аплодисменты (`Applause`): устойчивый широкополосный ВЧ-шум (`flatness > 0.10`, `high_ratio > 0.50`, `zcr > 0.24`)
/// - Всплеск экшена / крика поверх OST (`ActionBurst`): резкий контрастный подъём над локальной медианой (`>= 2.1x`)
fn detect_audio_reactions_from_pcm(
    pcm_slice: &[u8],
    sample_rate: usize,
    op_ed_zones: &[(f64, f64)],
) -> Vec<AudioReactionZone> {
    const N_FFT: usize = 512;
    const HOP: usize = 256;

    let total_samples = pcm_slice.len() / 2;
    if total_samples < N_FFT * 4 || sample_rate < 16000 {
        return Vec::new();
    }

    // Декодируем PCM i16 mono -> нормализованный f64 [-1.0..1.0]
    let mut samples = Vec::with_capacity(total_samples);
    for pair in pcm_slice.chunks_exact(2) {
        let s = i16::from_le_bytes([pair[0], pair[1]]) as f64 / 32768.0;
        samples.push(s);
    }

    // Предрасчет окна Ханна (512 точек)
    let mut hann = [0.0_f64; N_FFT];
    for n in 0..N_FFT {
        hann[n] = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * (n as f64) / ((N_FFT - 1) as f64)).cos());
    }

    let num_frames = (samples.len().saturating_sub(N_FFT)) / HOP + 1;
    let mut feats = Vec::with_capacity(num_frames);

    // Полоса 1.5–7 кГц в 512-точечном FFT при 16 кГц (шаг 31.25 Гц/бин): бины 48..=224
    let bin_lo = ((1500.0 * (N_FFT as f64)) / (sample_rate as f64)).round().max(1.0) as usize;
    let bin_hi = ((7000.0 * (N_FFT as f64)) / (sample_rate as f64)).round().min(256.0) as usize;

    for f_idx in 0..num_frames {
        let offset = f_idx * HOP;
        let frame_slice = &samples[offset..offset + N_FFT];

        let mut sum_sq = 0.0_f64;
        let mut crossings = 0usize;
        let mut prev_pos = frame_slice[0] >= 0.0;
        let mut windowed = [0.0_f64; N_FFT];

        for k in 0..N_FFT {
            let v = frame_slice[k];
            sum_sq += v * v;
            windowed[k] = v * hann[k];
            if k > 0 && k < HOP {
                let is_pos = v >= 0.0;
                if is_pos != prev_pos {
                    crossings += 1;
                }
                prev_pos = is_pos;
            }
        }

        let rms = (sum_sq / (N_FFT as f64)).sqrt();
        let zcr = (crossings as f64) / (HOP as f64);

        let power = compute_fft_512_power(&windowed);
        let mut total_pow = 0.0_f64;
        let mut high_pow = 0.0_f64;
        let mut log_sum = 0.0_f64;
        let non_dc_cnt = 256.0_f64;

        for b in 1..=256 {
            let p = power[b].max(1e-12);
            total_pow += p;
            log_sum += p.ln();
            if b >= bin_lo && b <= bin_hi {
                high_pow += p;
            }
        }

        let arith_mean = (total_pow / non_dc_cnt).max(1e-12);
        let geom_mean = (log_sum / non_dc_cnt).exp();
        let flatness = (geom_mean / arith_mean).clamp(0.0, 1.0);
        let high_ratio = (high_pow / total_pow.max(1e-12)).clamp(0.0, 1.0);

        feats.push(SpectralFrameFeat {
            rms,
            flatness,
            high_ratio,
            zcr,
        });
    }

    if feats.len() < 40 {
        return Vec::new();
    }

    // 20-й перцентиль RMS (порог тишины quiet_floor)
    let mut sorted_rms: Vec<f64> = feats.iter().map(|f| f.rms).collect();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let quiet_floor = sorted_rms[sorted_rms.len() * 20 / 100].max(1e-4);

    let frames_per_sec = (sample_rate as f64) / (HOP as f64);
    let win_frames = (1.0 * frames_per_sec).round().max(12.0) as usize;
    let step_frames = (0.25 * frames_per_sec).round().max(4.0) as usize;
    let ost_half_win = (10.0 * frames_per_sec).round() as usize;

    let mut raw_laughter: Vec<(f64, f64, f64)> = Vec::new();
    let mut raw_applause: Vec<(f64, f64, f64)> = Vec::new();
    let mut raw_bursts: Vec<(f64, f64, f64)> = Vec::new();

    let overlaps_op_ed = |s: f64, e: f64| -> bool {
        op_ed_zones.iter().any(|&(zs, ze)| e > zs && s < ze)
    };

    let mut idx = 0usize;
    while idx + win_frames <= feats.len() {
        let t_start = (idx as f64) / frames_per_sec;
        let t_end = ((idx + win_frames) as f64) / frames_per_sec;

        if overlaps_op_ed(t_start, t_end) {
            idx += step_frames;
            continue;
        }

        let slice = &feats[idx..idx + win_frames];

        // Локальная медиана громкости в радиусе ±10с для OST-компенсации
        let bg_s = idx.saturating_sub(ost_half_win);
        let bg_e = (idx + win_frames + ost_half_win).min(feats.len());
        let mut bg_vals: Vec<f64> = feats[bg_s..bg_e].iter().step_by(4).map(|f| f.rms).collect();
        bg_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let local_median = if !bg_vals.is_empty() {
            bg_vals[bg_vals.len() / 2].max(quiet_floor)
        } else {
            quiet_floor
        };

        let active_thresh = (quiet_floor * 1.45).max(local_median * 0.65);
        let mut active_cnt = 0usize;
        let mut sum_rms = 0.0_f64;
        let mut max_rms = 0.0_f64;
        let mut weight_sum = 0.0_f64;
        let mut w_flat = 0.0_f64;
        let mut w_high = 0.0_f64;
        let mut w_zcr = 0.0_f64;

        for f in slice {
            if f.rms >= active_thresh {
                active_cnt += 1;
            }
            sum_rms += f.rms;
            if f.rms > max_rms {
                max_rms = f.rms;
            }
            let w = (f.rms - quiet_floor * 0.7).max(0.0);
            weight_sum += w;
            w_flat += f.flatness * w;
            w_high += f.high_ratio * w;
            w_zcr += f.zcr * w;
        }

        if weight_sum <= 1e-9 || active_cnt == 0 {
            idx += step_frames;
            continue;
        }

        let active_ratio = (active_cnt as f64) / (win_frames as f64);
        let mean_rms = (sum_rms / (win_frames as f64)).max(1e-9);
        let var_rms = slice
            .iter()
            .map(|f| {
                let d = f.rms - mean_rms;
                d * d
            })
            .sum::<f64>()
            / (win_frames as f64);
        let modulation = (var_rms.sqrt() / mean_rms).clamp(0.0, 2.0);

        let avg_flat = w_flat / weight_sum;
        let avg_high = w_high / weight_sum;
        let avg_zcr = w_zcr / weight_sum;

        // 1. Смех (отчётливые ритмичные ВЧ-пульсации 4-7 Гц выше фоновой речи и OST)
        if active_ratio >= 0.50
            && modulation > 0.50
            && avg_flat > 0.03
            && avg_flat < 0.55
            && avg_high > 0.34
            && avg_zcr > 0.05
            && avg_zcr < 0.52
            && max_rms >= local_median * 1.48
        {
            let sc = ((avg_high * 1.6).min(1.0) * (0.45 + modulation.min(1.0))).clamp(0.42, 0.98);
            raw_laughter.push((t_start, t_end, sc));
        }

        // 2. Аплодисменты (устойчивый широкополосный шум, защищенный от ровного саундтрека)
        if active_ratio >= 0.65
            && modulation < 0.50
            && avg_flat > 0.12
            && avg_high > 0.52
            && avg_zcr > 0.25
            && max_rms >= quiet_floor * 2.2
        {
            let sc = ((avg_flat * 4.0).min(1.0) * (avg_high * 1.2).min(1.0)).clamp(0.42, 0.98);
            raw_applause.push((t_start, t_end, sc));
        }

        // 3. Контрастный эмоциональный крик / экшен-всплеск поверх фонового OST (аниме и игры)
        let contrast_ratio = max_rms / local_median.max(1e-6);
        if active_ratio >= 0.30
            && contrast_ratio >= 2.85
            && max_rms >= quiet_floor * 3.8
            && (avg_high > 0.30 || modulation >= 0.48)
        {
            let sc = ((contrast_ratio - 2.1) * 0.34).clamp(0.45, 0.96);
            raw_bursts.push((t_start, t_end, sc));
        }

        idx += step_frames;
    }

    let merge_and_trim = |raw: Vec<(f64, f64, f64)>, kind: ReactionKind, min_dur_sec: f64| -> Vec<AudioReactionZone> {
        if raw.is_empty() {
            return Vec::new();
        }
        let mut merged: Vec<(f64, f64, f64)> = Vec::new();
        for (s, e, sc) in raw {
            if let Some(last) = merged.last_mut() {
                if s <= last.1 + 1.0 {
                    last.1 = last.1.max(e);
                    if sc > last.2 {
                        last.2 = sc;
                    }
                    continue;
                }
            }
            merged.push((s, e, sc));
        }

        // Подрезаем тихие края по сглаженной энергии `(rms * high_ratio)`
        let mut trimmed_zones: Vec<AudioReactionZone> = Vec::new();
        for (ms, me, sc) in merged {
            let fi_s = ((ms * frames_per_sec).floor() as usize).min(feats.len().saturating_sub(1));
            let fi_e = ((me * frames_per_sec).ceil() as usize).min(feats.len().saturating_sub(1));
            if fi_e <= fi_s + 2 {
                continue;
            }
            let energies: Vec<f64> = feats[fi_s..=fi_e]
                .iter()
                .map(|f| f.rms * (f.high_ratio + 0.20))
                .collect();
            let mut sorted_e = energies.clone();
            sorted_e.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let med_e = sorted_e[sorted_e.len() / 2];
            let trim_thr = (quiet_floor * 0.02).max(med_e * 0.25);

            let mut trim_l = 0usize;
            while trim_l < energies.len() && energies[trim_l] < trim_thr {
                trim_l += 1;
            }
            let mut trim_r = energies.len().saturating_sub(1);
            while trim_r > trim_l && energies[trim_r] < trim_thr {
                trim_r -= 1;
            }

            let final_s = ((fi_s + trim_l) as f64) / frames_per_sec;
            let final_e = ((fi_s + trim_r + 1) as f64) / frames_per_sec;
            if final_e - final_s >= min_dur_sec && !overlaps_op_ed(final_s, final_e) {
                trimmed_zones.push(AudioReactionZone {
                    start_sec: (final_s * 100.0).round() / 100.0,
                    end_sec: (final_e * 100.0).round() / 100.0,
                    kind: kind.clone(),
                    score: sc,
                });
            }
        }

        // NMS с паузой восстановления >= 3.0с между реакциями одного типа (убирает серию ложных дроблений на шумной сцене)
        trimmed_zones.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut out: Vec<AudioReactionZone> = Vec::new();
        for z in trimmed_zones {
            let too_close = out.iter().any(|kept| {
                let gap = if z.start_sec > kept.end_sec {
                    z.start_sec - kept.end_sec
                } else if kept.start_sec > z.end_sec {
                    kept.start_sec - z.end_sec
                } else {
                    0.0
                };
                gap < 3.0
            });
            if !too_close {
                out.push(z);
            }
        }
        out
    };

    let mut all_zones = Vec::new();
    all_zones.extend(merge_and_trim(raw_laughter, ReactionKind::Laughter, 0.85));
    all_zones.extend(merge_and_trim(raw_applause, ReactionKind::Applause, 1.00));
    all_zones.extend(merge_and_trim(raw_bursts, ReactionKind::ActionBurst, 0.75));
    all_zones.sort_by(|a, b| a.start_sec.partial_cmp(&b.start_sec).unwrap_or(std::cmp::Ordering::Equal));
    all_zones
}

