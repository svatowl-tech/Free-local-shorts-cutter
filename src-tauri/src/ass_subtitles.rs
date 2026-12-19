// src-tauri/src/ass_subtitles.rs
//! Генерация нативных ASS-субтитров (с караоке-подсветкой активного слова, плашкой, обводкой и поп-ин анимацией)
//! и профили визуального оформления клипов (`ClipVisualConfig`).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use serde::{Deserialize, Serialize};
use crate::text_analyzer::SubtitleFragment;

fn default_style_mode() -> String {
    "outline".to_string()
}
fn default_accent_color() -> String {
    "#FFE24A".to_string()
}
fn default_outline_color() -> String {
    "#0A0A0E".to_string()
}
fn default_outline_width() -> f64 {
    2.5
}
fn default_bg_box_color() -> String {
    "#0F172A".to_string()
}
fn default_bg_box_opacity() -> f64 {
    0.72
}
fn default_y_percent() -> f64 {
    78.0
}
fn default_true() -> bool {
    true
}

/// Расширенная конфигурация стиля субтитров (полностью обратно совместима со старыми профилями)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleStyle {
    pub font_name: String,
    pub font_size: i32,
    pub color: String,
    pub placement: String,
    #[serde(default = "default_style_mode")]
    pub style_mode: String, // "outline" | "karaoke_word" | "box" | "minimal"
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    #[serde(default = "default_outline_color")]
    pub outline_color: String,
    #[serde(default = "default_outline_width")]
    pub outline_width: f64,
    #[serde(default = "default_bg_box_color")]
    pub bg_box_color: String,
    #[serde(default = "default_bg_box_opacity")]
    pub bg_box_opacity: f64,
    #[serde(default = "default_y_percent")]
    pub y_percent: f64,
    #[serde(default)]
    pub uppercase: bool,
    #[serde(default = "default_true")]
    pub pop_animation: bool,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font_name: "Arial".to_string(),
            font_size: 20,
            color: "#FFFFFF".to_string(),
            placement: "bottom".to_string(),
            style_mode: "outline".to_string(),
            accent_color: "#FFE24A".to_string(),
            outline_color: "#0A0A0E".to_string(),
            outline_width: 2.5,
            bg_box_color: "#0F172A".to_string(),
            bg_box_opacity: 0.72,
            y_percent: 78.0,
            uppercase: false,
            pop_animation: true,
        }
    }
}

fn default_preset_id() -> String {
    "standard".to_string()
}
fn default_framing_mode() -> String {
    "smart_crop".to_string()
}
fn default_blur_strength() -> f64 {
    18.0
}
fn default_blur_dim() -> f64 {
    0.18
}
fn default_accent_zoom_strength() -> f64 {
    1.06
}
fn default_one() -> f64 {
    1.0
}

/// Настраиваемая конфигурация визуальной и аудио-обработки итоговых клипов
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipVisualConfig {
    #[serde(default = "default_preset_id")]
    pub preset_id: String,
    #[serde(default = "default_framing_mode")]
    pub framing_mode: String, // "smart_crop" | "blur_backdrop" | "hybrid_blur"
    #[serde(default = "default_blur_strength")]
    pub blur_strength: f64,
    #[serde(default = "default_blur_dim")]
    pub blur_dim: f64,
    #[serde(default)]
    pub accent_zoom: bool,
    #[serde(default = "default_accent_zoom_strength")]
    pub accent_zoom_strength: f64,
    #[serde(default = "default_one")]
    pub color_contrast: f64,
    #[serde(default = "default_one")]
    pub color_saturation: f64,
    #[serde(default)]
    pub color_brightness: f64,
    #[serde(default)]
    pub vignette: bool,
    #[serde(default = "default_true")]
    pub normalize_audio: bool,
}

impl Default for ClipVisualConfig {
    fn default() -> Self {
        Self {
            preset_id: "standard".to_string(),
            framing_mode: "smart_crop".to_string(),
            blur_strength: 18.0,
            blur_dim: 0.18,
            accent_zoom: false,
            accent_zoom_strength: 1.06,
            color_contrast: 1.0,
            color_saturation: 1.0,
            color_brightness: 0.0,
            vignette: false,
            normalize_audio: true,
        }
    }
}

/// Конвертирует HTML-цвет `#RRGGBB` в формат ASS `&HAABBGGRR`
pub fn to_ass_color_with_alpha(color: &str, alpha_0_to_1: f64) -> String {
    let trimmed = color.trim();
    if trimmed.starts_with("&H") || trimmed.starts_with("&h") {
        return trimmed.to_string();
    }
    let alpha_byte = ((1.0 - alpha_0_to_1.clamp(0.0, 1.0)) * 255.0).round() as u8;
    let hex = trimmed.trim_start_matches('#');
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let r = &hex[0..2];
        let g = &hex[2..4];
        let b = &hex[4..6];
        return format!(
            "&H{:02X}{}{}{}",
            alpha_byte,
            b.to_uppercase(),
            g.to_uppercase(),
            r.to_uppercase()
        );
    }
    format!("&H{:02X}FFFFFF", alpha_byte)
}

/// Конвертирует HTML-цвет `#RRGGBB` в непрозрачный ASS `&H00BBGGRR`
pub fn to_ass_color(color: &str) -> String {
    to_ass_color_with_alpha(color, 1.0)
}

/// Форматирует секунды в таймкод ASS `H:MM:SS.cc`
fn format_ass_timestamp(sec: f64) -> String {
    let total_cs = (sec.max(0.0) * 100.0).round() as u64;
    let cs = total_cs % 100;
    let total_s = total_cs / 100;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    format!("{}:{:02}:{:02}.{:02}", h, m, s, cs)
}

/// Экранирует спецсимволы ASS внутри реплики и заменяет переносы строк на `\N`
fn escape_ass_text(raw: &str) -> String {
    raw.replace('{', "(")
        .replace('}', ")")
        .replace('\r', "")
        .replace('\n', "\\N")
}

/// Разбивает длинную реплику на компактные 1–2-строчные читаемые блоки (до ~6 слов в блоке),
/// пропорционально распределяя длительность между ними
fn split_cue_for_readable_blocks(
    cue: &SubtitleFragment,
    max_words_per_block: usize,
    max_chars_per_line: usize,
) -> Vec<SubtitleFragment> {
    let words: Vec<&str> = cue.text.split_whitespace().collect();
    if words.len() <= max_words_per_block && cue.text.chars().count() <= max_chars_per_line * 2 {
        return vec![cue.clone()];
    }

    let mut chunks: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut cur_chars = 0usize;

    for w in words {
        let w_len = w.chars().count();
        let next_chars = if cur.is_empty() { w_len } else { cur_chars + 1 + w_len };
        if !cur.is_empty() && (cur.len() >= max_words_per_block || next_chars > max_chars_per_line * 2) {
            chunks.push(cur);
            cur = vec![w];
            cur_chars = w_len;
        } else {
            cur.push(w);
            cur_chars = next_chars;
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }

    let total_chars: usize = chunks
        .iter()
        .map(|c| c.iter().map(|w| w.chars().count()).sum::<usize>().max(1))
        .sum::<usize>()
        .max(1);
    let total_dur = (cue.end - cue.start).max(0.25);

    let mut out = Vec::with_capacity(chunks.len());
    let mut cursor = cue.start;
    for (idx, chunk) in chunks.iter().enumerate() {
        let chunk_chars = chunk.iter().map(|w| w.chars().count()).sum::<usize>().max(1);
        let seg_dur = if idx + 1 == chunks.len() {
            (cue.end - cursor).max(0.22)
        } else {
            (total_dur * (chunk_chars as f64 / total_chars as f64)).max(0.22)
        };
        let seg_end = (cursor + seg_dur).min(cue.end);
        // Переносим внутри блока на 2 строки, если ширина превышает max_chars_per_line
        let line_text = wrap_two_lines(chunk, max_chars_per_line);
        out.push(SubtitleFragment {
            start: cursor,
            end: seg_end.max(cursor + 0.22),
            text: line_text,
        });
        cursor = seg_end;
    }
    out
}

/// Мягкий перенос блока на максимум 2 сбалансированные строки (разделитель `\n`)
fn wrap_two_lines(words: &[&str], max_chars_per_line: usize) -> String {
    let joined = words.join(" ");
    if joined.chars().count() <= max_chars_per_line || words.len() <= 1 {
        return joined;
    }
    let total_len = joined.chars().count();
    let target_mid = total_len / 2;
    let mut best_split = words.len() / 2;
    let mut best_diff = usize::MAX;
    let mut running = 0usize;
    for i in 1..words.len() {
        running += words[i - 1].chars().count() + usize::from(i > 1);
        let diff = running.abs_diff(target_mid);
        if diff < best_diff {
            best_diff = diff;
            best_split = i;
        }
    }
    format!(
        "{}\n{}",
        words[..best_split].join(" "),
        words[best_split..].join(" ")
    )
}

/// Формирует строку реплики с пословными тегами караоке `{\k<cs>}` и опциональной поп-ин анимацией
fn format_ass_dialogue_body(text: &str, dur_sec: f64, is_karaoke: bool, pop_animation: bool) -> String {
    let pop_prefix = if pop_animation {
        "{\\fscx106\\fscy106\\t(0,150,\\fscx100\\fscy100)\\fad(65,95)}"
    } else {
        "{\\fad(60,90)}"
    };

    if !is_karaoke {
        return format!("{}{}", pop_prefix, escape_ass_text(text));
    }

    let total_cs = ((dur_sec.max(0.22) * 100.0).round() as i64).max(15);
    let lines: Vec<&str> = text.split('\n').collect();
    let all_words: Vec<&str> = text.split_whitespace().collect();
    if all_words.is_empty() {
        return format!("{}{}", pop_prefix, escape_ass_text(text));
    }

    let total_weight: usize = all_words
        .iter()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).count().max(2))
        .sum::<usize>()
        .max(1);

    let mut word_durations: Vec<i64> = Vec::with_capacity(all_words.len());
    let mut allocated = 0i64;
    for (idx, w) in all_words.iter().enumerate() {
        if idx + 1 == all_words.len() {
            word_durations.push((total_cs - allocated).max(8));
        } else {
            let weight = w.chars().filter(|c| c.is_alphanumeric()).count().max(2);
            let cs = ((total_cs as f64) * (weight as f64 / total_weight as f64))
                .round()
                .max(8.0) as i64;
            let clamped = cs.min((total_cs - allocated - ((all_words.len() - idx - 1) as i64 * 6)).max(8));
            word_durations.push(clamped);
            allocated += clamped;
        }
    }

    let mut out = String::from(pop_prefix);
    let mut w_cursor = 0usize;
    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 {
            out.push_str("\\N");
        }
        let line_words: Vec<&str> = line.split_whitespace().collect();
        for (lw_idx, word) in line_words.iter().enumerate() {
            let cs = word_durations.get(w_cursor).copied().unwrap_or(20);
            w_cursor += 1;
            let escaped_w = escape_ass_text(word);
            if lw_idx + 1 < line_words.len() {
                out.push_str(&format!("{{\\k{}}}{} ", cs, escaped_w));
            } else {
                out.push_str(&format!("{{\\k{}}}{}", cs, escaped_w));
            }
        }
    }
    out
}

/// Извлекает и сдвигает субтитры клипа `[start_sec, start_sec + duration_sec]` и записывает:
/// - либо нативный `.ass` (при караоке/плашке/поп-анимации или вертикальном расширенном стиле) -> `(PathBuf, true)`
/// - либо компактный `.srt` -> `(PathBuf, false)`
pub async fn create_clip_subtitle_file(
    full_srt_path: &Path,
    start_sec: f64,
    duration_sec: f64,
    is_vertical: bool,
    style: Option<&SubtitleStyle>,
) -> Option<(PathBuf, bool)> {
    let content = tokio::fs::read_to_string(full_srt_path).await.ok()?;
    let all_fragments = crate::text_analyzer::parse_srt(&content);
    let end_sec = start_sec + duration_sec;

    let mut selected: Vec<SubtitleFragment> = Vec::new();
    for frag in all_fragments {
        if frag.end <= start_sec + 0.08 || frag.start >= end_sec - 0.08 {
            continue;
        }
        if crate::whisper::is_whisper_hallucination(&frag.text) {
            continue;
        }

        let mut rel_start = (frag.start - start_sec).max(0.0);
        let mut rel_end = (frag.end - start_sec).min(duration_sec);
        let cue_dur = rel_end - rel_start;
        if cue_dur < 0.20 {
            continue;
        }

        let char_count = frag.text.chars().filter(|c| !c.is_whitespace()).count().max(1);
        let word_count = frag.text.split_whitespace().count().max(1);
        let natural_dur = (0.28 + (char_count as f64) / 11.5)
            .max((word_count as f64) * 0.40)
            .clamp(0.65, 5.20);

        if cue_dur > natural_dur * 1.25 + 0.25 {
            rel_end = (rel_start + natural_dur).min(duration_sec);
        }

        if let Some(prev) = selected.last_mut() {
            if rel_start < prev.end + 0.05 {
                if prev.end - prev.start > 0.60 {
                    prev.end = (rel_start - 0.05).max(prev.start + 0.40);
                }
                rel_start = rel_start.max(prev.end + 0.05);
            }
        }

        if rel_end - rel_start >= 0.22 {
            let (_, clean_cue_text) = crate::subtitles_parser::extract_srt_character_prefix(&frag.text);
            let final_text = clean_cue_text.trim().to_string();
            if !final_text.is_empty() {
                selected.push(SubtitleFragment {
                    start: rel_start,
                    end: rel_end,
                    text: final_text,
                });
            }
        }
    }

    if selected.is_empty() {
        return None;
    }

    let resolved_style = style.cloned().unwrap_or_default();
    let use_ass = resolved_style.style_mode != "srt_legacy";

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    if !use_ass {
        let mut clip_cues = String::new();
        for (idx, cue) in selected.iter().enumerate() {
            let txt = if resolved_style.uppercase {
                cue.text.to_uppercase()
            } else {
                cue.text.clone()
            };
            clip_cues.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                idx + 1,
                crate::whisper::format_srt_timestamp(cue.start),
                crate::whisper::format_srt_timestamp(cue.end),
                txt
            ));
        }
        let temp_srt = std::env::temp_dir().join(format!("vc_clip_sub_{}_{}.srt", std::process::id(), ts));
        tokio::fs::write(&temp_srt, clip_cues).await.ok()?;
        return Some((temp_srt, false));
    }

    // Генерация чистого .ass в целевом разрешении
    let (play_w, play_h) = if is_vertical { (1080, 1920) } else { (1920, 1080) };
    let font = if resolved_style.font_name.trim().is_empty()
        || resolved_style.font_name.eq_ignore_ascii_case("Inter")
    {
        "Arial".to_string()
    } else {
        resolved_style.font_name.trim().to_string()
    };

    // Масштабируем font_size из веб-диапазона (14..32) под 1080x1920 / 1920x1080 PlayRes
    let raw_sz = resolved_style.font_size.clamp(12, 36) as f64;
    let ass_font_size = if is_vertical {
        (raw_sz * 3.4).round().clamp(44.0, 112.0) as i32
    } else {
        (raw_sz * 2.5).round().clamp(34.0, 88.0) as i32
    };

    let is_karaoke = resolved_style.style_mode == "karaoke_word";
    let is_box = resolved_style.style_mode == "box";
    let is_minimal = resolved_style.style_mode == "minimal";

    // В ASS караоке: PrimaryColour = цвет подсветки активного слова, SecondaryColour = основной цвет до подсветки!
    let base_col = to_ass_color(&resolved_style.color);
    let accent_col = to_ass_color(&resolved_style.accent_color);
    let (primary_ass, secondary_ass) = if is_karaoke {
        (accent_col, base_col)
    } else {
        (base_col.clone(), base_col)
    };

    let (border_style, outline_ass, back_ass, outline_px, shadow_px) = if is_box {
        let box_col = to_ass_color_with_alpha(&resolved_style.bg_box_color, resolved_style.bg_box_opacity);
        (3, box_col.clone(), box_col, 14.0, 0.0)
    } else if is_minimal {
        (
            1,
            to_ass_color(&resolved_style.outline_color),
            "&H80000000".to_string(),
            resolved_style.outline_width.clamp(1.0, 3.0),
            1.5,
        )
    } else {
        (
            1,
            to_ass_color(&resolved_style.outline_color),
            "&H96000000".to_string(),
            resolved_style.outline_width.clamp(1.5, 6.0) * 1.4,
            2.2,
        )
    };

    // Позиционирование по y_percent (или fallback по placement)
    let y_pct = if (resolved_style.y_percent - 78.0).abs() < 0.5 && resolved_style.placement != "bottom" {
        match resolved_style.placement.as_str() {
            "top" => 16.0,
            "middle" | "center" => 50.0,
            _ => 78.0,
        }
    } else {
        resolved_style.y_percent.clamp(10.0, 90.0)
    };

    let (alignment, margin_v) = if y_pct < 38.0 {
        (8, ((y_pct / 100.0) * (play_h as f64)).round() as i32)
    } else if y_pct <= 56.0 {
        (5, 0)
    } else {
        (2, (((100.0 - y_pct) / 100.0) * (play_h as f64)).round() as i32)
    };

    let margin_lr = if is_vertical { 72 } else { 140 };
    let max_words = if is_vertical { 6 } else { 10 };
    let max_chars_line = if is_vertical { 22 } else { 38 };

    let mut ass = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {}\nPlayResY: {}\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,{},{},{},{},{},{},-1,0,0,0,100,100,0,0,{},{:.1},{:.1},{},{},{},{},1\n\n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        play_w,
        play_h,
        font,
        ass_font_size,
        primary_ass,
        secondary_ass,
        outline_ass,
        back_ass,
        border_style,
        outline_px,
        shadow_px,
        alignment,
        margin_lr,
        margin_lr,
        margin_v.max(24),
    );

    let mut split_cues: Vec<SubtitleFragment> = Vec::with_capacity(selected.len() * 2);
    for cue in &selected {
        let mut blocks = split_cue_for_readable_blocks(cue, max_words, max_chars_line);
        split_cues.append(&mut blocks);
    }

    for (idx, cue) in split_cues.iter().enumerate() {
        let mut end_t = cue.end;
        if idx + 1 < split_cues.len() && end_t > split_cues[idx + 1].start - 0.02 {
            end_t = (split_cues[idx + 1].start - 0.02).max(cue.start + 0.18);
        }
        let mut txt = cue.text.clone();
        if resolved_style.uppercase {
            txt = txt.to_uppercase();
        }
        let body = format_ass_dialogue_body(
            &txt,
            end_t - cue.start,
            is_karaoke,
            resolved_style.pop_animation,
        );
        ass.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            format_ass_timestamp(cue.start),
            format_ass_timestamp(end_t),
            body
        ));
    }

    let temp_ass = std::env::temp_dir().join(format!("vc_clip_sub_{}_{}.ass", std::process::id(), ts));
    tokio::fs::write(&temp_ass, ass).await.ok()?;
    Some((temp_ass, true))
}

/// Экранирует путь для FFmpeg-фильтра `subtitles=` / `ass=`
pub fn escape_ffmpeg_sub_path(sub_file: &Path) -> String {
    sub_file
        .to_string_lossy()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// Строит фильтр FFmpeg для `.ass` (нативный стиль + караоке) или `.srt` (fallback)
pub fn format_subtitles_filter_for_file(
    sub_file: &Path,
    is_ass: bool,
    custom_style: Option<&SubtitleStyle>,
) -> String {
    let escaped = escape_ffmpeg_sub_path(sub_file);
    if is_ass {
        return format!("ass='{}'", escaped);
    }

    if let Some(style) = custom_style {
        let font = if style.font_name.is_empty() || style.font_name.eq_ignore_ascii_case("Inter") {
            "Arial".to_string()
        } else {
            style.font_name.clone()
        };
        let font_size = if style.font_size <= 0 { 20 } else { style.font_size.min(28) };
        let primary_color = to_ass_color(&style.color);
        let alignment = match style.placement.as_str() {
            "top" => 8,
            "middle" | "center" => 5,
            _ => 2,
        };
        format!(
            "subtitles='{}':force_style='FontName={},FontSize={},PrimaryColour={},OutlineColour=&H00000000,BorderStyle=1,Outline=2,Shadow=1,Bold=1,Alignment={},MarginV=38'",
            escaped, font, font_size, primary_color, alignment
        )
    } else {
        format!(
            "subtitles='{}':force_style='FontName=Arial,FontSize=20,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,BorderStyle=1,Outline=2,Shadow=1,Bold=1,Alignment=2,MarginV=38'",
            escaped
        )
    }
}
