<!-- src/lib/components/ModelDownloader.svelte -->
<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { modelsStore } from '../stores/models';
  import { pipelineStore } from '../stores/pipeline';
  import type { ModelInfo } from '../ipc';
  import LaunchSettingsTab from './LaunchSettingsTab.svelte';
  import { updaterStore } from '../stores/updater';
  import { 
    Download, 
    CheckCircle, 
    AlertCircle, 
    Loader2, 
    RefreshCw, 
    Check,
    Trash2,
    X,
    Plus,
    FolderOpen,
    Unlink,
    Sparkles
  } from '@lucide/svelte';
  import { isTauriRuntime } from '../utils/path';

  export let initialTab: 'all' | 'whisper' | 'llm' | 'vision' | 'custom' | 'updater' = 'all';
  export let onClose: () => void = () => {};

  let activeTab: 'all' | 'whisper' | 'llm' | 'vision' | 'custom' | 'updater' = initialTab;
  $: if (initialTab) {
    activeTab = initialTab;
  }
  let showAddCustom = false;
  let customCategory: 'whisper' | 'llm' | 'vision' = 'llm';
  let customName = '';
  let customFilePath = '';
  let customMmprojPath = '';
  let customFormError: string | null = null;
  let addingCustom = false;

  function formatBytes(bytes: number): string {
    if (!bytes || bytes === 0) return '0 B';
    const k = 1024;
    const sizes = ['B', 'KB', 'MB', 'GB'];
    const i = Math.floor(Math.log(bytes) / Math.log(k));
    return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i];
  }

  function formatSizeMb(sizeMb: number): string {
    if (sizeMb >= 1000) {
      return `${(sizeMb / 1000).toFixed(2)} ГБ`;
    }
    return `${Math.round(sizeMb)} МБ`;
  }

  function isModelSelected(model: ModelInfo, config: typeof $pipelineStore.config): boolean {
    if (model.category === 'whisper') {
      return Boolean(
        config.asr_model_path &&
          (config.asr_model_path.includes(model.filename) ||
            (model.local_path && config.asr_model_path === model.local_path))
      );
    }
    if (model.category === 'llm') {
      return Boolean(
        config.text_model_name &&
          (config.text_model_name.includes(model.filename) ||
            (model.local_path && config.text_model_name === model.local_path))
      );
    }
    if (model.category === 'vision') {
      return Boolean(
        config.vision_model_path &&
          (config.vision_model_path.includes(model.filename) ||
            (model.local_path && config.vision_model_path === model.local_path))
      );
    }
    return false;
  }

  function getCategoryBadge(category: string): { label: string; colorClass: string } {
    if (category === 'whisper') {
      return { label: 'РЕЧЬ', colorClass: 'text-[#38bdf8] bg-[#38bdf8]/10 border-[#38bdf8]/30' };
    }
    if (category === 'llm') {
      return { label: 'ДИАЛОГИ', colorClass: 'text-[#a855f7] bg-[#a855f7]/10 border-[#a855f7]/30' };
    }
    return { label: 'КАДРЫ', colorClass: 'text-[#f59e0b] bg-[#f59e0b]/10 border-[#f59e0b]/30' };
  }

  onMount(() => {
    modelsStore.init();
  });

  onDestroy(() => {
    modelsStore.cleanup();
  });

  function handleDownload(modelId: string) {
    modelsStore.startDownload(modelId);
  }

  function handleCancelDownload(modelId: string) {
    modelsStore.cancelDownload(modelId);
  }

  function handleDelete(modelId: string) {
    modelsStore.removeModel(modelId);
  }

  function handleSelect(model: ModelInfo) {
    modelsStore.selectModel(model);
  }

  function handleRefresh() {
    modelsStore.init();
  }

  async function pickCustomFile(target: 'model' | 'mmproj') {
    customFormError = null;
    if (!isTauriRuntime()) {
      customFormError = 'Системный выбор файла доступен в настольной версии. Можно указать путь вручную для предпросмотра.';
      return;
    }
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const extensions =
        target === 'mmproj'
          ? ['gguf']
          : customCategory === 'whisper'
            ? ['bin', 'gguf']
            : ['gguf'];
      const selected = await open({
        multiple: false,
        directory: false,
        title: target === 'mmproj' ? 'Выберите файл проектора mmproj (.gguf)' : 'Выберите файл модели ИИ',
        filters: [{ name: 'Модели ИИ', extensions }]
      });
      if (typeof selected === 'string' && selected.trim()) {
        if (target === 'mmproj') {
          customMmprojPath = selected.trim();
        } else {
          customFilePath = selected.trim();
          if (!customName.trim()) {
            const parts = selected.split(/[\\/]/);
            const fname = parts[parts.length - 1] || '';
            customName = fname.replace(/\.(gguf|bin)$/i, '');
          }
        }
      }
    } catch (err) {
      customFormError = String(err);
    }
  }

  async function handleAddCustomModel() {
    customFormError = null;
    if (!customFilePath.trim()) {
      customFormError = 'Укажите путь к файлу модели.';
      return;
    }
    addingCustom = true;
    const added = await modelsStore.addCustom({
      name: customName.trim(),
      category: customCategory,
      filePath: customFilePath.trim(),
      mmprojPath: customCategory === 'vision' ? (customMmprojPath.trim() || null) : null
    });
    addingCustom = false;
    if (added) {
      customName = '';
      customFilePath = '';
      customMmprojPath = '';
      showAddCustom = false;
      activeTab = 'custom';
    } else if ($modelsStore.error) {
      customFormError = $modelsStore.error;
    }
  }

  $: filteredModels = $modelsStore.models.filter(m =>
    activeTab === 'all' ? true : activeTab === 'custom' ? Boolean(m.is_custom) : m.category === activeTab
  );
  $: customCount = $modelsStore.models.filter(m => m.is_custom).length;
  $: installedCount = $modelsStore.models.filter(m => m.exists).length;
</script>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_noninteractive_element_interactions a11y_interactive_supports_focus -->
<div 
  class="fixed inset-0 bg-[#0c0c0e]/80 backdrop-blur-sm flex items-center justify-center z-50 p-4" 
  on:click|self={onClose} 
  role="dialog" 
  aria-modal="true" 
  aria-label="Менеджер моделей"
  tabindex="0"
>
  <div class="panel w-full max-w-4xl overflow-hidden shadow-2xl flex flex-col max-h-[90vh] bg-[#16161a] border border-[rgba(226,226,224,0.15)] rounded-[4px]">
    
    <!-- Modal Header -->
    <div class="p-5 sm:p-6 border-b border-[rgba(226,226,224,0.1)] bg-[#0c0c0e]/40 flex items-center justify-between gap-4">
      <div class="flex items-center gap-3">
        <div class="w-10 h-10 bg-[#5865f2] rounded-[4px] flex items-center justify-center text-white shrink-0">
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <rect x="4" y="4" width="16" height="16" rx="2"/>
            <rect x="8" y="8" width="8" height="8" rx="1"/>
            <path d="M12 2v2M12 20v2M2 12h2M20 12h2"/>
          </svg>
        </div>
        <div>
          <div class="label-mono">
            {activeTab === 'updater'
              ? 'Оборудование, рабочие папки и автообновление'
              : 'Локальная работа без подписок и API-ключей'}
          </div>
          <h2 class="panel-title text-sm">
            {activeTab === 'updater'
              ? 'Автообновление и параметры запуска'
              : `Библиотека моделей (${installedCount} установлено)`}
          </h2>
        </div>
      </div>
      
      <div class="flex items-center gap-2">
        {#if activeTab !== 'updater'}
          <button 
            type="button"
            on:click={handleRefresh}
            class="btn py-1.5 px-3 border border-[rgba(226,226,224,0.15)] bg-transparent text-[rgba(226,226,224,0.7)] hover:text-[#e2e2e4] text-[10px] flex items-center gap-1.5 cursor-pointer rounded-[2px]"
            title="Обновить статусы файлов на диске"
          >
            <RefreshCw class="h-3 w-3 {$modelsStore.loading ? 'animate-spin' : ''}" />
            <span>ОБНОВИТЬ</span>
          </button>
        {/if}
        <button 
          type="button"
          on:click={onClose}
          class="p-1.5 text-[rgba(226,226,224,0.5)] hover:text-[#e2e2e4] cursor-pointer"
          aria-label="Закрыть"
        >
          <X class="h-5 w-5" />
        </button>
      </div>
    </div>

    <!-- Category Filter Tabs -->
    <div class="px-6 pt-4 pb-3 border-b border-[rgba(226,226,224,0.08)] bg-[#0c0c0e]/20 flex flex-wrap gap-2 items-center">
      <button
        type="button"
        on:click={() => (activeTab = 'all')}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors {activeTab === 'all'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        Все ({$modelsStore.models.length})
      </button>
      <button
        type="button"
        on:click={() => (activeTab = 'whisper')}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors {activeTab === 'whisper'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        Речь ({$modelsStore.models.filter(m => m.category === 'whisper').length})
      </button>
      <button
        type="button"
        on:click={() => (activeTab = 'llm')}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors {activeTab === 'llm'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        Диалоги ({$modelsStore.models.filter(m => m.category === 'llm').length})
      </button>
      <button
        type="button"
        on:click={() => (activeTab = 'vision')}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors {activeTab === 'vision'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        Кадры ({$modelsStore.models.filter(m => m.category === 'vision').length})
      </button>
      <button
        type="button"
        on:click={() => (activeTab = 'custom')}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors {activeTab === 'custom'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        Мои ({customCount})
      </button>

      <!-- Auto-Update & Launch Settings Tab -->
      <button
        type="button"
        on:click={() => { activeTab = 'updater'; showAddCustom = false; }}
        class="font-mono text-[11px] px-3 py-1.5 rounded-[2px] border cursor-pointer transition-colors flex items-center gap-1.5 {activeTab === 'updater'
          ? 'bg-[#5865f2] text-white border-[#5865f2] font-bold'
          : 'bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] border-[rgba(226,226,224,0.12)] hover:text-[#e2e2e4]'}"
      >
        <Sparkles class="h-3 w-3" />
        <span>Автообновление и запуск</span>
        {#if $updaterStore.updateInfo?.has_update}
          <span class="w-1.5 h-1.5 rounded-full bg-[#38bdf8] animate-pulse"></span>
        {/if}
      </button>

      {#if activeTab !== 'updater'}
        <button
          type="button"
          on:click={() => (showAddCustom = !showAddCustom)}
          class="ml-auto font-mono text-[11px] px-3 py-1.5 rounded-[2px] border border-[#5865f2]/60 bg-[#5865f2]/15 hover:bg-[#5865f2] text-[#e2e2e4] hover:text-white flex items-center gap-1.5 cursor-pointer transition-colors"
        >
          <Plus class="h-3.5 w-3.5" />
          <span>Добавить свою</span>
        </button>
      {/if}
    </div>

    <!-- Content -->
    <div class="p-6 overflow-y-auto space-y-4 flex-1">
      {#if activeTab === 'updater'}
        <LaunchSettingsTab embedded={true} />
      {:else}
      
      {#if $modelsStore.error}
        <div class="p-4 bg-red-950/20 border-l-2 border-red-500 rounded-[2px] flex items-start gap-3">
          <AlertCircle class="h-4 w-4 text-red-400 shrink-0 mt-0.5" />
          <div class="text-xs font-mono">
            <div class="font-bold text-red-400 uppercase">ОШИБКА РАБОТЫ С МОДЕЛЯМИ</div>
            <p class="text-[rgba(226,226,224,0.7)] mt-1">{$modelsStore.error}</p>
          </div>
        </div>
      {/if}

      {#if showAddCustom}
        <div class="bg-[#0c0c0e] border border-[#5865f2]/50 rounded-[4px] p-4 space-y-3">
          <div class="flex items-center justify-between gap-2">
            <span class="font-syne text-xs font-bold text-[#e2e2e4]">Подключение своей локальной модели</span>
            <button
              type="button"
              on:click={() => (showAddCustom = false)}
              class="text-[rgba(226,226,224,0.5)] hover:text-white cursor-pointer"
              aria-label="Свернуть форму"
            >
              <X class="h-4 w-4" />
            </button>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div class="space-y-1">
              <label for="custom-model-cat" class="label-mono">Категория</label>
              <select
                id="custom-model-cat"
                bind:value={customCategory}
                class="w-full bg-[#16161a] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-2.5 py-2 text-xs font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
              >
                <option value="whisper">Распознавание речи (Whisper .bin / .gguf)</option>
                <option value="llm">Анализ диалогов (LLM .gguf)</option>
                <option value="vision">Анализ кадров (Vision .gguf + mmproj)</option>
              </select>
            </div>
            <div class="space-y-1">
              <label for="custom-model-name" class="label-mono">Название (необязательно)</label>
              <input
                id="custom-model-name"
                type="text"
                bind:value={customName}
                placeholder="Например: My Qwen 7B Q4"
                class="w-full bg-[#16161a] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-2.5 py-2 text-xs font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
              />
            </div>
          </div>

          <div class="space-y-1">
            <label for="custom-model-path" class="label-mono">Файл модели (регистрируется без копирования)</label>
            <div class="flex gap-2">
              <input
                id="custom-model-path"
                type="text"
                bind:value={customFilePath}
                placeholder={customCategory === 'whisper' ? 'Путь к .bin или .gguf' : 'Путь к .gguf'}
                class="flex-1 min-w-0 bg-[#16161a] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-2.5 py-2 text-[11px] font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
              />
              <button
                type="button"
                on:click={() => pickCustomFile('model')}
                class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.18)] bg-[#16161a] hover:border-[#5865f2] text-[10px] font-mono text-[#e2e2e4] flex items-center gap-1.5 cursor-pointer shrink-0"
              >
                <FolderOpen class="h-3.5 w-3.5" />
                <span>Обзор…</span>
              </button>
            </div>
          </div>

          {#if customCategory === 'vision'}
            <div class="space-y-1">
              <label for="custom-mmproj-path" class="label-mono">Проектор mmproj (.gguf, если лежит отдельно)</label>
              <div class="flex gap-2">
                <input
                  id="custom-mmproj-path"
                  type="text"
                  bind:value={customMmprojPath}
                  placeholder="Автопоиск рядом с моделью или укажите файл"
                  class="flex-1 min-w-0 bg-[#16161a] border border-[rgba(226,226,224,0.15)] rounded-[2px] px-2.5 py-2 text-[11px] font-mono text-[#e2e2e4] focus:border-[#5865f2] focus:outline-none"
                />
                <button
                  type="button"
                  on:click={() => pickCustomFile('mmproj')}
                  class="btn py-2 px-3 rounded-[2px] border border-[rgba(226,226,224,0.18)] bg-[#16161a] hover:border-[#5865f2] text-[10px] font-mono text-[#e2e2e4] flex items-center gap-1.5 cursor-pointer shrink-0"
                >
                  <FolderOpen class="h-3.5 w-3.5" />
                  <span>Обзор…</span>
                </button>
              </div>
            </div>
          {/if}

          {#if customFormError}
            <p class="text-[11px] font-mono text-red-400">{customFormError}</p>
          {/if}

          <div class="flex items-center justify-between pt-1 gap-2">
            <span class="text-[10px] font-mono text-[rgba(226,226,224,0.45)]">
              Исходный файл останется на месте — при отвязке он не удалится.
            </span>
            <button
              type="button"
              disabled={addingCustom}
              on:click={handleAddCustomModel}
              class="btn btn-primary py-2 px-4 rounded-[2px] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
            >
              {#if addingCustom}
                <Loader2 class="h-3.5 w-3.5 animate-spin" />
              {:else}
                <Plus class="h-3.5 w-3.5" />
              {/if}
              <span>Добавить модель</span>
            </button>
          </div>
        </div>
      {/if}

      <div class="info-card">
        <div class="label-mono text-[#e2e2e4] mb-1">Оптимизировано для обычных ПК и ноутбуков</div>
        Все модели бесплатны, скачиваются напрямую с Hugging Face или подключаются из любой папки на вашем диске. Работают без API-ключей и подписок.
      </div>

      <div class="space-y-3 pt-1">
        {#if $modelsStore.loading && $modelsStore.models.length === 0}
          <div class="flex flex-col items-center justify-center py-12 text-[rgba(226,226,224,0.4)] gap-2 font-mono">
            <Loader2 class="h-6 w-6 animate-spin text-[#5865f2]" />
            <span class="text-xs">Сканирование моделей...</span>
          </div>
        {:else if filteredModels.length === 0}
          <div class="bg-[#0c0c0e] border border-[rgba(226,226,224,0.1)] rounded-[4px] p-8 text-center space-y-3">
            <p class="text-xs font-mono text-[rgba(226,226,224,0.65)]">
              Пользовательские модели ещё не добавлены.
            </p>
            <button
              type="button"
              on:click={() => (showAddCustom = true)}
              class="btn btn-primary py-2 px-4 rounded-[2px] text-[10px] font-mono inline-flex items-center gap-1.5 cursor-pointer"
            >
              <Plus class="h-3.5 w-3.5" />
              <span>Добавить свою модель</span>
            </button>
          </div>
        {:else}
          {#each filteredModels as model (model.id)}
            {@const downloadState = $modelsStore.downloads[model.id]}
            {@const isDeleting = $modelsStore.deleting[model.id]}
            {@const isSelected = isModelSelected(model, $pipelineStore.config)}
            {@const badge = getCategoryBadge(model.category)}
            <div class="bg-[#0c0c0e] border {isSelected && model.exists ? 'border-[#5865f2]/60' : 'border-[rgba(226,226,224,0.1)]'} p-4 rounded-[4px] flex flex-col sm:flex-row sm:items-center justify-between gap-4 transition-colors">
              
              <!-- Info -->
              <div class="flex-1 space-y-1.5 min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="label-mono px-1.5 py-0.5 rounded-[2px] border text-[9px] font-bold {badge.colorClass}">
                    {badge.label}
                  </span>
                  {#if model.is_custom}
                    <span class="label-mono px-1.5 py-0.5 rounded-[2px] border text-[9px] font-bold text-[#23c55e] bg-[#23c55e]/10 border-[#23c55e]/30">
                      СВОЯ
                    </span>
                  {/if}
                  <h3 class="text-xs font-bold text-[#e2e2e4] font-syne">{model.name}</h3>
                  {#if model.params && !model.is_custom}
                    <span class="label-mono text-[#e2e2e4] bg-[rgba(226,226,224,0.08)] px-1.5 py-0.5 rounded-[2px]">
                      {model.params}
                    </span>
                  {/if}
                  <span class="label-mono text-[#5865f2] font-semibold bg-[#5865f2]/10 px-1.5 py-0.5 rounded-[2px]">
                    {formatSizeMb(model.size_mb + (model.mmproj_size_mb || 0))}
                  </span>
                  {#if model.exists}
                    <span class="label-mono text-[#23c55e] font-semibold bg-[#23c55e]/10 px-1.5 py-0.5 rounded-[2px] flex items-center gap-1">
                      <Check class="h-2.5 w-2.5" /> {model.is_custom ? 'Найдена' : 'Скачана'}
                    </span>
                  {:else if model.is_custom}
                    <span class="label-mono text-red-400 font-semibold bg-red-500/10 px-1.5 py-0.5 rounded-[2px]">
                      Файл не найден
                    </span>
                  {/if}
                  {#if isSelected}
                    <span class="label-mono text-white font-bold bg-[#5865f2] px-1.5 py-0.5 rounded-[2px]">
                      АКТИВНА
                    </span>
                  {/if}
                </div>
                <p class="text-xs text-[rgba(226,226,224,0.65)] leading-normal break-all" title={model.local_path || model.filename}>{model.description}</p>
              </div>

              <!-- Actions or progress -->
              <div class="sm:shrink-0 flex items-center gap-2">
                {#if downloadState && downloadState.status === 'downloading'}
                  <div class="w-full sm:w-52 space-y-1.5">
                    <div class="flex justify-between items-center text-[10px] font-mono">
                      <span class="text-[#5865f2] font-bold flex items-center gap-1">
                        <Loader2 class="h-3 w-3 animate-spin" />
                        {#if model.mmproj_filename}
                          {downloadState.progress < 65 ? 'Модель (1/2)...' : 'Компонент (2/2)...'}
                        {:else}
                          Загрузка...
                        {/if}
                      </span>
                      <span class="text-[rgba(226,226,224,0.7)]">{downloadState.progress}%</span>
                    </div>
                    <div class="w-full h-1.5 bg-[#16161a] overflow-hidden border border-[rgba(226,226,224,0.1)] rounded-[1px]">
                      <div class="h-full bg-[#5865f2] transition-all duration-300" style="width: {downloadState.progress}%"></div>
                    </div>
                    <div class="flex items-center justify-between pt-0.5">
                      <span class="text-[9px] text-[rgba(226,226,224,0.45)] font-mono">
                        {#if downloadState.downloadedBytes > 0}
                          {formatBytes(downloadState.downloadedBytes)} / {formatBytes(downloadState.totalBytes)}
                        {:else}
                          Соединение с Hugging Face...
                        {/if}
                      </span>
                      <button
                        type="button"
                        on:click={() => handleCancelDownload(model.id)}
                        class="text-[9px] font-mono text-red-400 hover:underline cursor-pointer uppercase"
                      >
                        Отмена
                      </button>
                    </div>
                  </div>
                {:else if model.exists}
                  <div class="flex items-center gap-2 w-full sm:w-auto">
                    {#if isSelected}
                      <div class="label-mono text-[#23c55e] font-bold bg-[#23c55e]/10 border border-[#23c55e]/30 px-3 py-2 rounded-[2px] flex items-center gap-1.5">
                        <CheckCircle class="h-3.5 w-3.5" />
                        <span>ИСПОЛЬЗУЕТСЯ</span>
                      </div>
                    {:else}
                      <button
                        type="button"
                        on:click={() => handleSelect(model)}
                        class="btn py-2 px-3 border border-[#5865f2] bg-[#5865f2]/15 hover:bg-[#5865f2] text-[#e2e2e4] hover:text-white rounded-[2px] text-[10px] font-mono font-bold cursor-pointer transition-colors"
                        title="Сделать эту модель активной для обработки"
                      >
                        ВЫБРАТЬ
                      </button>
                    {/if}

                    <button
                      type="button"
                      on:click={() => handleDelete(model.id)}
                      disabled={isDeleting}
                      class="btn py-2 px-2.5 border border-red-500/30 bg-red-950/20 hover:bg-red-900/40 text-red-400 rounded-[2px] flex items-center gap-1 text-[10px] font-mono cursor-pointer transition-colors disabled:opacity-40"
                      title={model.is_custom ? 'Убрать из списка (исходный файл на диске сохранится)' : 'Удалить модель с диска для освобождения места'}
                    >
                      {#if isDeleting}
                        <Loader2 class="h-3.5 w-3.5 animate-spin" />
                      {:else if model.is_custom}
                        <Unlink class="h-3.5 w-3.5" />
                        <span>УБРАТЬ</span>
                      {:else}
                        <Trash2 class="h-3.5 w-3.5" />
                        <span>УДАЛИТЬ</span>
                      {/if}
                    </button>
                  </div>
                {:else if model.is_custom}
                  <button
                    type="button"
                    on:click={() => handleDelete(model.id)}
                    disabled={isDeleting}
                    class="btn py-2 px-3 border border-red-500/30 bg-red-950/20 hover:bg-red-900/40 text-red-400 rounded-[2px] flex items-center gap-1 text-[10px] font-mono cursor-pointer transition-colors"
                    title="Убрать недоступную запись из списка"
                  >
                    <Unlink class="h-3.5 w-3.5" />
                    <span>УБРАТЬ</span>
                  </button>
                {:else}
                  <button 
                    type="button"
                    on:click={() => handleDownload(model.id)}
                    class="btn btn-primary py-2 px-4 rounded-[2px] flex items-center justify-center gap-1.5 w-full sm:w-auto cursor-pointer"
                  >
                    <Download class="h-3.5 w-3.5" />
                    <span>СКАЧАТЬ</span>
                  </button>
                {/if}
              </div>

            </div>
          {/each}
        {/if}
      </div>
      {/if}
    </div>

    <!-- Footer -->
    <div class="p-4 border-t border-[rgba(226,226,224,0.1)] bg-[#0c0c0e] flex items-center justify-between">
      <span class="label-mono">
        {activeTab === 'updater'
          ? 'Параметры сохраняются в AppData/runtime_settings.json'
          : 'Локальная загрузка открытых моделей с Hugging Face (без ключей и подписок)'}
      </span>
      <button 
        type="button"
        on:click={onClose}
        class="btn py-2 px-4 border border-[rgba(226,226,224,0.2)] bg-transparent text-[#e2e2e4] hover:bg-[#16161a] rounded-[2px] cursor-pointer"
      >
        Закрыть
      </button>
    </div>
  </div>
</div>
