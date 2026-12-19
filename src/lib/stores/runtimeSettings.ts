// src/lib/stores/runtimeSettings.ts
import { writable } from 'svelte/store';
import {
  getRuntimeSettings,
  saveRuntimeSettings,
  resetRuntimeSettings,
  getDefaultAppPaths,
  type RuntimeSettings,
  type DefaultPathsInfo
} from '../ipc';
import { isTauriRuntime, formatErrorMessage } from '../utils/path';

export const DEFAULT_RUNTIME_SETTINGS: RuntimeSettings = {
  compute_backend: 'auto',
  gpu_layers: 99,
  cpu_threads: 0,
  context_size: 4096,
  extra_llama_args: '',
  custom_models_dir: null,
  custom_cache_dir: null,
  custom_output_dir: null,
  auto_check_updates: true,
  github_repo: 'svatowl-tech/Free-local-shorts-cutter',
  skipped_version: null
};

const STORAGE_KEY = 'vc_runtime_settings_v1';

export interface RuntimeSettingsState {
  settings: RuntimeSettings;
  defaults: DefaultPathsInfo | null;
  loaded: boolean;
  saving: boolean;
  savedAt: number | null;
  error: string | null;
}

function readBrowserSettings(): RuntimeSettings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_RUNTIME_SETTINGS };
    const parsed = JSON.parse(raw) as Partial<RuntimeSettings>;
    return { ...DEFAULT_RUNTIME_SETTINGS, ...parsed };
  } catch {
    return { ...DEFAULT_RUNTIME_SETTINGS };
  }
}

function writeBrowserSettings(next: RuntimeSettings): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore quota errors in preview mode
  }
}

const createRuntimeSettingsStore = () => {
  const { subscribe, update } = writable<RuntimeSettingsState>({
    settings: { ...DEFAULT_RUNTIME_SETTINGS },
    defaults: null,
    loaded: false,
    saving: false,
    savedAt: null,
    error: null
  });

  const load = async (): Promise<RuntimeSettings> => {
    if (!isTauriRuntime()) {
      const local = readBrowserSettings();
      update((s) => ({
        ...s,
        settings: local,
        defaults: {
          models_dir: 'AppData/VideoCutterPro/models',
          cache_dir: 'Рядом с исходным видео (<имя>_Проект)',
          output_dir: 'Внутри папки проекта (Готовые клипы)',
          settings_file: 'AppData/VideoCutterPro/runtime_settings.json',
          cpu_logical_cores: typeof navigator !== 'undefined' && navigator.hardwareConcurrency ? navigator.hardwareConcurrency : 8
        },
        loaded: true,
        error: null
      }));
      return local;
    }

    try {
      const [settings, defaults] = await Promise.all([
        getRuntimeSettings(),
        getDefaultAppPaths()
      ]);
      update((s) => ({
        ...s,
        settings: { ...DEFAULT_RUNTIME_SETTINGS, ...settings },
        defaults,
        loaded: true,
        error: null
      }));
      return settings;
    } catch (err: unknown) {
      update((s) => ({
        ...s,
        loaded: true,
        error: formatErrorMessage(err)
      }));
      return { ...DEFAULT_RUNTIME_SETTINGS };
    }
  };

  const save = async (next: RuntimeSettings): Promise<boolean> => {
    update((s) => ({ ...s, saving: true, error: null }));
    if (!isTauriRuntime()) {
      writeBrowserSettings(next);
      update((s) => ({
        ...s,
        settings: { ...next },
        saving: false,
        savedAt: Date.now(),
        error: null
      }));
      return true;
    }

    try {
      const saved = await saveRuntimeSettings(next);
      update((s) => ({
        ...s,
        settings: { ...DEFAULT_RUNTIME_SETTINGS, ...saved },
        saving: false,
        savedAt: Date.now(),
        error: null
      }));
      return true;
    } catch (err: unknown) {
      update((s) => ({
        ...s,
        saving: false,
        error: formatErrorMessage(err)
      }));
      return false;
    }
  };

  const reset = async (): Promise<RuntimeSettings> => {
    update((s) => ({ ...s, saving: true, error: null }));
    if (!isTauriRuntime()) {
      const def = { ...DEFAULT_RUNTIME_SETTINGS };
      writeBrowserSettings(def);
      update((s) => ({
        ...s,
        settings: def,
        saving: false,
        savedAt: Date.now(),
        error: null
      }));
      return def;
    }

    try {
      const def = await resetRuntimeSettings();
      update((s) => ({
        ...s,
        settings: { ...DEFAULT_RUNTIME_SETTINGS, ...def },
        saving: false,
        savedAt: Date.now(),
        error: null
      }));
      return def;
    } catch (err: unknown) {
      update((s) => ({
        ...s,
        saving: false,
        error: formatErrorMessage(err)
      }));
      return { ...DEFAULT_RUNTIME_SETTINGS };
    }
  };

  const clearError = () => update((s) => ({ ...s, error: null }));

  return {
    subscribe,
    load,
    save,
    reset,
    clearError
  };
};

export const runtimeSettingsStore = createRuntimeSettingsStore();
