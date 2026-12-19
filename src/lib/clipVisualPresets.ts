// src/lib/clipVisualPresets.ts
import type { ClipVisualConfig, SubtitleStyle } from './ipc';

export interface ClipVisualPreset {
  id: string;
  name: string;
  shortLabel: string;
  description: string;
  visual: ClipVisualConfig;
  subtitle: SubtitleStyle;
}

export const DEFAULT_SUBTITLE_STYLE: SubtitleStyle = {
  font_name: 'Arial',
  font_size: 20,
  color: '#FFFFFF',
  placement: 'bottom',
  style_mode: 'outline',
  accent_color: '#FFE24A',
  outline_color: '#0A0A0E',
  outline_width: 2.5,
  bg_box_color: '#0F172A',
  bg_box_opacity: 0.72,
  y_percent: 78,
  uppercase: false,
  pop_animation: true
};

export const DEFAULT_VISUAL_CONFIG: ClipVisualConfig = {
  preset_id: 'standard',
  framing_mode: 'smart_crop',
  blur_strength: 18,
  blur_dim: 0.18,
  accent_zoom: false,
  accent_zoom_strength: 1.06,
  color_contrast: 1.0,
  color_saturation: 1.0,
  color_brightness: 0.0,
  vignette: false,
  normalize_audio: true
};

export const CLIP_VISUAL_PRESETS: ClipVisualPreset[] = [
  {
    id: 'standard',
    name: 'Стандарт (Чистый)',
    shortLabel: 'Стандарт',
    description: 'Классический смарт-кроп по лицам 9:16, чёткие субтитры с обводкой и ровная громкость.',
    visual: {
      ...DEFAULT_VISUAL_CONFIG,
      preset_id: 'standard'
    },
    subtitle: {
      ...DEFAULT_SUBTITLE_STYLE
    }
  },
  {
    id: 'viral_karaoke',
    name: 'Виральный Shorts (Караоке)',
    shortLabel: 'Караоке Shorts',
    description: 'Подсветка активного слова, поп-ин появление, плавный акцент-зум и сочная цветопередача.',
    visual: {
      preset_id: 'viral_karaoke',
      framing_mode: 'smart_crop',
      blur_strength: 18,
      blur_dim: 0.18,
      accent_zoom: true,
      accent_zoom_strength: 1.06,
      color_contrast: 1.07,
      color_saturation: 1.12,
      color_brightness: 0.01,
      vignette: false,
      normalize_audio: true
    },
    subtitle: {
      font_name: 'Arial',
      font_size: 22,
      color: '#FFFFFF',
      placement: 'bottom',
      style_mode: 'karaoke_word',
      accent_color: '#FFE24A',
      outline_color: '#0A0A0E',
      outline_width: 3.0,
      bg_box_color: '#0F172A',
      bg_box_opacity: 0.72,
      y_percent: 76,
      uppercase: true,
      pop_animation: true
    }
  },
  {
    id: 'blur_backdrop',
    name: 'Полный кадр + Размытие 9:16',
    shortLabel: 'Размытый задник',
    description: 'Без боковой обрезки: весь исходный кадр в центре на мягком размытом фоне и подложке под текст.',
    visual: {
      preset_id: 'blur_backdrop',
      framing_mode: 'blur_backdrop',
      blur_strength: 22,
      blur_dim: 0.22,
      accent_zoom: false,
      accent_zoom_strength: 1.04,
      color_contrast: 1.03,
      color_saturation: 1.05,
      color_brightness: 0.0,
      vignette: true,
      normalize_audio: true
    },
    subtitle: {
      font_name: 'Arial',
      font_size: 20,
      color: '#F8FAFC',
      placement: 'bottom',
      style_mode: 'box',
      accent_color: '#38BDF8',
      outline_color: '#0A0A0E',
      outline_width: 2.0,
      bg_box_color: '#090D16',
      bg_box_opacity: 0.78,
      y_percent: 80,
      uppercase: false,
      pop_animation: true
    }
  },
  {
    id: 'cinema_grade',
    name: 'Кино-динамика',
    shortLabel: 'Кино-динамика',
    description: 'Широкий 4:5 гибрид на размытом фоне, глубокий контраст, мягкая виньетка и аккуратные титры.',
    visual: {
      preset_id: 'cinema_grade',
      framing_mode: 'hybrid_blur',
      blur_strength: 20,
      blur_dim: 0.28,
      accent_zoom: true,
      accent_zoom_strength: 1.04,
      color_contrast: 1.11,
      color_saturation: 0.96,
      color_brightness: -0.01,
      vignette: true,
      normalize_audio: true
    },
    subtitle: {
      font_name: 'Georgia',
      font_size: 19,
      color: '#F8FAFC',
      placement: 'bottom',
      style_mode: 'karaoke_word',
      accent_color: '#3DC8FF',
      outline_color: '#090D16',
      outline_width: 2.4,
      bg_box_color: '#0F172A',
      bg_box_opacity: 0.68,
      y_percent: 78,
      uppercase: false,
      pop_animation: true
    }
  },
  {
    id: 'anime_action',
    name: 'Аниме-экшен 9:16',
    shortLabel: 'Аниме-экшен',
    description: 'Сохраняет весь кадр боя и эффектов, повышает сочность красок, добавляет зум и яркое караоке.',
    visual: {
      preset_id: 'anime_action',
      framing_mode: 'blur_backdrop',
      blur_strength: 16,
      blur_dim: 0.16,
      accent_zoom: true,
      accent_zoom_strength: 1.07,
      color_contrast: 1.09,
      color_saturation: 1.22,
      color_brightness: 0.01,
      vignette: true,
      normalize_audio: true
    },
    subtitle: {
      font_name: 'Impact',
      font_size: 22,
      color: '#FFF8F8',
      placement: 'bottom',
      style_mode: 'karaoke_word',
      accent_color: '#FF5C8A',
      outline_color: '#100814',
      outline_width: 3.2,
      bg_box_color: '#100814',
      bg_box_opacity: 0.72,
      y_percent: 77,
      uppercase: true,
      pop_animation: true
    }
  }
];

export const SUBTITLE_COLOR_PALETTES = [
  { id: 'classic_gold', label: 'Классика', color: '#FFFFFF', accent: '#FFE24A', outline: '#0A0A0E' },
  { id: 'sky_cyan', label: 'Небо', color: '#F8FAFC', accent: '#3DC8FF', outline: '#0B1324' },
  { id: 'mint_pop', label: 'Мята', color: '#FFFFFF', accent: '#6BFF8C', outline: '#091410' },
  { id: 'coral_anime', label: 'Коралл', color: '#FFF7F7', accent: '#FF5C8A', outline: '#140812' }
];

export const SUBTITLE_FONT_OPTIONS = [
  'Arial',
  'Impact',
  'Verdana',
  'Trebuchet MS',
  'Georgia',
  'Tahoma'
];

export function resolveClipPreset(presetId: string | undefined): ClipVisualPreset {
  return CLIP_VISUAL_PRESETS.find(p => p.id === presetId) || CLIP_VISUAL_PRESETS[0];
}
