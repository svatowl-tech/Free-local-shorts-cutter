<!-- src/lib/components/LaunchSettingsTab.svelte -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { runtimeSettingsStore, DEFAULT_RUNTIME_SETTINGS } from '../stores/runtimeSettings';
  import { updaterStore } from '../stores/updater';
  import { openFolder, type ComputeBackend, type RuntimeSettings } from '../ipc';
  import { isTauriRuntime } from '../utils/path';
  import {
    Cpu,
    FolderOpen,
    RefreshCw,
    Save,
    RotateCcw,
    CheckCircle2,
    AlertCircle,
    Download,
    ExternalLink,
    Loader2,
    ArrowLeft
  } from '@lucide/svelte';

  export let embedded: boolean = false;
  export let onBack: () => void = () => {};
  export let onOpenModelManager: () => void = () => {};

  let draft: RuntimeSettings = { ...DEFAULT_RUNTIME_SETTINGS };
  let initialized = false;
  let savedToast = false;
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let flagValidationError: string | null = null;

  onMount(async () => {
    const loaded = await runtimeSettingsStore.load();
    draft = { ...DEFAULT_RUNTIME_SETTINGS, ...loaded };
    initialized = true;
  });

  function validateExtraFlags(raw: string): string | null {
    if (!raw.trim()) return null;
    if (/[;|&`$><\r\n]/.test(raw)) {
      return 'Запрещены символы ; | & ` $ < > и переводы строк.';
    }
    const singleQuotes = (raw.match(/'/g) || []).length;
    const doubleQuotes = (raw.match(/"/g) || []).length;
    if (singleQuotes % 2 !== 0 || doubleQuotes % 2 !== 0) {
      return 'Проверьте парность кавычек в дополнительных аргументах.';
    }
    return null;
  }

  $: flagValidationError = validateExtraFlags(draft.extra_llama_args || '');

  $: isDirty =
    initialized &&
    JSON.stringify(draft) !== JSON.stringify($runtimeSettingsStore.settings);

  const backendOptions: { id: ComputeBackend; title: string; hint: string }[] = [
    { id: 'auto', title: 'Авто', hint: 'Автоматический выбор (GPU при наличии)' },
    { id: 'cpu', title: 'CPU', hint: 'Только процессор (скрыть CUDA/Vulkan)' },
    { id: 'cuda', title: 'CUDA', hint: 'Видеокарты NVIDIA' },
    { id: 'vulkan', title: 'Vulkan', hint: 'AMD / Intel / универсальный GPU' }
  ];

  const contextPresets = [2048, 4096, 8192, 16384];

  async function pickFolder(field: 'custom_models_dir' | 'custom_cache_dir' | 'custom_output_dir', title: string) {
    if (!isTauriRuntime()) return;
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const selected = await open({
        directory: true,
        multiple: false,
        title
      });
      if (typeof selected === 'string' && selected.trim()) {
        draft = { ...draft, [field]: selected.trim() };
      }
    } catch (err) {
      console.warn('Не удалось выбрать папку:', err);
    }
  }

  async function handleOpenDir(path: string | null | undefined, fallback?: string) {
    const target = path?.trim() || fallback;
    if (!target || target.includes('Рядом с исходным') || target.includes('Внутри папки проекта')) return;
    try {
      await openFolder(target);
    } catch (err) {
      console.warn('Не удалось открыть папку:', err);
    }
  }

  async function handleSave() {
    if (flagValidationError) return;
    const ok = await runtimeSettingsStore.save({
      ...draft,
      gpu_layers: draft.compute_backend === 'cpu' ? 0 : Math.max(0, Math.min(99, Number(draft.gpu_layers) || 0)),
      cpu_threads: Math.max(0, Math.min(128, Number(draft.cpu_threads) || 0)),
      context_size: Math.max(1024, Math.min(32768, Number(draft.context_size) || 4096))
    });
    if (ok) {
      draft = { ...$runtimeSettingsStore.settings };
      savedToast = true;
      if (toastTimer) clearTimeout(toastTimer);
      toastTimer = setTimeout(() => (savedToast = false), 2500);
    }
  }

  async function handleReset() {
    const defaults = await runtimeSettingsStore.reset();
    draft = { ...DEFAULT_RUNTIME_SETTINGS, ...defaults };
    savedToast = true;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (savedToast = false), 2500);
  }

  async function handleCheckUpdates() {
    await updaterStore.check({
      repoOverride: draft.github_repo,
      manual: true
    });
  }

  $: cores = $runtimeSettingsStore.defaults?.cpu_logical_cores || 8;
  $: updateInfo = $updaterStore.updateInfo;
</script>

<div class="w-full {embedded ? 'space-y-4' : 'max-w-[1400px] mx-auto space-y-6 pb-8'}">
  {#if !embedded}
    <!-- Section Header -->
    <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-3 border-b border-[rgba(226,226,224,0.1)] pb-4">
      <div class="space-y-1">
        <div class="label-mono">Оборудование, хранение данных и обновления</div>
        <h2 class="font-syne text-xl font-extrabold text-[#e2e2e4]">Настройки запуска</h2>
      </div>
      <div class="flex items-center gap-2">
        <button
          type="button"
          on:click={onOpenModelManager}
          class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.15)] bg-[#16161a] hover:border-[#5865f2] text-[#e2e2e4] text-[10px] font-mono cursor-pointer"
        >
          Модели ИИ
        </button>
        <button
          type="button"
          on:click={onBack}
          class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.15)] bg-transparent hover:bg-[#16161a] text-[rgba(226,226,224,0.8)] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer"
        >
          <ArrowLeft class="h-3.5 w-3.5" />
          <span>К нарезке</span>
        </button>
      </div>
    </div>
  {/if}

  {#if $runtimeSettingsStore.error}
    <div class="p-3.5 bg-red-950/20 border-l-[3px] border-red-500 rounded-[2px] flex items-start justify-between gap-3">
      <div class="flex items-start gap-2.5 text-xs font-mono text-red-300">
        <AlertCircle class="h-4 w-4 text-red-400 shrink-0 mt-0.5" />
        <span>{$runtimeSettingsStore.error}</span>
      </div>
      <button
        type="button"
        on:click={() => runtimeSettingsStore.clearError()}
        class="text-[10px] font-mono text-red-300/70 hover:text-white cursor-pointer"
      >
        Скрыть
      </button>
    </div>
  {/if}

  <div class="grid grid-cols-1 xl:grid-cols-2 gap-6 items-start">
    <!-- Left Column: Compute & Engine Args -->
    <section class="panel p-5 sm:p-6 space-y-5">
      <div class="flex items-center gap-2.5 border-b border-[rgba(226,226,224,0.08)] pb-3">
        <Cpu class="h-4 w-4 text-[#5865f2]" />
        <h3 class="panel-title text-sm">Ускорение и параметры моделей</h3>
      </div>

      <!-- Compute Backend Selector -->
      <div class="space-y-2">
        <div class="label-mono">Режим вычислений</div>
        <div class="grid grid-cols-2 sm:grid-cols-4 gap-2">
          {#each backendOptions as opt (opt.id)}
            <button
              type="button"
              on:click={() => {
                draft = {
                  ...draft,
                  compute_backend: opt.id,
                  gpu_layers: opt.id === 'cpu' ? 0 : (draft.gpu_layers === 0 ? 99 : draft.gpu_layers)
                };
              }}
              class="p-2.5 rounded-[2px] border text-left transition-colors cursor-pointer {draft.compute_backend === opt.id
                ? 'bg-[#5865f2]/20 border-[#5865f2] text-white'
                : 'bg-[#0c0c0e] border-[rgba(226,226,224,0.12)] text-[rgba(226,226,224,0.7)] hover:border-[rgba(226,226,224,0.3)]'}"
              title={opt.hint}
            >
              <div class="font-mono text-xs font-bold">{opt.title}</div>
              <div class="text-[9px] font-mono opacity-65 mt-0.5 leading-tight">{opt.hint}</div>
            </button>
          {/each}
        </div>
      </div>

      <!-- GPU Layers -->
      <div class="space-y-2">
        <div class="flex items-center justify-between gap-2">
          <label for="gpu-layers" class="label-mono">Слои на GPU (-ngl)</label>
          <div class="flex items-center gap-2">
            <span class="font-mono text-xs font-bold text-[#828cf8]">
              {draft.compute_backend === 'cpu' ? 0 : draft.gpu_layers}
            </span>
            <button
              type="button"
              disabled={draft.compute_backend === 'cpu'}
              on:click={() => (draft = { ...draft, gpu_layers: 99 })}
              class="text-[9px] font-mono px-1.5 py-0.5 rounded-[2px] border border-[rgba(226,226,224,0.15)] text-[rgba(226,226,224,0.7)] hover:text-white cursor-pointer disabled:opacity-40"
            >
              Макс (99)
            </button>
          </div>
        </div>
        <input
          id="gpu-layers"
          type="range"
          min="0"
          max="99"
          step="1"
          disabled={draft.compute_backend === 'cpu'}
          bind:value={draft.gpu_layers}
          class="w-full accent-[#5865f2] cursor-pointer disabled:opacity-40"
        />
        <p class="text-[10px] font-mono text-[rgba(226,226,224,0.5)]">
          Если видеопамяти не хватает, уменьшите значение (например, 16–32). В режиме CPU используется 0.
        </p>
      </div>

      <!-- CPU Threads & Context Window -->
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
        <div class="space-y-1.5">
          <label for="cpu-threads" class="label-mono">
            Потоки CPU (-t)
          </label>
          <input
            id="cpu-threads"
            type="number"
            min="0"
            max="128"
            bind:value={draft.cpu_threads}
            class="w-full bg-[#0c0c0e] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-3 py-2 text-xs font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
          />
          <p class="text-[10px] font-mono text-[rgba(226,226,224,0.45)]">
            0 = авто (обнаружено логических ядер: {cores}).
          </p>
        </div>

        <div class="space-y-1.5">
          <label for="ctx-size" class="label-mono">
            Контекст моделей (-c)
          </label>
          <div class="flex gap-1.5">
            {#each contextPresets as ctx (ctx)}
              <button
                type="button"
                on:click={() => (draft = { ...draft, context_size: ctx })}
                class="flex-1 py-2 rounded-[2px] border text-[10px] font-mono cursor-pointer transition-colors {draft.context_size === ctx
                  ? 'bg-[#5865f2] border-[#5865f2] text-white font-bold'
                  : 'bg-[#0c0c0e] border-[rgba(226,226,224,0.14)] text-[rgba(226,226,224,0.7)] hover:text-white'}"
              >
                {ctx}
              </button>
            {/each}
          </div>
          <input
            id="ctx-size"
            type="number"
            min="1024"
            max="32768"
            step="512"
            bind:value={draft.context_size}
            class="w-full bg-[#0c0c0e] border border-[rgba(226,226,224,0.12)] rounded-[2px] px-3 py-1.5 text-[11px] font-mono text-[rgba(226,226,224,0.85)] focus:border-[#5865f2] focus:outline-none"
          />
        </div>
      </div>

      <!-- Extra llama.cpp args -->
      <div class="space-y-1.5">
        <label for="extra-llama-args" class="label-mono">Дополнительные флаги llama</label>
        <input
          id="extra-llama-args"
          type="text"
          bind:value={draft.extra_llama_args}
          placeholder="--flash-attn --batch-size 512"
          class="w-full bg-[#0c0c0e] border {flagValidationError ? 'border-red-500' : 'border-[rgba(226,226,224,0.15)]'} rounded-[2px] px-3 py-2 text-xs font-mono text-[#e2e2e4] placeholder:text-[rgba(226,226,224,0.3)] focus:border-[#5865f2] focus:outline-none"
        />
        {#if flagValidationError}
          <p class="text-[10px] font-mono text-red-400">{flagValidationError}</p>
        {:else}
          <p class="text-[10px] font-mono text-[rgba(226,226,224,0.45)]">
            Передаются напрямую в llama-cli и llama-vision без shell (например: --flash-attn -b 512).
          </p>
        {/if}
      </div>
    </section>

    <!-- Right Column: Folders & GitHub Updates -->
    <div class="space-y-6">
      <!-- Storage Directories -->
      <section class="panel p-5 sm:p-6 space-y-4">
        <div class="flex items-center gap-2.5 border-b border-[rgba(226,226,224,0.08)] pb-3">
          <FolderOpen class="h-4 w-4 text-[#5865f2]" />
          <h3 class="panel-title text-sm">Рабочие папки</h3>
        </div>

        <!-- Models Dir -->
        <div class="space-y-1.5">
          <label for="models-dir" class="label-mono">Папка моделей ИИ</label>
          <div class="flex gap-2">
            <input
              id="models-dir"
              type="text"
              value={draft.custom_models_dir || ''}
              on:input={(e) => (draft = { ...draft, custom_models_dir: (e.currentTarget as HTMLInputElement).value || null })}
              placeholder={$runtimeSettingsStore.defaults?.models_dir || 'По умолчанию (AppData/models)'}
              class="flex-1 min-w-0 bg-[#0c0c0e] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-3 py-2 text-[11px] font-mono text-[#e2e2e4] placeholder:text-[rgba(226,226,224,0.35)] focus:border-[#5865f2] focus:outline-none"
            />
            <button
              type="button"
              on:click={() => pickFolder('custom_models_dir', 'Выберите папку для моделей ИИ')}
              class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.15)] bg-[#0c0c0e] hover:border-[#5865f2] text-[10px] font-mono text-[#e2e2e4] cursor-pointer shrink-0"
            >
              Выбрать…
            </button>
            <button
              type="button"
              on:click={() => handleOpenDir(draft.custom_models_dir, $runtimeSettingsStore.defaults?.models_dir)}
              class="btn py-2 px-2.5 rounded-[2px] border border-[rgba(226,226,224,0.12)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.7)] cursor-pointer shrink-0"
              title="Открыть папку"
            >
              <FolderOpen class="h-3.5 w-3.5" />
            </button>
          </div>
          {#if draft.custom_models_dir}
            <button
              type="button"
              on:click={() => (draft = { ...draft, custom_models_dir: null })}
              class="text-[10px] font-mono text-[rgba(226,226,224,0.5)] hover:text-white cursor-pointer"
            >
              Сбросить на папку по умолчанию
            </button>
          {/if}
        </div>

        <!-- Cache Dir -->
        <div class="space-y-1.5">
          <label for="cache-dir" class="label-mono">Папка кэша проектов</label>
          <div class="flex gap-2">
            <input
              id="cache-dir"
              type="text"
              value={draft.custom_cache_dir || ''}
              on:input={(e) => (draft = { ...draft, custom_cache_dir: (e.currentTarget as HTMLInputElement).value || null })}
              placeholder={$runtimeSettingsStore.defaults?.cache_dir || 'Рядом с исходным видео'}
              class="flex-1 min-w-0 bg-[#0c0c0e] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-3 py-2 text-[11px] font-mono text-[#e2e2e4] placeholder:text-[rgba(226,226,224,0.35)] focus:border-[#5865f2] focus:outline-none"
            />
            <button
              type="button"
              on:click={() => pickFolder('custom_cache_dir', 'Выберите папку для кэша проектов')}
              class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.15)] bg-[#0c0c0e] hover:border-[#5865f2] text-[10px] font-mono text-[#e2e2e4] cursor-pointer shrink-0"
            >
              Выбрать…
            </button>
            {#if draft.custom_cache_dir}
              <button
                type="button"
                on:click={() => handleOpenDir(draft.custom_cache_dir)}
                class="btn py-2 px-2.5 rounded-[2px] border border-[rgba(226,226,224,0.12)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.7)] cursor-pointer shrink-0"
                title="Открыть папку"
              >
                <FolderOpen class="h-3.5 w-3.5" />
              </button>
            {/if}
          </div>
          {#if draft.custom_cache_dir}
            <button
              type="button"
              on:click={() => (draft = { ...draft, custom_cache_dir: null })}
              class="text-[10px] font-mono text-[rgba(226,226,224,0.5)] hover:text-white cursor-pointer"
            >
              Сбросить на папку по умолчанию
            </button>
          {/if}
        </div>

        <!-- Output Dir -->
        <div class="space-y-1.5">
          <label for="output-dir" class="label-mono">Папка готовых клипов</label>
          <div class="flex gap-2">
            <input
              id="output-dir"
              type="text"
              value={draft.custom_output_dir || ''}
              on:input={(e) => (draft = { ...draft, custom_output_dir: (e.currentTarget as HTMLInputElement).value || null })}
              placeholder={$runtimeSettingsStore.defaults?.output_dir || 'Внутри папки проекта (Готовые клипы)'}
              class="flex-1 min-w-0 bg-[#0c0c0e] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-3 py-2 text-[11px] font-mono text-[#e2e2e4] placeholder:text-[rgba(226,226,224,0.35)] focus:border-[#5865f2] focus:outline-none"
            />
            <button
              type="button"
              on:click={() => pickFolder('custom_output_dir', 'Выберите папку для сохранения готовых клипов')}
              class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.15)] bg-[#0c0c0e] hover:border-[#5865f2] text-[10px] font-mono text-[#e2e2e4] cursor-pointer shrink-0"
            >
              Выбрать…
            </button>
            {#if draft.custom_output_dir}
              <button
                type="button"
                on:click={() => handleOpenDir(draft.custom_output_dir)}
                class="btn py-2 px-2.5 rounded-[2px] border border-[rgba(226,226,224,0.12)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.7)] cursor-pointer shrink-0"
                title="Открыть папку"
              >
                <FolderOpen class="h-3.5 w-3.5" />
              </button>
            {/if}
          </div>
          {#if draft.custom_output_dir}
            <button
              type="button"
              on:click={() => (draft = { ...draft, custom_output_dir: null })}
              class="text-[10px] font-mono text-[rgba(226,226,224,0.5)] hover:text-white cursor-pointer"
            >
              Сбросить на папку по умолчанию
            </button>
          {/if}
        </div>
      </section>

      <!-- GitHub Auto-Update Section -->
      <section class="panel p-5 sm:p-6 space-y-4">
        <div class="flex items-center justify-between gap-2 border-b border-[rgba(226,226,224,0.08)] pb-3">
          <div class="flex items-center gap-2.5">
            <RefreshCw class="h-4 w-4 text-[#5865f2]" />
            <h3 class="panel-title text-sm">Обновления с GitHub</h3>
          </div>
          <span class="font-mono text-[10px] px-2 py-0.5 rounded-[2px] bg-[#0c0c0e] border border-[rgba(226,226,224,0.12)] text-[#828cf8]">
            Текущая: v{updateInfo?.current_version || '2.3.0'}
          </span>
        </div>

        <label class="flex items-center gap-2.5 cursor-pointer select-none">
          <input
            type="checkbox"
            bind:checked={draft.auto_check_updates}
            class="accent-[#5865f2] w-4 h-4 cursor-pointer"
          />
          <span class="text-xs font-mono text-[#e2e2e4]">
            Автоматически проверять новые релизы при запуске
          </span>
        </label>

        <div class="space-y-1.5">
          <label for="gh-repo" class="label-mono">Репозиторий GitHub (owner/repo)</label>
          <input
            id="gh-repo"
            type="text"
            bind:value={draft.github_repo}
            placeholder="svatowl-tech/Free-local-shorts-cutter"
            class="w-full bg-[#0c0c0e] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-3 py-2 text-xs font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
          />
        </div>

        <div class="flex flex-wrap items-center gap-2 pt-1">
          <button
            type="button"
            disabled={$updaterStore.checking}
            on:click={handleCheckUpdates}
            class="btn py-2 px-3.5 rounded-[2px] border border-[rgba(226,226,224,0.18)] bg-[#0c0c0e] hover:border-[#5865f2] text-[#e2e2e4] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
          >
            {#if $updaterStore.checking}
              <Loader2 class="h-3.5 w-3.5 animate-spin" />
            {:else}
              <RefreshCw class="h-3.5 w-3.5" />
            {/if}
            <span>Проверить сейчас</span>
          </button>

          {#if updateInfo?.has_update && updateInfo.asset}
            <button
              type="button"
              disabled={$updaterStore.downloading}
              on:click={() => updaterStore.startUpdate()}
              class="btn btn-primary py-2 px-3.5 rounded-[2px] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
            >
              <Download class="h-3.5 w-3.5" />
              <span>Обновить до v{updateInfo.latest_version}</span>
            </button>
          {/if}

          <button
            type="button"
            on:click={() => updaterStore.openReleasePage(updateInfo?.release_url || `https://github.com/${(draft.github_repo || 'svatowl-tech/Free-local-shorts-cutter').trim().replace(/^https?:\/\/github\.com\//i, '').replace(/\/+$/, '')}/releases`)}
            class="btn py-2 px-3 rounded-[2px] text-[10px] font-mono text-[rgba(226,226,224,0.7)] hover:text-white flex items-center gap-1 cursor-pointer"
          >
            <ExternalLink class="h-3 w-3" />
            <span>Релизы</span>
          </button>
        </div>

        {#if $updaterStore.error}
          <p class="text-[11px] font-mono text-red-400">{$updaterStore.error}</p>
        {:else if $updaterStore.lastMessage}
          <p class="text-[11px] font-mono text-[#23c55e]">{$updaterStore.lastMessage}</p>
        {:else if updateInfo?.has_update}
          <p class="text-[11px] font-mono text-[#828cf8]">
            Доступна версия v{updateInfo.latest_version}{updateInfo.asset ? ` (${updateInfo.asset.name})` : ''}.
          </p>
        {/if}
      </section>
    </div>
  </div>

  <!-- Sticky Action Bar -->
  <div class="panel px-4 py-3 flex flex-wrap items-center justify-between gap-3 {embedded ? 'sticky bottom-0 z-20 bg-[#16161a] border-t border-[rgba(226,226,224,0.15)] shadow-md' : 'sticky bottom-4 z-20 border-[rgba(226,226,224,0.16)] bg-[#16161a]/95 backdrop-blur-md'}">
    <div class="flex items-center gap-2 text-xs font-mono">
      {#if savedToast}
        <span class="text-[#23c55e] flex items-center gap-1.5">
          <CheckCircle2 class="h-4 w-4" />
          Настройки сохранены
        </span>
      {:else if isDirty}
        <span class="text-[#f59e0b]">Есть несохранённые изменения</span>
      {:else}
        <span class="text-[rgba(226,226,224,0.5)]">Все параметры применены</span>
      {/if}
    </div>

    <div class="flex items-center gap-2">
      <button
        type="button"
        on:click={handleReset}
        disabled={$runtimeSettingsStore.saving}
        class="btn py-2 px-3.5 rounded-[2px] border border-[rgba(226,226,224,0.16)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.75)] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
      >
        <RotateCcw class="h-3.5 w-3.5" />
        <span>Сбросить</span>
      </button>
      <button
        type="button"
        on:click={handleSave}
        disabled={$runtimeSettingsStore.saving || Boolean(flagValidationError)}
        class="btn btn-primary py-2 px-5 rounded-[2px] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
      >
        {#if $runtimeSettingsStore.saving}
          <Loader2 class="h-3.5 w-3.5 animate-spin" />
        {:else}
          <Save class="h-3.5 w-3.5" />
        {/if}
        <span>Сохранить настройки</span>
      </button>
    </div>
  </div>
</div>
