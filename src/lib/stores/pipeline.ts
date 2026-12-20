// src/lib/stores/pipeline.ts
import { writable, get } from 'svelte/store';
import { 
  startPipeline, 
  renderClipsFromFragments,
  onFfmpegProgress, 
  onWhisperProgress, 
  onAnalyzerProgress, 
  onPipelineProgress,
  onRenderProgress,
  onSuggestedFragments,
  onPipelineLog,
  onSmmMetadataGenerated,
  getProjectSmmMetadata,
  buildDemoSmmItem,
  cancelPipeline as ipcCancelPipeline,
  openFolder as ipcOpenFolder,
  getOpenAiProfiles,
  loadBumperConfig,
  type PipelineLogPayload,
  type PipelineConfig,
  type CustomSubtitlesParseResult,
  type SmmClipMetadata
} from '../ipc';
import { fragmentsStore, type Fragment } from './fragments';
import {
  isTauriRuntime,
  getParentDir,
  hasDirectorySeparator,
  formatErrorMessage
} from '../utils/path';
import { DEFAULT_SUBTITLE_STYLE, DEFAULT_VISUAL_CONFIG } from '../clipVisualPresets';

export interface SelectedVideo {
  name: string;
  path: string;
  size: number;
  duration?: number;
  objectUrl?: string;
}

export interface StageDetails {
  ffmpeg?: { currentTime: number; duration: number; percent: number };
  whisper?: { percent: number; stage: string };
  analyzer?: { percent: number; stage: string; currentFrame: number; totalFrames: number };
  renderer?: { percent: number; stage: string };
}

export interface LogEntry {
  id: string;
  timestamp: string;
  stage: string;
  level: 'info' | 'warn' | 'error' | 'debug';
  message: string;
}

export interface PipelineState {
  video: SelectedVideo | null;
  customSubtitles: CustomSubtitlesParseResult | null;
  config: PipelineConfig;
  status: 'idle' | 'running' | 'completed' | 'failed';
  currentStage: string;
  percentage: number;
  stageDetails: StageDetails;
  clips: string[];
  smmMetadata: SmmClipMetadata[];
  error: string | null;
  logs: string[];
  detailedLogs: LogEntry[];
}

const STORAGE_CONFIG_KEY = 'vcp_pipeline_config_v2';

const DEFAULT_CONFIG: PipelineConfig = {
  min_intensity_threshold: 0.6,
  max_clip_duration_sec: 15,
  max_clips_count: 10,
  vertical_format: true,
  render_highlights: false,
  render_talk_video: false,
  custom_subtitles_path: null,
  selected_characters: [],
  asr_model_path: 'models/ggml-base.bin',
  vision_model_path: 'models/moondream2-q4_k.gguf',
  text_engine: 'llama',
  text_model_name: 'Vikhr-Qwen-2.5-1.5B-Instruct.Q4_K_M.gguf',
  verifier_model_name: 'Vikhr-Qwen-2.5-1.5B-Instruct.Q4_K_M.gguf',
  smm_model_name: 'Vikhr-Qwen-2.5-1.5B-Instruct.Q4_K_M.gguf',
  ollama_url: 'http://localhost:11434',
  openai_base_url: 'https://api.openai.com/v1',
  openai_api_key: '',
  openai_model: 'gpt-4o-mini',
  openai_profile_id: '',
  output_dir: 'output_cuts/',
  subtitle_style: { ...DEFAULT_SUBTITLE_STYLE },
  visual_config: { ...DEFAULT_VISUAL_CONFIG },
  mode: 'confirm',
  ai_prompt: '',
  distribute_evenly: true,
  enable_virality_rerank: true
};

function sanitizeLlmModelName(name: string | undefined): string {
  if (!name || !name.trim()) return DEFAULT_CONFIG.text_model_name;
  const lower = name.toLowerCase();
  if (
    lower.includes('gemma-2') ||
    lower.includes('gemma2') ||
    lower.includes('vikhr-gemma') ||
    lower.includes('llama-3.2') ||
    lower.includes('llama3.2')
  ) {
    return DEFAULT_CONFIG.text_model_name;
  }
  return name;
}

function loadInitialConfig(): PipelineConfig {
  if (typeof window === 'undefined' || !window.localStorage) {
    return { ...DEFAULT_CONFIG };
  }
  try {
    const raw = window.localStorage.getItem(STORAGE_CONFIG_KEY);
    if (!raw) return { ...DEFAULT_CONFIG };
    const parsed = JSON.parse(raw) as Partial<PipelineConfig>;
    return {
      ...DEFAULT_CONFIG,
      ...parsed,
      text_model_name: sanitizeLlmModelName(parsed.text_model_name),
      verifier_model_name: sanitizeLlmModelName(parsed.verifier_model_name || parsed.text_model_name),
      smm_model_name: sanitizeLlmModelName(parsed.smm_model_name || parsed.verifier_model_name || parsed.text_model_name),
      openai_api_key: '',
      max_clips_count: typeof parsed.max_clips_count === 'number' ? parsed.max_clips_count : DEFAULT_CONFIG.max_clips_count,
      ai_prompt: typeof parsed.ai_prompt === 'string' ? parsed.ai_prompt : DEFAULT_CONFIG.ai_prompt,
      distribute_evenly: typeof parsed.distribute_evenly === 'boolean' ? parsed.distribute_evenly : DEFAULT_CONFIG.distribute_evenly,
      enable_virality_rerank: typeof parsed.enable_virality_rerank === 'boolean' ? parsed.enable_virality_rerank : true,
      subtitle_style: {
        ...DEFAULT_SUBTITLE_STYLE,
        ...(parsed.subtitle_style || {}),
        font_name: parsed.subtitle_style?.font_name || DEFAULT_SUBTITLE_STYLE.font_name,
        font_size: parsed.subtitle_style?.font_size || DEFAULT_SUBTITLE_STYLE.font_size,
        color: parsed.subtitle_style?.color || DEFAULT_SUBTITLE_STYLE.color,
        placement: parsed.subtitle_style?.placement || DEFAULT_SUBTITLE_STYLE.placement
      },
      visual_config: {
        ...DEFAULT_VISUAL_CONFIG,
        ...(parsed.visual_config || {})
      }
    };
  } catch (err: unknown) {
    console.warn('Не удалось прочитать сохраненную конфигурацию пайплайна:', formatErrorMessage(err));
    return { ...DEFAULT_CONFIG };
  }
}

// Безопасная обертка регистрации слушателя Tauri с таймаутом (не блокирует конвейер и не оставляет осиротевших подписок)
async function safeListen(
  registerFn: () => Promise<() => void>,
  label: string
): Promise<() => void> {
  try {
    let timedOut = false;
    const regPromise = registerFn().then((unlisten) => {
      if (timedOut) {
        try {
          unlisten();
        } catch {
          // ignore
        }
      }
      return unlisten;
    });
    const timeoutPromise = new Promise<() => void>((resolve) => {
      setTimeout(() => {
        timedOut = true;
        console.warn(`[IPC] Таймаут подписки на событие ${label}, продолжаем запуск...`);
        resolve(() => {});
      }, 2000);
    });
    return await Promise.race([regPromise, timeoutPromise]);
  } catch (e) {
    console.warn(`[IPC] Не удалось подписаться на событие ${label}:`, e);
    return () => {};
  }
}

const createPipelineStore = () => {
  const store = writable<PipelineState>({
    video: null,
    customSubtitles: null,
    config: loadInitialConfig(),
    status: 'idle',
    currentStage: '',
    percentage: 0,
    stageDetails: {},
    clips: [],
    smmMetadata: [],
    error: null,
    logs: [],
    detailedLogs: []
  });
  const { subscribe, set, update } = store;

  let activeRunToken = 0;
  let activeUnlisteners: Array<() => void> = [];

  const cleanupActiveListeners = () => {
    const list = activeUnlisteners.splice(0, activeUnlisteners.length);
    for (const unlisten of list) {
      try {
        unlisten();
      } catch {
        // ignore already detached listener
      }
    }
  };

  const trackListen = async (
    registerFn: () => Promise<() => void>,
    label: string,
    runToken: number
  ): Promise<void> => {
    const unlisten = await safeListen(registerFn, label);
    if (runToken !== activeRunToken) {
      try {
        unlisten();
      } catch {
        // ignore
      }
      return;
    }
    activeUnlisteners.push(unlisten);
  };

  const formatLocalTimestamp = (): string => {
    const now = new Date();
    const hh = String(now.getHours()).padStart(2, '0');
    const mm = String(now.getMinutes()).padStart(2, '0');
    const ss = String(now.getSeconds()).padStart(2, '0');
    const ms = String(now.getMilliseconds()).padStart(3, '0');
    return `${hh}:${mm}:${ss}.${ms}`;
  };

  // Вспомогательная функция глубокого логирования с выводом в системную консоль браузера
  const appendLog = (params: { message: string; stage?: string; level?: 'info' | 'warn' | 'error' | 'debug'; timestamp?: string }) => {
    // Используем единое локальное время пользователя (с миллисекундами), чтобы логи Rust (UTC) и фронтенда не расходились по часовым поясам
    const ts = formatLocalTimestamp();
    const stage = params.stage || 'Frontend';
    const level = params.level || 'info';
    const message = params.message;

    // Вывод в системную консоль браузера (DevTools)
    const prefix = `[${stage}][${ts}]`;
    if (level === 'error') {
      console.error(`%c${prefix}`, 'color: #ef4444; font-weight: bold;', message);
    } else if (level === 'warn') {
      console.warn(`%c${prefix}`, 'color: #f59e0b; font-weight: bold;', message);
    } else if (level === 'debug') {
      console.debug(`%c${prefix}`, 'color: #94a3b8;', message);
    } else {
      console.log(`%c${prefix}`, 'color: #3b82f6; font-weight: bold;', message);
    }

    const formattedLine = `[${ts}] [${stage}] ${message}`;
    const entry: LogEntry = {
      id: Math.random().toString(36).substring(2, 9),
      timestamp: ts,
      stage,
      level,
      message
    };

    update(s => ({
      ...s,
      logs: [...s.logs.slice(-3000), formattedLine],
      detailedLogs: [...s.detailedLogs.slice(-3000), entry]
    }));
  };

  const addLog = (text: string, stage = 'App', level: 'info' | 'warn' | 'error' | 'debug' = 'info') => {
    appendLog({ message: text, stage, level });
  };

  // Функция автоматической демо-симуляции процесса при запуске в браузере (не Tauri)
  const runBrowserSimulation = async (videoName: string, state: PipelineState) => {
    update(s => ({
      ...s,
      status: 'running',
      currentStage: 'Инициализация пайплайна',
      percentage: 2,
      error: null,
      clips: [],
      stageDetails: {}
    }));
    addLog(`Запущен демонстрационный симулятор пайплайна для: ${videoName}`);

    if (state.config.mode !== 'manual') {
      // Шаг 1: Подготовка аудио
      await new Promise(resolve => setTimeout(resolve, 1500));
      update(s => ({
        ...s,
        currentStage: 'Подготовка аудиодорожки',
        percentage: 10,
        stageDetails: { ...s.stageDetails, ffmpeg: { currentTime: 0, duration: 180, percent: 0 } }
      }));
      addLog('Запуск sidecar-процесса FFmpeg для экспорта аудио в PCM WAV...');

      for (let p = 10; p <= 35; p += 5) {
        await new Promise(resolve => setTimeout(resolve, 300));
        const curTime = Math.floor((p - 10) * 7.2);
        update(s => ({
          ...s,
          percentage: p,
          stageDetails: { ...s.stageDetails, ffmpeg: { currentTime: curTime, duration: 180, percent: ((p - 10) / 25) * 100 } }
        }));
        addLog(`FFmpeg: Обработано ${curTime}с из 180с (${Math.round(((p - 10) / 25) * 100)}%)`);
      }

      addLog('Аудио дорожка успешно извлечена во временный файл: temp_audio.wav');

      // Шаг 2: Распознавание речи
      await new Promise(resolve => setTimeout(resolve, 500));
      update(s => ({
        ...s,
        currentStage: 'Распознавание речи и субтитры',
        percentage: 40,
        stageDetails: { ...s.stageDetails, whisper: { percent: 0, stage: 'Загрузка модели' } }
      }));
      addLog('Запуск whisper.cpp-модели. Загрузка параметров весов модели...');

      await new Promise(resolve => setTimeout(resolve, 500));
      update(s => ({
        ...s,
        stageDetails: { ...s.stageDetails, whisper: { percent: 15, stage: 'Декодирование речи' } }
      }));
      addLog('Whisper: Модель загружена. Начало распознавания аудиопотока...');

      for (let pct = 30; pct <= 100; pct += 30) {
        await new Promise(resolve => setTimeout(resolve, 300));
        const adjustedPct = Math.min(pct, 100);
        update(s => ({
          ...s,
          percentage: 40 + Math.floor((adjustedPct / 100) * 15),
          stageDetails: { ...s.stageDetails, whisper: { percent: adjustedPct, stage: 'Декодирование речи' } }
        }));
      }
      addLog(`Whisper ASR успешно завершено. Сгенерирован srt файл субтитров.`);

      // Шаг 3: Поиск ярких моментов
      await new Promise(resolve => setTimeout(resolve, 500));
      update(s => ({
        ...s,
        currentStage: 'Поиск лучших моментов',
        percentage: 60,
        stageDetails: { ...s.stageDetails, analyzer: { percent: 0, stage: 'Поиск интересных моментов', currentFrame: 0, totalFrames: 5400 } }
      }));
      addLog('Запуск инференса Qwen3-VL 2B. Анализ семантической важности сцен...');

      for (let frame = 1000; frame <= 5400; frame += 2000) {
        await new Promise(resolve => setTimeout(resolve, 400));
        const pct = Math.round((frame / 5400) * 100);
        update(s => ({
          ...s,
          percentage: 60 + Math.floor((pct / 100) * 20),
          stageDetails: { ...s.stageDetails, analyzer: { percent: pct, stage: 'Детекция движения и лиц', currentFrame: frame, totalFrames: 5400 } }
        }));
      }
      addLog('Qwen3-VL завершил анализ. Обнаружено несколько сцен для нарезки.');
      if (state.config.ai_prompt && state.config.ai_prompt.trim()) {
        addLog(`🎯 Фокус поиска ИИ: «${state.config.ai_prompt.trim()}»`, 'LLM');
      }
      addLog('✓ Детектор реакций (16 кГц FFT): обнаружены эмоциональные всплески и реакции поверх фона', 'Audio');
      addLog('🛡 Фильтр рекламы и фандаб-вклеек: рекламные интеграции и промо-блоки исключены', 'Pipeline');
      addLog('🧹 Семантическая дедупликация: смысловые повторы и дубли сцен отфильтрованы', 'Pipeline');
      addLog(
        state.config.distribute_evenly !== false
          ? '⏱ Распределение по хронометражу: равномерный режим по отрезкам видео'
          : '⏱ Распределение по хронометражу: строгий рейтинг лучших моментов',
        'Pipeline'
      );
      if (state.config.enable_virality_rerank !== false) {
        addLog('📈 Многофакторный рейтинг виральности и удержания: хук, темп речи, развязка и триграммная диверсификация применены', 'Pipeline');
      }
      addLog('🇷🇺 [2-я проверка ИИ] Запуск финальной редактуры готовых фрагментов на связность, юмор и отсев бреда через русскую модель Vikhr...', 'LLM');
      addLog('✓ Итог 2-й проверки готовых фрагментов: одобрено 3 связных и интересных клипа, отбраковано 2 (скукота / обрыв мысли).', 'Pipeline');
      addLog('✓ Аудио-выравнивание границ по тихим местам (окно до ±2.5с): скорректировано 3/3 клипов, добавлены экшн-пики', 'Audio');
      
      // Добавляем качественные фрагменты в fragmentsStore
      fragmentsStore.set([
        { id: Math.random().toString(36).substring(2, 9), start: 8, end: 22, title: 'Клип #1 (Интро и диалог)' },
        { id: Math.random().toString(36).substring(2, 9), start: 30, end: 45, title: 'Клип #2 (Экшн-кульминация по пику звука)' },
        { id: Math.random().toString(36).substring(2, 9), start: 55, end: 70, title: 'Клип #3 (Яркий панчлайн)' }
      ]);
      addLog('✓ 3 хайлайта успешно сформированы (границы сведены по тихим местам) и перенесены на таймлайн.');

      if (state.config.mode === 'confirm') {
        update(s => ({
          ...s,
          status: 'idle',
          currentStage: 'Ожидание подтверждения',
          percentage: 100
        }));
        addLog('Режим подтверждения: ожидание решения пользователя. Можно редактировать шкалу и нажать "Экспортировать клипы".');
        return;
      }
    }

    // Шаг 4: Сборка роликов
    await new Promise(resolve => setTimeout(resolve, 1000));
    update(s => ({
      ...s,
      currentStage: 'Сборка и сохранение роликов',
      percentage: 85,
      stageDetails: { ...s.stageDetails, renderer: { percent: 0, stage: 'Подготовка' } }
    }));
    addLog('Запуск медиаконвейера сборки с аппаратным ускорением...');

    for (let clipNo = 1; clipNo <= 3; clipNo++) {
      await new Promise(resolve => setTimeout(resolve, 800));
      const clipPct = Math.round((clipNo / 3) * 100);
      update(s => ({
        ...s,
        percentage: 85 + Math.floor((clipPct / 100) * 14),
        stageDetails: { ...s.stageDetails, renderer: { percent: clipPct, stage: `Генерация клипа ${clipNo}/3` } }
      }));
      addLog(`FFmpeg: Успешно экспортирован клип ${clipNo} из 3`);
    }

    // Завершено
    await new Promise(resolve => setTimeout(resolve, 800));
    const baseDir = (state.config.output_dir || 'Готовые клипы').replace(/\/+$/, '');
    const generatedClips = [
      `${baseDir}/Шортсы/Клип 01 [00m08s - 00m22s].mp4`,
      `${baseDir}/Шортсы/Клип 02 [00m30s - 00m45s].mp4`,
      `${baseDir}/Шортсы/Клип 03 [00m55s - 01m10s].mp4`
    ];
    if (state.config.render_highlights) {
      generatedClips.push(`${baseDir}/Хайлайты/Хайлайты_${videoName}`);
    }
    if (state.config.render_talk_video) {
      generatedClips.push(`${baseDir}/Ток-видео/Ток_видео_${videoName}`);
    }

    const smmModelName = state.config.smm_model_name || state.config.verifier_model_name || state.config.text_model_name;
    addLog(`✍️ [Финальный SMM-копирайтер] Генерация названий, ироничных описаний и хештегов через модель '${smmModelName}' + сохранение .txt файлов...`, 'LLM');
    const demoSmm = generatedClips.map((cPath, idx) =>
      buildDemoSmmItem(cPath, videoName, idx, idx * 20 + 8, idx * 20 + 23, smmModelName)
    );

    update(s => ({
      ...s,
      status: 'completed',
      currentStage: 'Обработка успешно завершена!',
      percentage: 100,
      clips: generatedClips,
      smmMetadata: demoSmm
    }));
    addLog(`Пайплайн успешно отработал! Сгенерировано роликов: ${generatedClips.length} (+ .txt файлы SMM-описаний)`);
  };

  return {
    subscribe,
    addLog,
    updateSmmItem: (updated: SmmClipMetadata) => {
      update(s => {
        const exists = s.smmMetadata.some(m => m.clip_path === updated.clip_path);
        const nextList = exists
          ? s.smmMetadata.map(m => (m.clip_path === updated.clip_path ? updated : m))
          : [...s.smmMetadata, updated];
        return { ...s, smmMetadata: nextList };
      });
    },
    setCustomSubtitles: (customSubtitles: CustomSubtitlesParseResult | null) => {
      update(s => ({ ...s, customSubtitles }));
    },
    setVideo: (video: SelectedVideo | null) => {
      update(s => {
        const newState = { ...s, video, clips: [], smmMetadata: [], error: null, percentage: 0, status: 'idle' as const, currentStage: '' };
        return newState;
      });
      if (video) {
        const sizeStr = video.size > 0 
          ? ` (${(video.size / (1024 * 1024)).toFixed(1)} МБ)` 
          : '';
        addLog(`Выбран исходный видеофайл: ${video.name}${sizeStr}`);
      } else {
        addLog('Выбор видеофайла сброшен');
      }
    },
    updateVideoMetadata: (meta: { size?: number; duration?: number; path?: string; objectUrl?: string }) => {
      update(s => {
        if (!s.video) return s;
        return {
          ...s,
          video: {
            ...s.video,
            size: meta.size && meta.size > 0 ? meta.size : s.video.size,
            duration: meta.duration && meta.duration > 0 ? meta.duration : s.video.duration,
            path: meta.path || s.video.path,
            objectUrl: meta.objectUrl !== undefined ? meta.objectUrl : s.video.objectUrl
          }
        };
      });
    },
    updateConfig: (fields: Partial<PipelineConfig>) => {
      update(s => {
        const config = { ...s.config, ...fields };
        if (typeof window !== 'undefined' && window.localStorage) {
          const persistedConfig: PipelineConfig = { ...config, openai_api_key: '' };
          try {
            // Никогда не сохраняем секретный API-ключ в браузерный localStorage
            window.localStorage.setItem(STORAGE_CONFIG_KEY, JSON.stringify(persistedConfig));
          } catch (err: unknown) {
            // Если размер bumper_config с base64-оверлеями превышает лимит localStorage (5 МБ),
            // сохраняем облегченную копию в localStorage, оставляя полные данные в оперативной памяти стора
            try {
              const slimConfig: PipelineConfig = JSON.parse(JSON.stringify(persistedConfig));
              if (slimConfig.bumper_config?.presets) {
                for (const preset of slimConfig.bumper_config.presets) {
                  for (const orient of ['v916', 'v169'] as const) {
                    for (const slot of ['preroll', 'postroll'] as const) {
                      const item = preset[orient]?.[slot];
                      if (item) {
                        item.overlay_png_base64 = null;
                        if (item.custom_video_path?.startsWith('data:')) item.custom_video_path = null;
                        if (item.custom_audio_path?.startsWith('data:')) item.custom_audio_path = null;
                        if (item.bg_video_path?.startsWith('data:')) item.bg_video_path = null;
                      }
                    }
                  }
                }
              }
              window.localStorage.setItem(STORAGE_CONFIG_KEY, JSON.stringify(slimConfig));
            } catch (fallbackErr: unknown) {
              console.warn('Не удалось сохранить конфигурацию пайплайна в localStorage:', formatErrorMessage(fallbackErr || err));
            }
          }
        }
        return { ...s, config };
      });
      const safeFields = { ...fields };
      if (safeFields.openai_api_key) {
        safeFields.openai_api_key = '***';
      }
      if (safeFields.bumper_config) {
        addLog(`Обновлены настройки заставок (enabled=${safeFields.bumper_config.enabled}, preset=${safeFields.bumper_config.active_preset_id})`);
      } else {
        addLog(`Обновлены настройки пайплайна: ${JSON.stringify(safeFields)}`);
      }
    },
    updateError: (error: string | null) => {
      update(s => ({ ...s, error }));
    },
    cancelPipeline: async () => {
      activeRunToken += 1;
      cleanupActiveListeners();
      try {
        await ipcCancelPipeline();
      } catch (err: unknown) {
        console.warn('Ошибка вызова cancel_pipeline:', formatErrorMessage(err));
      }
      update(s => ({
        ...s,
        status: 'idle',
        currentStage: 'Операция отменена пользователем',
        percentage: 0,
        stageDetails: {}
      }));
      addLog('Операция отменена пользователем.', 'Pipeline', 'warn');
    },
    openFolder: async (folderPath: string): Promise<string> => {
      const isTauri = isTauriRuntime();
      const fallbackDir = getParentDir(folderPath, folderPath || 'output_cuts');

      if (!isTauri) {
        addLog(`Открыта папка готовых роликов: ${fallbackDir}`, 'UI', 'info');
        return fallbackDir;
      }

      try {
        const openedPath = await ipcOpenFolder(folderPath);
        return openedPath || fallbackDir;
      } catch (err: unknown) {
        const errMsg = formatErrorMessage(err);
        console.error('Ошибка открытия папки через IPC:', errMsg);
        addLog(`Не удалось автоматически открыть проводник для: ${fallbackDir} (${errMsg})`, 'UI', 'warn');
        return fallbackDir;
      }
    },
    reset: () => {
      set({
        video: null,
        customSubtitles: null,
        config: { ...DEFAULT_CONFIG },
        status: 'idle',
        currentStage: '',
        percentage: 0,
        stageDetails: {},
        clips: [],
        smmMetadata: [],
        error: null,
        logs: [],
        detailedLogs: []
      });
      addLog('Состояние сброшено к начальным настройкам');
    },
    exportManualClips: async (videoPath: string, fragments: Fragment[], config: PipelineConfig): Promise<string[]> => {
      const isTauri = isTauriRuntime();

      update(s => ({
        ...s,
        status: 'running',
        currentStage: `Подготовка экспорта клипов (${config.vertical_format ? '9:16' : '16:9'} + Субтитры)...`,
        percentage: 5,
        error: null,
        clips: []
      }));
      addLog(`Запуск экспорта ${fragments.length} клипов в формате ${config.vertical_format ? '9:16' : '16:9'} с синхронизированными субтитрами...`);

      if (!isTauri) {
        // Этап 1: Подготовка аудио
        update(s => ({
          ...s,
          currentStage: 'Подготовка аудиодорожки...',
          percentage: 20,
          stageDetails: { ...s.stageDetails, ffmpeg: { currentTime: 60, duration: 180, percent: 100 } }
        }));
        addLog('FFmpeg: Аудио успешно извлечено в WAV 16kHz mono');
        await new Promise(resolve => setTimeout(resolve, 600));

        // Этап 2: Распознавание речи
        update(s => ({
          ...s,
          currentStage: 'Распознавание речи и субтитры...',
          percentage: 45,
          stageDetails: { ...s.stageDetails, whisper: { percent: 100, stage: 'Генерация SRT субтитров' } }
        }));
        addLog('Whisper: Субтитры успешно сформированы для выделенных диапазонов');
        await new Promise(resolve => setTimeout(resolve, 800));

        // Этап 3: Сборка клипов
        const count = fragments.length || 1;
        for (let clipNo = 1; clipNo <= count; clipNo++) {
          const frag = fragments[clipNo - 1] || { start: 0, end: 15 };
          const dur = (frag.end - frag.start).toFixed(1);
          update(s => ({
            ...s,
            currentStage: `Сборка клипа ${clipNo} из ${count}...`,
            percentage: 50 + Math.floor((clipNo / count) * 45),
            stageDetails: { ...s.stageDetails, renderer: { percent: Math.round((clipNo / count) * 100), stage: `Клип #${clipNo} (${dur}с)` } }
          }));
          addLog(`FFmpeg: Кадрирование 9:16 [crop=ih*(9/16):ih,scale=1080:1920] и вшивание субтитров для клипа #${clipNo}`);
          await new Promise(resolve => setTimeout(resolve, 700));
        }

        const baseDir = (config.output_dir || 'Готовые клипы').replace(/\/+$/, '');
        const generatedClips = fragments.map((f, i) => 
          `${baseDir}/Шортсы/Клип ${String(i + 1).padStart(2, '0')} [${Math.round(f.start)}s - ${Math.round(f.end)}s].mp4`
        );
        if (config.render_highlights) {
          generatedClips.push(`${baseDir}/Хайлайты/Хайлайты_YouTube_16x9.mp4`);
        }
        if (config.render_talk_video) {
          generatedClips.push(`${baseDir}/Ток-видео/Ток_видео_Без_пауз.mp4`);
        }

        const smmModelName = config.smm_model_name || config.verifier_model_name || config.text_model_name;
        addLog(`✍️ [Финальный SMM-копирайтер] Написание названий, описаний с иронией и хештегов (модель: ${smmModelName})...`, 'LLM');
        const videoTitle = videoPath.split(/[/\\]/).pop() || 'Видео';
        const demoSmm = generatedClips.map((cPath, idx) => {
          const frag = fragments[idx] || { start: 0, end: 15 };
          return buildDemoSmmItem(cPath, videoTitle, idx, frag.start, frag.end, smmModelName);
        });

        update(s => ({
          ...s,
          status: 'completed',
          currentStage: 'Экспорт всех роликов и SMM-текстов успешно завершен!',
          percentage: 100,
          clips: generatedClips,
          smmMetadata: demoSmm
        }));
        addLog(`Экспорт завершен! Готово роликов: ${generatedClips.length} (SMM-описания сохранены в .txt файлы).`);
        return generatedClips;
      }

      const runToken = ++activeRunToken;
      cleanupActiveListeners();

      let lastFfmpegPct = -10;
      let lastWhisperPct = -10;
      let lastRenderPct = -10;

      try {
        await trackListen(
          () => onPipelineLog((p) => {
            appendLog({ message: p.message, stage: p.stage, level: p.level, timestamp: p.timestamp });
          }),
          'pipeline-log',
          runToken
        );

        await trackListen(
          () => onFfmpegProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: 'Подготовка аудиодорожки',
              percentage: Math.round(payload.percent * 0.3),
              stageDetails: {
                ...s.stageDetails,
                ffmpeg: {
                  currentTime: payload.current_time,
                  duration: payload.duration,
                  percent: payload.percent
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded - lastFfmpegPct >= 5 || rounded === 100) {
              lastFfmpegPct = rounded;
              addLog(`FFmpeg: Извлечение аудио ${rounded}%`);
            }
          }),
          'ffmpeg-progress',
          runToken
        );

        await trackListen(
          () => onWhisperProgress((payload) => {
            const stageLabel = payload.stage === 'cached'
              ? 'Используются готовые субтитры проекта'
              : payload.stage === 'loading_model'
                ? 'Загрузка модели распознавания речи'
                : 'Распознавание речи';
            update(s => ({
              ...s,
              currentStage: stageLabel,
              percentage: 30 + Math.round(payload.percent * 0.3),
              stageDetails: {
                ...s.stageDetails,
                whisper: {
                  percent: payload.percent,
                  stage: payload.stage
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded - lastWhisperPct >= 5 || rounded === 100) {
              lastWhisperPct = rounded;
              addLog(`Whisper: ${stageLabel} - ${rounded}%`);
            }
          }),
          'whisper-progress',
          runToken
        );

        await trackListen(
          () => onRenderProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: `Сборка роликов: ${payload.stage}`,
              percentage: 60 + Math.round(payload.percent * 0.4),
              stageDetails: {
                ...s.stageDetails,
                renderer: {
                  percent: payload.percent,
                  stage: payload.stage
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded < lastRenderPct) {
              lastRenderPct = -10;
            }
            if (rounded - lastRenderPct >= 10 || rounded === 100) {
              lastRenderPct = rounded;
              addLog(`Рендеринг: ${payload.stage} - ${rounded}%`);
            }
          }),
          'render-progress',
          runToken
        );

        await trackListen(
          () => onPipelineProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: payload.stage,
              percentage: 60 + Math.round(payload.percent * 0.1)
            }));
          }),
          'pipeline-progress',
          runToken
        );

        await trackListen(
          () => onSmmMetadataGenerated((payload) => {
            if (Array.isArray(payload) && payload.length > 0) {
              update(s => ({ ...s, smmMetadata: payload }));
            }
          }),
          'smm-metadata-generated',
          runToken
        );

        const formattedFragments = fragments.map(f => ({ start: f.start, end: f.end }));

        const clipPaths = await renderClipsFromFragments(
            videoPath,
            formattedFragments,
            config
        );

        const diskSmm = await getProjectSmmMetadata(videoPath, config);
        if (diskSmm.length > 0) {
          update(s => ({ ...s, smmMetadata: diskSmm }));
        }

        if (runToken === activeRunToken) {
          update(s => ({
            ...s,
            status: 'completed',
            currentStage: 'Экспорт клипов и описаний успешно завершен!',
            percentage: 100,
            clips: clipPaths
          }));
          addLog(`Экспорт успешно завершен! Сгенерировано клипов: ${clipPaths.length}`);
        }
        return clipPaths;

      } catch (err: unknown) {
        if (runToken === activeRunToken) {
          const errorMsg = formatErrorMessage(err);
          update(s => ({
            ...s,
            status: 'failed',
            currentStage: 'Ошибка при экспорте клипов',
            error: errorMsg
          }));
          addLog(`ОШИБКА ЭКСПОРТА: ${errorMsg}`, 'Pipeline', 'error');
        }
        return [];
      } finally {
        if (runToken === activeRunToken) {
          cleanupActiveListeners();
        }
      }
    },
    exportAndRenderClips: async (fragments: Fragment[]) => {
      const currentState = get(store);
      if (!currentState.video) return;

      return await exportManualClips(
        currentState.video.path,
        fragments,
        currentState.config
      );
    },
    startPipelineProcess: async () => {
      const currentState = get(store);

      if (!currentState.video) {
        update(s => ({ ...s, error: 'Пожалуйста, выберите видеофайл для обработки!' }));
        return;
      }

      const isTauri = isTauriRuntime();

      if (!isTauri) {
        // Мы в веб-браузере (в нашей песочнице), запускаем красивый продвинутый симулятор
        runBrowserSimulation(currentState.video.name, currentState);
        return;
      }

      // Проверяем, что передан полный системный путь к видеофайлу, а не только имя файла из браузерного input
      const hasFullPath = hasDirectorySeparator(currentState.video.path);
      if (!hasFullPath) {
        const msg = `Не удалось получить полный системный путь к файлу "${currentState.video.name}". Пожалуйста, выберите видео через диалог выбора файла (клик по области загрузки) или перетащите файл в окно программы.`;
        update(s => ({ ...s, error: msg }));
        addLog(msg, 'App', 'error');
        return;
      }

      // Если в Tauri, подписываемся на настоящие события бэкенда
      update(s => ({
        ...s,
        status: 'running',
        currentStage: 'Подготовка к обработке...',
        percentage: 1,
        error: null,
        clips: [],
        stageDetails: {}
      }));
      addLog('Запуск профессионального видео-пайплайна в Rust-конвейере...');

      const runToken = ++activeRunToken;
      cleanupActiveListeners();

      let lastFfmpegPct = -10;
      let lastWhisperPct = -10;
      let lastRenderPct = -10;

      try {
        // Подключаем сквозной сбор всех логов stdout/stderr бэкенда
        await trackListen(
          () => onPipelineLog((p) => {
            appendLog({ message: p.message, stage: p.stage, level: p.level, timestamp: p.timestamp });
          }),
          'pipeline-log',
          runToken
        );

        // Подключаем слушатели событий прогресса Tauri
        await trackListen(
          () => onFfmpegProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: 'Подготовка аудиодорожки',
              percentage: Math.max(2, Math.round(payload.percent * 0.20)), // 2 - 20%
              stageDetails: {
                ...s.stageDetails,
                ffmpeg: {
                  currentTime: payload.current_time,
                  duration: payload.duration,
                  percent: payload.percent
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded - lastFfmpegPct >= 5 || rounded === 100) {
              lastFfmpegPct = rounded;
              addLog(`FFmpeg: Прогресс ${rounded}% (Осталось ${Math.max(0, Math.round(payload.duration - payload.current_time))} сек)`);
            }
          }),
          'ffmpeg-progress',
          runToken
        );

        await trackListen(
          () => onWhisperProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: payload.stage === 'loading_model' ? 'Загрузка модели распознавания речи' : 'Распознавание речи',
              percentage: 20 + Math.round(payload.percent * 0.30), // 20% - 50%
              stageDetails: {
                ...s.stageDetails,
                whisper: {
                  percent: payload.percent,
                  stage: payload.stage
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded - lastWhisperPct >= 5 || rounded === 100) {
              lastWhisperPct = rounded;
              addLog(`Whisper [${payload.stage}]: Распознано ${rounded}%`);
            }
          }),
          'whisper-progress',
          runToken
        );

        await trackListen(
          () => onAnalyzerProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: `Анализ сцен: ${payload.stage}`,
              percentage: 50 + Math.round(payload.percent * 0.25), // 50% - 75%
              stageDetails: {
                ...s.stageDetails,
                analyzer: {
                  percent: payload.percent,
                  stage: payload.stage,
                  currentFrame: payload.current_frame,
                  totalFrames: payload.total_frames
                }
              }
            }));
            addLog(`Анализ сцен: Шаг ${payload.stage} (${payload.current_frame}/${payload.total_frames})`);
          }),
          'analyzer-progress',
          runToken
        );

        await trackListen(
          () => onPipelineProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: payload.stage,
              percentage: Math.max(s.percentage, Math.round(payload.percent))
            }));
            addLog(`Пайплайн [${payload.stage}]: Прогресс ${Math.round(payload.percent)}%`);
          }),
          'pipeline-progress',
          runToken
        );

        await trackListen(
          () => onSuggestedFragments((payload) => {
            if (payload.fragments && payload.fragments.length > 0) {
              const mapped = payload.fragments.map((f, idx) => ({
                id: Math.random().toString(36).substring(2, 9),
                start: Math.round(f.start * 10) / 10,
                end: Math.round(f.end * 10) / 10,
                title: f.title || (f.repaired ? `Клип #${idx + 1} (✓ Доработан ИИ)` : `Клип #${idx + 1}`),
                repaired: f.repaired || false,
                repair_note: f.repair_note || undefined,
              }));
              fragmentsStore.set(mapped);
              const repairedCount = mapped.filter(m => m.repaired).length;
              addLog(`Получено ${mapped.length} фрагментов, предложенных ИИ${repairedCount > 0 ? ` (из них ${repairedCount} доработано на 2 круге)` : ''}.`);
            }
          }),
          'suggested-fragments',
          runToken
        );

        await trackListen(
          () => onRenderProgress((payload) => {
            update(s => ({
              ...s,
              currentStage: `Сборка роликов: ${payload.stage}`,
              percentage: 75 + Math.round(payload.percent * 0.25), // 75% - 100%
              stageDetails: {
                ...s.stageDetails,
                renderer: {
                  percent: payload.percent,
                  stage: payload.stage
                }
              }
            }));
            const rounded = Math.round(payload.percent);
            if (rounded < lastRenderPct) {
              lastRenderPct = -10;
            }
            if (rounded - lastRenderPct >= 10 || rounded === 100) {
              lastRenderPct = rounded;
              addLog(`FFmpeg Рендеринг: ${payload.stage} - ${rounded}%`);
            }
          }),
          'render-progress',
          runToken
        );

        // Защитная проверка для OpenAI API: гарантируем подгрузку сохраненного профиля из защищенного Rust-бэкенда
        if (currentState.config.text_engine === 'openai') {
          if (!currentState.config.openai_api_key || currentState.config.openai_base_url === 'https://api.openai.com/v1' || !currentState.config.openai_base_url) {
            try {
              const profiles = await getOpenAiProfiles();
              if (Array.isArray(profiles) && profiles.length > 0) {
                const prof = profiles.find((p) => p.id === currentState.config.openai_profile_id) || profiles[0];
                if (prof && prof.api_key) {
                  currentState.config.openai_profile_id = prof.id;
                  currentState.config.openai_base_url = prof.base_url;
                  currentState.config.openai_api_key = prof.api_key;
                  currentState.config.openai_model = prof.model;
                  addLog(`Подгружен сохраненный профиль OpenAI '${prof.name}' (${prof.base_url})`, 'IPC', 'info');
                }
              }
            } catch (e: unknown) {
              console.warn('Не удалось прочитать профили OpenAI из Rust-бэкенда:', formatErrorMessage(e));
            }
          }
        }

        await trackListen(
          () => onSmmMetadataGenerated((payload) => {
            if (Array.isArray(payload) && payload.length > 0) {
              update(s => ({ ...s, smmMetadata: payload }));
            }
          }),
          'smm-metadata-generated',
          runToken
        );

        addLog(`Отправка IPC-запроса start_pipeline для файла: ${currentState.video.path}`, 'IPC', 'info');

        // Запускаем сам пайплайн
        const result = await startPipeline(currentState.video.path, currentState.config);

        // Гарантированно и синхронно переносим полученные хайлайты в fragmentsStore
        if (result.suggested_fragments && result.suggested_fragments.length > 0) {
          const mapped = result.suggested_fragments.map((f, idx) => ({
            id: Math.random().toString(36).substring(2, 9),
            start: Math.round(f.start * 10) / 10,
            end: Math.round(f.end * 10) / 10,
            title: f.title || (f.repaired ? `Клип #${idx + 1} (✓ Доработан ИИ)` : `Клип #${idx + 1}`),
            repaired: f.repaired || false,
            repair_note: f.repair_note || undefined,
          }));
          fragmentsStore.set(mapped);
          const repairedCount = mapped.filter(m => m.repaired).length;
          addLog(`✓ Успешно выделено ${mapped.length} хайлайт-фрагментов на таймлайне${repairedCount > 0 ? ` (из них ${repairedCount} доработано ИИ на 2 круге)` : ''}.`);
        } else {
          addLog('Пайплайн завершил отбор: сформировано 0 фрагментов.', 'Pipeline', 'warn');
        }

        if (currentState.config.mode !== 'confirm') {
          const diskSmm = await getProjectSmmMetadata(currentState.video.path, currentState.config);
          if (diskSmm.length > 0) {
            update(s => ({ ...s, smmMetadata: diskSmm }));
          }
        }

        if (runToken === activeRunToken) {
          if (currentState.config.mode === 'confirm') {
            update(s => ({
              ...s,
              status: 'idle',
              currentStage: 'Фрагменты готовы. Проверьте их на таймлайне и сохраните клипы',
              percentage: 100
            }));
            addLog('ИИ завершил анализ. Фрагменты перенесены на таймлайн для подтверждения. Нажмите "Экспортировать клипы" после редактирования.');
          } else {
            update(s => ({
              ...s,
              status: 'completed',
              currentStage: 'Успешно завершено!',
              percentage: 100,
              clips: result.clips || []
            }));
            addLog(`Работа завершена! Получено клипов: ${(result.clips || []).length}`);
          }
        }

      } catch (err: unknown) {
        if (runToken === activeRunToken) {
          const errorMsg = formatErrorMessage(err);
          update(s => ({
            ...s,
            status: 'failed',
            currentStage: 'Ошибка обработки видео',
            error: errorMsg
          }));
          addLog(`КРИТИЧЕСКАЯ ОШИБКА: ${errorMsg}`, 'Pipeline', 'error');
        }
      } finally {
        if (runToken === activeRunToken) {
          cleanupActiveListeners();
        }
      }
    },
    copyLogsToClipboard: async () => {
      const currentState = get(store);
      const text = currentState.logs.join('\n');
      if (typeof navigator !== 'undefined' && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
        appendLog({ message: 'Все логи успешно скопированы в буфер обмена', stage: 'UI', level: 'info' });
      }
    },
    downloadLogsAsFile: () => {
      const currentState = get(store);
      const safeConfig = { ...currentState.config };
      if (safeConfig.openai_api_key) {
        safeConfig.openai_api_key = '***';
      }
      const header = `=== Video Cutter Pro v2.3 — Журнал выполнения ===\nДата: ${new Date().toLocaleString()}\nВидео: ${currentState.video ? currentState.video.path : 'Не выбрано'}\nКонфигурация: ${JSON.stringify(safeConfig, null, 2)}\n===========================================\n\n`;
      const text = header + currentState.logs.join('\n');
      const blob = new Blob([text], { type: 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `video_cutter_logs_${new Date().toISOString().replace(/[:.]/g, '-')}.txt`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
      appendLog({ message: 'Лог-файл успешно сохранен на диск', stage: 'UI', level: 'info' });
    },
    clearLogs: () => {
      update(s => ({ ...s, logs: [], detailedLogs: [] }));
    }
  };
};

export const pipelineStore = createPipelineStore();

// Авто-гидратация конфигурации заставок с диска при старте в Tauri, если в localStorage она отсутствовала
if (typeof window !== 'undefined' && isTauriRuntime()) {
  loadBumperConfig().then((diskCfg) => {
    if (diskCfg && diskCfg.presets && diskCfg.presets.length > 0) {
      const cur = get(pipelineStore);
      if (!cur.config.bumper_config || !cur.config.bumper_config.presets || cur.config.bumper_config.presets.length === 0) {
        pipelineStore.updateConfig({ bumper_config: diskCfg });
      }
    }
  }).catch(() => {});
}

export async function copyLogsToClipboard(): Promise<void> {
  return await pipelineStore.copyLogsToClipboard();
}

export function downloadLogsAsFile(): void {
  pipelineStore.downloadLogsAsFile();
}

export function clearLogs(): void {
  pipelineStore.clearLogs();
}

export async function exportManualClips(videoPath: string, fragments: Fragment[], config: PipelineConfig): Promise<string[]> {
  return await pipelineStore.exportManualClips(videoPath, fragments, config);
}

export async function cancelPipeline(): Promise<void> {
  return await pipelineStore.cancelPipeline();
}

export async function openFolder(folderPath: string): Promise<string> {
  return await pipelineStore.openFolder(folderPath);
}

