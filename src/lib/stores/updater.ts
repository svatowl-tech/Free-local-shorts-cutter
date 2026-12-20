// src/lib/stores/updater.ts
import { writable, get } from 'svelte/store';
import {
  checkForUpdates,
  downloadAndLaunchUpdate,
  cancelUpdateDownload,
  skipUpdateVersion,
  openExternalUrl,
  onUpdateDownloadProgress,
  type UpdateCheckResult,
  type UpdateProgressPayload
} from '../ipc';
import { isTauriRuntime, formatErrorMessage } from '../utils/path';

export interface UpdaterState {
  checking: boolean;
  updateInfo: UpdateCheckResult | null;
  bannerDismissed: boolean;
  downloading: boolean;
  progress: UpdateProgressPayload | null;
  lastMessage: string | null;
  error: string | null;
}

const createUpdaterStore = () => {
  const store = writable<UpdaterState>({
    checking: false,
    updateInfo: null,
    bannerDismissed: false,
    downloading: false,
    progress: null,
    lastMessage: null,
    error: null
  });
  const { subscribe, update } = store;

  let unlisten: (() => void) | null = null;

  const ensureListener = async () => {
    if (!isTauriRuntime() || unlisten) return;
    unlisten = await onUpdateDownloadProgress((payload) => {
      update((s) => ({
        ...s,
        progress: payload,
        downloading: payload.status === 'downloading' || payload.status === 'verifying' || payload.status === 'launching',
        lastMessage: payload.status === 'completed' ? payload.message : s.lastMessage,
        error: payload.status === 'failed' ? payload.message : s.error
      }));
    });
  };

  const check = async (options?: { repoOverride?: string; manual?: boolean }): Promise<UpdateCheckResult | null> => {
    const manual = options?.manual ?? false;
    update((s) => ({ ...s, checking: true, error: null, lastMessage: null }));

    if (!isTauriRuntime()) {
      update((s) => ({
        ...s,
        checking: false,
        lastMessage: manual ? 'Проверка обновлений доступна в настольной версии приложения.' : null
      }));
      return null;
    }

    try {
      await ensureListener();
      const info = await checkForUpdates(options?.repoOverride, manual);
      update((s) => ({
        ...s,
        checking: false,
        updateInfo: info,
        bannerDismissed: manual ? false : s.bannerDismissed,
        lastMessage:
          manual && !info.has_update
            ? `У вас установлена актуальная версия v${info.current_version}.`
            : s.lastMessage
      }));
      return info;
    } catch (err: unknown) {
      update((s) => ({
        ...s,
        checking: false,
        error: manual ? formatErrorMessage(err) : null
      }));
      return null;
    }
  };

  const startUpdate = async (): Promise<void> => {
    const current = get(store);
    const info = current.updateInfo;
    if (!info || !info.asset) {
      if (info?.release_url) {
        await openReleasePage();
      }
      return;
    }

    if (!isTauriRuntime()) {
      update((s) => ({
        ...s,
        error: 'Автоскачивание установщика доступно только в настольном приложении.'
      }));
      return;
    }

    try {
      await ensureListener();
      update((s) => ({
        ...s,
        downloading: true,
        error: null,
        lastMessage: null,
        progress: {
          status: 'downloading',
          percent: 0,
          downloaded_bytes: 0,
          total_bytes: info.asset?.size_bytes || 0,
          message: `Подготовка загрузки ${info.asset?.name}...`,
          file_path: null
        }
      }));
      const msg = await downloadAndLaunchUpdate(info.asset);
      update((s) => ({
        ...s,
        downloading: false,
        lastMessage: msg
      }));
    } catch (err: unknown) {
      const msg = formatErrorMessage(err);
      update((s) => ({
        ...s,
        downloading: false,
        error: msg.includes('Отменено') ? null : msg
      }));
    }
  };

  const cancelDownload = async (): Promise<void> => {
    if (!isTauriRuntime()) return;
    try {
      await cancelUpdateDownload();
    } catch {
      // ignore cancel errors
    }
  };

  const skipVersion = async (): Promise<void> => {
    const ver = get(store).updateInfo?.latest_version;
    if (!ver) return;
    if (isTauriRuntime()) {
      try {
        await skipUpdateVersion(ver);
      } catch {
        // ignore persistence errors
      }
    }
    update((s) => ({
      ...s,
      bannerDismissed: true,
      updateInfo: s.updateInfo ? { ...s.updateInfo, skipped: true } : null
    }));
  };

  const dismissBanner = () => update((s) => ({ ...s, bannerDismissed: true }));
  const reopenBanner = () => update((s) => ({ ...s, bannerDismissed: false }));

  const openReleasePage = async (overrideUrl?: string): Promise<void> => {
    const url = overrideUrl || get(store).updateInfo?.release_url;
    if (!url) return;
    if (isTauriRuntime()) {
      try {
        await openExternalUrl(url);
      } catch (err: unknown) {
        update((s) => ({ ...s, error: formatErrorMessage(err) }));
      }
    }
  };

  const cleanup = () => {
    if (unlisten) {
      unlisten();
      unlisten = null;
    }
  };

  return {
    subscribe,
    check,
    startUpdate,
    cancelDownload,
    skipVersion,
    dismissBanner,
    reopenBanner,
    openReleasePage,
    cleanup
  };
};

export const updaterStore = createUpdaterStore();
