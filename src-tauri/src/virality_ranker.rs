// src-tauri/src/virality_ranker.rs
//! Многофакторный анализатор виральности, удержания и маржинальной диверсификации клипов
//! (вдохновлено лучшими практиками boCut_ / Auto-Shorts движков, адаптировано под речь, подкасты и аниме).

use std::collections::HashSet;
use crate::audio_analyzer::AudioEnergyProfile;
use crate::text_analyzer::{
    compute_hook_and_punchline_text_metrics,
    has_incomplete_clause,
    has_terminal_punctuation,
    is_filler_or_water_fragment,
    is_weak_clip_ending,
    is_weak_clip_start,
    SubtitleFragment,
};

use crate::analyzer::{
    detect_vision_weight_profile,
    evaluate_vision_assessment,
    format_vision_assessment_log,
    SceneCandidate,
    VisionAssessment,
    VisionWeightResult,
};

/// Прозрачная декомпозиция факторов виральности и удержания конкретного клипа
#[derive(Debug, Clone)]
pub struct ViralityMetrics {
    pub hook_score: f64,
    pub retention_score: f64,
    pub emotion_score: f64,
    pub payoff_score: f64,
    pub completeness_score: f64,
    pub length_fit_score: f64,
    pub composite_score: f64,
    pub vision_applied: bool,
    pub vision_total_delta: f64,
    pub vision_is_penalized: bool,
    pub vision_assessment: Option<VisionAssessment>,
    pub vision_weight: Option<VisionWeightResult>,
}

#[derive(Debug, Clone, Default)]
pub struct ViralitySelectionReport {
    pub avg_composite: f64,
    pub avg_hook: f64,
    pub avg_retention: f64,
    pub trigram_penalized: usize,
    pub proximity_penalized: usize,
    pub vision_profile_label: String,
    pub vision_adjusted_count: usize,
    pub vision_penalized_count: usize,
    pub vision_log_entries: Vec<String>,
}

/// Нормализованное слово (без знаков препинания, с заменой `ё` -> `е`) для триграммного отпечатка
fn normalize_words(text: &str) -> Vec<String> {
    let (_, clean_body) = crate::subtitles_parser::extract_srt_character_prefix(text);
    clean_body
        .to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_string())
        .collect()
}

/// Строит множество слово-триграмм (`w0 w1 w2`) для быстрого поиска повторов тезисов и флешбэков
pub fn extract_word_trigrams(text: &str) -> HashSet<String> {
    let words = normalize_words(text);
    let mut trigrams = HashSet::new();
    if words.len() < 3 {
        return trigrams;
    }
    for win in words.windows(3) {
        trigrams.insert(format!("{} {} {}", win[0], win[1], win[2]));
    }
    trigrams
}

/// Вычисляет долю тишины (dead-air) и восходящую аудио-дугу (насколько вторая половина сильнее первой)
fn compute_audio_retention_and_arc(
    profile: Option<&AudioEnergyProfile>,
    start_sec: f64,
    end_sec: f64,
) -> (f64, f64, f64) {
    let Some(prof) = profile else {
        return (0.15, 0.0, 0.45);
    };
    if prof.rms_db.is_empty() || end_sec <= start_sec + 0.2 {
        return (0.15, 0.0, 0.45);
    }

    let s_idx = prof.time_to_idx(start_sec);
    let e_idx = prof.time_to_idx(end_sec).min(prof.rms_db.len().saturating_sub(1));
    if s_idx >= e_idx {
        return (0.15, 0.0, 0.45);
    }

    let slice = &prof.rms_db[s_idx..=e_idx];
    let total = slice.len().max(1) as f64;
    let silence_thresh = (prof.speech_threshold_db - 2.5).max(prof.quiet_valley_db + 2.0);
    let quiet_cnt = slice.iter().filter(|&&db| db < silence_thresh).count() as f64;
    let dead_air_ratio = (quiet_cnt / total).clamp(0.0, 1.0);

    let mid = slice.len() / 2;
    let first_half_avg = if mid > 0 {
        slice[..mid].iter().copied().sum::<f32>() / (mid as f32)
    } else {
        prof.quiet_valley_db
    };
    let second_half_avg = if slice.len() > mid {
        slice[mid..].iter().copied().sum::<f32>() / ((slice.len() - mid) as f32)
    } else {
        first_half_avg
    };

    // Восходящая дуга напряжения (подводка -> эмоциональный / боевой пик)
    let arc_gain_db = (second_half_avg - first_half_avg) as f64;
    let arc_bonus = if arc_gain_db > 0.8 {
        ((arc_gain_db - 0.8) / 8.0).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let (_, l_cnt, a_cnt, b_cnt) = prof.get_reaction_bonus_between(start_sec, end_sec);
    let peak_e = prof.get_peak_energy_between(start_sec, end_sec);
    let reaction_boost = if l_cnt + a_cnt + b_cnt > 0 { 0.14 } else { 0.0 };
    let audio_activity = ((1.0 - dead_air_ratio) * 0.55 + peak_e * 0.35 + reaction_boost).clamp(0.0, 1.0);

    (dead_air_ratio, arc_bonus, audio_activity)
}

/// Подбирает наиболее релевантную структурированную визуальную оценку `VisionAssessment` для окна клипа:
/// если внутри клипа встретился технический кадр (титры/заставка/пауза), приоритет отдаётся ему,
/// иначе берётся ближайшая по времени проверенная сцена в радиусе ±4.0 сек от окна.
fn find_best_vision_assessment<'a>(
    scenes: &'a [SceneCandidate],
    start_sec: f64,
    end_sec: f64,
) -> Option<&'a VisionAssessment> {
    let mid = (start_sec + end_sec) * 0.5;
    let mut tech_hit: Option<&'a VisionAssessment> = None;
    let mut closest: Option<(f64, &'a VisionAssessment)> = None;

    for sc in scenes {
        let Some(ref v) = sc.vision_assessment else {
            continue;
        };
        if sc.timestamp_sec >= start_sec - 4.0 && sc.timestamp_sec <= end_sec + 4.0 {
            if v.is_technical
                && sc.timestamp_sec >= start_sec + 0.5
                && sc.timestamp_sec <= end_sec - 0.5
            {
                tech_hit = Some(v);
                break;
            }
            let dist = (sc.timestamp_sec - mid).abs();
            if closest.map(|(d, _)| dist < d).unwrap_or(true) {
                closest = Some((dist, v));
            }
        }
    }

    tech_hit.or_else(|| closest.map(|(_, v)| v))
}

/// Вычисляет многофакторный индекс виральности и удержания для одного кандидата `[start_sec, end_sec]`
#[allow(clippy::too_many_arguments)]
pub fn score_clip_virality(
    start_sec: f64,
    end_sec: f64,
    base_score: f64,
    fragments: &[SubtitleFragment],
    text_scores: &[f64],
    audio_profile: Option<&AudioEnergyProfile>,
    scenes: &[SceneCandidate],
    ai_prompt: Option<&str>,
    target_dur: f64,
    min_dur: f64,
    max_dur: f64,
) -> ViralityMetrics {
    let dur = (end_sec - start_sec).max(0.5);

    // Находим диапазон субтитров внутри окна [start_sec, end_sec]
    let mut first_idx: Option<usize> = None;
    let mut last_idx: Option<usize> = None;
    let mut dialogue_parts: Vec<&str> = Vec::new();
    let mut exclamations = 0usize;
    let mut max_cue_score = 0.0_f64;
    let mut sum_cue_score = 0.0_f64;
    let mut cue_count = 0usize;

    for (idx, f) in fragments.iter().enumerate() {
        if f.end > start_sec + 0.10 && f.start < end_sec - 0.10 {
            if first_idx.is_none() {
                first_idx = Some(idx);
            }
            last_idx = Some(idx);
            let t = f.text.trim();
            if !t.is_empty() {
                dialogue_parts.push(t);
                if t.contains('!') {
                    exclamations += 1;
                }
                let sc = text_scores.get(idx).copied().unwrap_or(0.45);
                if sc > max_cue_score {
                    max_cue_score = sc;
                }
                sum_cue_score += sc;
                cue_count += 1;
            }
        }
    }

    let joined_dialogue = dialogue_parts.join(" ");
    let word_count = normalize_words(&joined_dialogue).len();
    let wps = (word_count as f64) / dur;

    let (dead_air_ratio, arc_bonus, audio_activity) =
        compute_audio_retention_and_arc(audio_profile, start_sec, end_sec);

    let (hook_text, punch_text, filler_ratio) = match (first_idx, last_idx) {
        (Some(s), Some(e)) => compute_hook_and_punchline_text_metrics(fragments, s, e, text_scores),
        _ => (0.40, 0.40, 0.0),
    };

    // 1. ХУК (первые ~3.2 сек): текст + энергия аудио-входа + цифры/вопрос - штраф за "ну/короче" на старте
    let opening_audio = audio_profile
        .map(|p| p.get_peak_energy_between(start_sec, (start_sec + 3.2).min(end_sec)))
        .unwrap_or(0.45);
    let mut hook_score = (hook_text * 0.65 + opening_audio * 0.35).clamp(0.0, 1.0);
    if let Some(s) = first_idx {
        let first_text = fragments[s].text.trim();
        if first_text.chars().any(|c| c.is_ascii_digit()) {
            hook_score += 0.08;
        }
        if is_filler_or_water_fragment(first_text) || is_weak_clip_start(fragments, s) {
            hook_score -= 0.20;
        }
    }
    hook_score = hook_score.clamp(0.05, 1.0);

    // 2. УДЕРЖАНИЕ (темп речи + аудио-активность + восходящая дуга напряжения - штраф за паузы/воду)
    // Для разговорных роликов идеальный темп 1.7..4.0 сл/сек; для экшен-аниме без плотной речи опираемся на audio_activity.
    let pace_score = if word_count >= 5 {
        if (1.6..=4.2).contains(&wps) {
            0.90
        } else if wps > 4.2 {
            (0.90 - (wps - 4.2) * 0.10).clamp(0.50, 0.90)
        } else {
            (wps / 1.6 * 0.85).clamp(0.25, 0.85)
        }
    } else {
        // Мало слов (возможна экшен-сцена / музыкальный пик в аниме)
        audio_activity
    };

    let dead_air_penalty = if dead_air_ratio > 0.36 {
        ((dead_air_ratio - 0.36) * 0.65).clamp(0.0, 0.30)
    } else {
        0.0
    };
    let retention_score = (pace_score * 0.50 + audio_activity * 0.35 + arc_bonus * 0.15
        - dead_air_penalty
        - filler_ratio * 0.22)
        .clamp(0.05, 1.0);

    // 3. ЭМОЦИИ И РЕАКЦИИ (смех/аплодисменты/экшен-всплески + пики текста)
    let avg_cue_score = if cue_count > 0 {
        sum_cue_score / (cue_count as f64)
    } else {
        base_score
    };
    let reaction_bonus = audio_profile
        .map(|p| p.get_reaction_bonus_between(start_sec, end_sec).0)
        .unwrap_or(0.0);
    let excl_boost = ((exclamations as f64) * 0.06).clamp(0.0, 0.18);
    let mut emotion_score = (max_cue_score * 0.48
        + avg_cue_score * 0.24
        + reaction_bonus * 2.2
        + excl_boost)
        .clamp(0.05, 1.0);

    // 4. РАЗВЯЗКА / PAYOFF (сильный финал без обрыва на незакрытом вопросе или продолжении)
    let mut payoff_score = (punch_text * 0.72 + arc_bonus * 0.28).clamp(0.05, 1.0);
    if let Some(e) = last_idx {
        let last_txt = fragments[e].text.trim();
        // Если клип обрывается одиноким вопросом без ответа и без восклицания — штрафуем payoff
        if last_txt.ends_with('?') && !last_txt.contains("?!") && !last_txt.contains("!?") {
            payoff_score -= 0.18;
        }
        if is_weak_clip_ending(fragments, e) || has_incomplete_clause(last_txt) {
            payoff_score -= 0.22;
        }
    }
    payoff_score = payoff_score.clamp(0.05, 1.0);

    // 5. ЗАВЕРШЁННОСТЬ И ПЕРФЕКТНОСТЬ ГРАНИЦ (пауза после конца реплики + пунктуация)
    let mut completeness_score = 0.65_f64;
    if let Some(e) = last_idx {
        let last_txt = fragments[e].text.trim();
        if has_terminal_punctuation(last_txt) {
            completeness_score += 0.20;
        } else {
            completeness_score -= 0.20;
        }
        if e + 1 < fragments.len() {
            let next_gap = (fragments[e + 1].start - fragments[e].end).max(0.0);
            if next_gap >= 0.35 {
                completeness_score += 0.15;
            } else if next_gap < 0.08 {
                completeness_score -= 0.10;
            }
        } else {
            completeness_score += 0.10;
        }
    }
    completeness_score = completeness_score.clamp(0.05, 1.0);

    // 6. СООТВЕТСТВИЕ ЦЕЛЕВОМУ ХРОНОМЕТРАЖУ
    let span = (max_dur - min_dur).max(4.0);
    let dist = (dur - target_dur).abs();
    let length_fit_score = (1.0 - (dist / span) * 0.55).clamp(0.35, 1.0);

    // Итоговый ортогональный скоринг по весовой модели boCut_
    let pre_vision_composite = (hook_score * 0.26
        + retention_score * 0.22
        + emotion_score * 0.18
        + payoff_score * 0.16
        + completeness_score * 0.10
        + length_fit_score * 0.08)
        .clamp(0.05, 1.0);

    // 7. Контекстное взвешивание структурированной оценки Vision AI (по выбранной теме / пресету ИИ)
    let profile = detect_vision_weight_profile(ai_prompt);
    let mut vision_applied = false;
    let mut vision_total_delta = 0.0;
    let mut vision_is_penalized = false;
    let mut vision_assessment_out: Option<VisionAssessment> = None;
    let mut vision_weight_out: Option<VisionWeightResult> = None;
    let mut composite_score = pre_vision_composite;

    if let Some(v) = find_best_vision_assessment(scenes, start_sec, end_sec) {
        let vw = evaluate_vision_assessment(v, profile);
        hook_score = (hook_score + vw.hook_delta).clamp(0.05, 1.0);
        emotion_score = (emotion_score + vw.emotion_delta).clamp(0.05, 1.0);
        composite_score = (pre_vision_composite + vw.total_delta).clamp(0.05, 1.0);
        vision_applied = true;
        vision_total_delta = vw.total_delta;
        vision_is_penalized = vw.penalty_delta < -0.05;
        vision_assessment_out = Some(v.clone());
        vision_weight_out = Some(vw);
    }

    ViralityMetrics {
        hook_score,
        retention_score,
        emotion_score,
        payoff_score,
        completeness_score,
        length_fit_score,
        composite_score,
        vision_applied,
        vision_total_delta,
        vision_is_penalized,
        vision_assessment: vision_assessment_out,
        vision_weight: vision_weight_out,
    }
}

/// Извлекает текст окна `[start, end]` из субтитров
fn window_text(fragments: &[SubtitleFragment], start: f64, end: f64) -> String {
    let mut parts = Vec::new();
    for f in fragments {
        if f.end > start + 0.10 && f.start < end - 0.10 {
            let t = f.text.trim();
            if !t.is_empty() {
                parts.push(t);
            }
        }
    }
    parts.join(" ")
}

/// Доступный тип кандидата в оркестраторе:
/// `(start, end, score, first_phrase, last_phrase, repaired, repair_note)`
pub type CandidateTuple = (f64, f64, f64, String, String, bool, Option<String>);

/// Выполняет многофакторное переранжирование всех кандидатов и итеративный отбор с маржинальной полезностью:
/// - обновляет `cand.2` мягким блендом `(base * 0.60 + virality.composite * 0.40)` (если `enable_virality_rerank = true`);
/// - итеративно отбирает `effective_limit` сцен, штрафуя пересечения слово-триграмм и слишком близких соседей;
/// - при `distribute_evenly = true` на длинных роликах резервирует якоря по временным сегментам с порогом качества.
#[allow(clippy::too_many_arguments)]
pub fn rerank_and_select_clips(
    candidates: Vec<CandidateTuple>,
    fragments: &[SubtitleFragment],
    text_scores: &[f64],
    audio_profile: Option<&AudioEnergyProfile>,
    scenes: &[SceneCandidate],
    ai_prompt: Option<&str>,
    effective_limit: usize,
    effective_threshold: f64,
    target_dur: f64,
    min_dur: f64,
    max_dur: f64,
    video_duration: f64,
    distribute_evenly: bool,
    enable_virality_rerank: bool,
) -> (Vec<CandidateTuple>, ViralitySelectionReport) {
    if candidates.is_empty() || effective_limit == 0 {
        return (Vec::new(), ViralitySelectionReport::default());
    }

    let active_profile = detect_vision_weight_profile(ai_prompt);
    let mut report = ViralitySelectionReport {
        vision_profile_label: active_profile.label().to_string(),
        ..ViralitySelectionReport::default()
    };

    struct EnrichedCandidate {
        tuple: CandidateTuple,
        trigrams: HashSet<String>,
        metrics: ViralityMetrics,
        pre_score: f64,
    }

    let mut pool: Vec<EnrichedCandidate> = candidates
        .into_iter()
        .map(|mut item| {
            let pre_score = item.2;
            let metrics = score_clip_virality(
                item.0,
                item.1,
                pre_score,
                fragments,
                text_scores,
                audio_profile,
                scenes,
                ai_prompt,
                target_dur,
                min_dur,
                max_dur,
            );
            if enable_virality_rerank {
                // Мягкий сбалансированный бленд: сохраняем семантическую/AI-приоритетность и фокус темы,
                // поднимая ролики с сильным хуком, темпом, визуальной оценкой и завершённой развязкой.
                let blended = (pre_score * 0.60 + metrics.composite_score * 0.40).clamp(0.05, 1.0);
                item.2 = blended;
            } else if metrics.vision_applied {
                // Даже при выключенном переранжировании виральности учитываем явный сигнал Vision AI
                item.2 = (pre_score + metrics.vision_total_delta).clamp(0.05, 1.0);
            }
            let dlg = window_text(fragments, item.0, item.1);
            let fallback_dlg = if dlg.is_empty() {
                format!("{} {}", item.3, item.4)
            } else {
                dlg
            };
            let trigrams = extract_word_trigrams(&fallback_dlg);
            EnrichedCandidate {
                tuple: item,
                trigrams,
                metrics,
                pre_score,
            }
        })
        .collect();

    if !pool.is_empty() {
        let n = pool.len() as f64;
        report.avg_composite = pool.iter().map(|c| c.metrics.composite_score).sum::<f64>() / n;
        report.avg_hook = pool.iter().map(|c| c.metrics.hook_score).sum::<f64>() / n;
        report.avg_retention = pool.iter().map(|c| c.metrics.retention_score).sum::<f64>() / n;
        for c in &pool {
            if c.metrics.vision_applied {
                report.vision_adjusted_count += 1;
                if c.metrics.vision_is_penalized {
                    report.vision_penalized_count += 1;
                }
            }
        }
    }

    pool.sort_by(|a, b| {
        b.tuple
            .2
            .partial_cmp(&a.tuple.2)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let max_score = pool.first().map(|c| c.tuple.2).unwrap_or(0.5);
    let adaptive_floor = if max_score > 0.05 && effective_threshold > max_score {
        (max_score * 0.85).max(0.12)
    } else {
        effective_threshold
    };

    let mut selected_indices: Vec<usize> = Vec::with_capacity(effective_limit);

    // Проверка на физическое перекрытие (> 3.5 сек) с уже выбранными клипами
    let overlaps_any = |idx: usize, picked: &[usize], items: &[EnrichedCandidate]| -> bool {
        let a = &items[idx].tuple;
        picked.iter().any(|&p_idx| {
            let b = &items[p_idx].tuple;
            let os = a.0.max(b.0);
            let oe = a.1.min(b.1);
            (oe > os && (oe - os) > 3.5) || (a.0 - b.0).abs() < 2.0
        })
    };

    // Маржинальный штраф кандидата относительно уже выбранного набора (триграммы + временная близость)
    let compute_marginal_penalty = |idx: usize,
                                    picked: &[usize],
                                    items: &[EnrichedCandidate]|
     -> (f64, bool, bool) {
        let cand = &items[idx];
        let mut penalty = 0.0_f64;
        let mut hit_trigram = false;
        let mut hit_prox = false;

        for &p_idx in picked {
            let sel = &items[p_idx];

            // 1. Штраф за общие триграммы (словесные клише, повторы одной и той же мысли)
            if !cand.trigrams.is_empty() && !sel.trigrams.is_empty() {
                let common = cand.trigrams.intersection(&sel.trigrams).count();
                if common >= 2 {
                    let denom = cand.trigrams.len().min(sel.trigrams.len()).max(1) as f64;
                    let overlap_ratio = (common as f64) / denom;
                    if overlap_ratio > 0.16 {
                        hit_trigram = true;
                        penalty = penalty.max((0.18 + overlap_ratio * 0.45).min(0.45));
                    }
                }
            }

            // 2. Пропорциональный штраф за скученность на одном отрезке таймлайна (< 18 сек между клипами)
            let gap = if cand.tuple.0 >= sel.tuple.1 {
                cand.tuple.0 - sel.tuple.1
            } else if sel.tuple.0 >= cand.tuple.1 {
                sel.tuple.0 - cand.tuple.1
            } else {
                0.0
            };
            if gap < 18.0 {
                hit_prox = true;
                let prox_pen = ((18.0 - gap) / 18.0) * 0.16;
                penalty += prox_pen;
            }
        }
        (penalty.min(0.55), hit_trigram, hit_prox)
    };

    // Шаг 1: Резервируем слоты под качественно доработанные клипы 2-го круга ИИ (до 1/3 лимита, макс. 2)
    let repaired_indices: Vec<usize> = pool
        .iter()
        .enumerate()
        .filter(|(_, c)| c.tuple.5 && c.tuple.2 >= (adaptive_floor * 0.85).max(0.12))
        .map(|(i, _)| i)
        .collect();
    let max_repaired_slots = if !repaired_indices.is_empty() && effective_limit >= 2 {
        (effective_limit / 3).max(1).min(2).min(repaired_indices.len())
    } else {
        0
    };
    for &idx in repaired_indices.iter().take(max_repaired_slots) {
        if !overlaps_any(idx, &selected_indices, &pool) {
            selected_indices.push(idx);
        }
    }

    // Шаг 2: При включённом равномерном распределении на длинных видео (>= 180с) — якоря по бакетам таймлайна
    if distribute_evenly && video_duration >= 180.0 && effective_limit >= 2 {
        let buckets = effective_limit.clamp(2, 12);
        let bucket_len = (video_duration / (buckets as f64)).max(1.0);
        let bucket_floor = (max_score * 0.52).max(0.12);

        for b in 0..buckets {
            if selected_indices.len() >= effective_limit {
                break;
            }
            let b_start = (b as f64) * bucket_len;
            let b_end = b_start + bucket_len;

            let best_in_bucket = pool
                .iter()
                .enumerate()
                .filter(|(idx, c)| {
                    !selected_indices.contains(idx)
                        && !overlaps_any(*idx, &selected_indices, &pool)
                        && c.tuple.0 >= b_start
                        && c.tuple.0 < b_end
                        && c.tuple.2 >= bucket_floor
                })
                .map(|(idx, c)| {
                    let (pen, _, _) = compute_marginal_penalty(idx, &selected_indices, &pool);
                    (idx, c.tuple.2 - pen)
                })
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

            if let Some((best_idx, _)) = best_in_bucket {
                selected_indices.push(best_idx);
            }
        }
    }

    // Шаг 3: Итеративный жадный выбор по максимальной маржинальной полезности среди всех квалифицированных
    while selected_indices.len() < effective_limit {
        let mut best_cand: Option<(usize, f64, bool, bool)> = None;
        for (idx, c) in pool.iter().enumerate() {
            if selected_indices.contains(&idx)
                || overlaps_any(idx, &selected_indices, &pool)
                || c.tuple.2 < adaptive_floor
            {
                continue;
            }
            let (pen, hit_t, hit_p) = compute_marginal_penalty(idx, &selected_indices, &pool);
            let marginal = c.tuple.2 - pen;
            match best_cand {
                None => best_cand = Some((idx, marginal, hit_t, hit_p)),
                Some((_, cur_best, _, _)) if marginal > cur_best => {
                    best_cand = Some((idx, marginal, hit_t, hit_p));
                }
                _ => {}
            }
        }
        if let Some((chosen_idx, _, hit_t, hit_p)) = best_cand {
            if hit_t {
                report.trigram_penalized += 1;
            }
            if hit_p {
                report.proximity_penalized += 1;
            }
            selected_indices.push(chosen_idx);
        } else {
            break;
        }
    }

    // Шаг 4: Адаптивная довыборка, если строгий порог оставил слишком мало сцен
    let min_desired = (effective_limit / 2).max(2).min(effective_limit).min(pool.len());
    if selected_indices.len() < min_desired {
        let relaxed_floor = (adaptive_floor * 0.72).max(0.10);
        while selected_indices.len() < effective_limit {
            let mut best_cand: Option<(usize, f64)> = None;
            for (idx, c) in pool.iter().enumerate() {
                if selected_indices.contains(&idx)
                    || overlaps_any(idx, &selected_indices, &pool)
                    || c.tuple.2 < relaxed_floor
                {
                    continue;
                }
                let (pen, _, _) = compute_marginal_penalty(idx, &selected_indices, &pool);
                let marginal = c.tuple.2 - pen;
                if best_cand.map(|b| marginal > b.1).unwrap_or(true) {
                    best_cand = Some((idx, marginal));
                }
            }
            if let Some((chosen_idx, _)) = best_cand {
                selected_indices.push(chosen_idx);
            } else {
                break;
            }
        }
    }

    // Шаг 5: Гарантированный минимум — никогда не возвращаем пустой список, если кандидаты есть
    if selected_indices.is_empty() && !pool.is_empty() {
        for idx in 0..pool.len().min(4.min(effective_limit)) {
            if !overlaps_any(idx, &selected_indices, &pool) {
                selected_indices.push(idx);
            }
        }
    }

    let fmt_tc = |sec: f64| -> String {
        let total = sec.max(0.0).round() as u64;
        format!("{:02}:{:02}", total / 60, total % 60)
    };
    let mut selected_sorted = selected_indices.clone();
    selected_sorted.sort_by(|&a, &b| {
        pool[a]
            .tuple
            .0
            .partial_cmp(&pool[b].tuple.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for idx in &selected_sorted {
        let c = &pool[*idx];
        if let (Some(ref v), Some(ref vw)) = (&c.metrics.vision_assessment, &c.metrics.vision_weight) {
            let line = format_vision_assessment_log(v, vw, c.pre_score, c.tuple.2);
            report.vision_log_entries.push(format!(
                "[{}–{}] {}",
                fmt_tc(c.tuple.0),
                fmt_tc(c.tuple.1),
                line
            ));
        }
    }

    let result: Vec<CandidateTuple> = selected_sorted
        .into_iter()
        .map(|i| pool[i].tuple.clone())
        .collect();
    (result, report)
}
