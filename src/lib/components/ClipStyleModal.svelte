<!-- src/lib/components/ClipStyleModal.svelte -->
<script lang="ts">
  import { createEventDispatcher, onDestroy } from 'svelte';
  import { pipelineStore } from '../stores/pipeline';
  import {
    CLIP_VISUAL_PRESETS,
    DEFAULT_SUBTITLE_STYLE,
    DEFAULT_VISUAL_CONFIG,
    SUBTITLE_COLOR_PALETTES,
    SUBTITLE_FONT_OPTIONS,
    resolveClipPreset
  } from '../clipVisualPresets';
  import type { ClipVisualConfig, SubtitleStyle } from '../ipc';
  import { X, Sparkles, Sliders, Type, RotateCcw, Check, Eye } from '@lucide/svelte';

  export let show = false;
  const dispatch = createEventDispatcher();

  let activeTab: 'presets' | 'frame' | 'subtitles' = 'presets';
  let previewAspect: '9:16' | '16:9' = '9:16';
  let showSafeZone = false;
  let sampleKind: 'speech' | 'anime' = 'speech';

  let draftVisual: ClipVisualConfig = { ...DEFAULT_VISUAL_CONFIG };
  let draftSubtitle: SubtitleStyle = { ...DEFAULT_SUBTITLE_STYLE };
  let wasShown = false;

  const SAMPLE_PHRASES = {
    speech: ['Смотри,', 'сейчас', 'будет', 'главный', 'поворот', 'сюжета!'],
    anime: ['Ты', 'серьёзно', 'думал,', 'что', 'сможешь', 'остановить', 'меня?!']
  };

  let activeWordIdx = 0;
  let zoomPhase = false;
  let previewTimer: ReturnType<typeof setInterval> | null = null;

  function startPreviewAnimation() {
    stopPreviewAnimation();
    previewTimer = setInterval(() => {
      const words = SAMPLE_PHRASES[sampleKind];
      activeWordIdx = (activeWordIdx + 1) % words.length;
      if (activeWordIdx === 0) {
        zoomPhase = !zoomPhase;
      }
    }, 440);
  }

  function stopPreviewAnimation() {
    if (previewTimer) {
      clearInterval(previewTimer);
      previewTimer = null;
    }
  }

  $: if (show && !wasShown) {
    wasShown = true;
    const cfg = $pipelineStore.config;
    draftVisual = { ...DEFAULT_VISUAL_CONFIG, ...(cfg.visual_config || {}) };
    draftSubtitle = { ...DEFAULT_SUBTITLE_STYLE, ...(cfg.subtitle_style || {}) };
    previewAspect = cfg.vertical_format ? '9:16' : '16:9';
    activeWordIdx = 0;
    startPreviewAnimation();
  } else if (!show && wasShown) {
    wasShown = false;
    stopPreviewAnimation();
  }

  onDestroy(() => {
    stopPreviewAnimation();
  });

  function close() {
    dispatch('close');
  }

  function handleKeydown(e: KeyboardEvent) {
    if (show && e.key === 'Escape') {
      close();
    }
  }

  function applyPreset(presetId: string) {
    const preset = resolveClipPreset(presetId);
    draftVisual = { ...preset.visual };
    draftSubtitle = { ...preset.subtitle };
  }

  function markCustom() {
    if (draftVisual.preset_id !== 'custom') {
      draftVisual = { ...draftVisual, preset_id: 'custom' };
    }
  }

  function applyColorPalette(pal: (typeof SUBTITLE_COLOR_PALETTES)[number]) {
    markCustom();
    draftSubtitle = {
      ...draftSubtitle,
      color: pal.color,
      accent_color: pal.accent,
      outline_color: pal.outline
    };
  }

  function resetToStandard() {
    applyPreset('standard');
  }

  function saveAndClose() {
    pipelineStore.updateConfig({
      visual_config: { ...draftVisual },
      subtitle_style: { ...draftSubtitle }
    });
    close();
  }

  $: activeWords = SAMPLE_PHRASES[sampleKind];
  $: currentPresetLabel =
    draftVisual.preset_id === 'custom'
      ? 'Свой стиль'
      : resolveClipPreset(draftVisual.preset_id).shortLabel;
  $: previewFilterCss = `contrast(${draftVisual.color_contrast}) saturate(${draftVisual.color_saturation}) brightness(${1 + draftVisual.color_brightness})`;
  $: previewScaleCss =
    draftVisual.accent_zoom && zoomPhase
      ? `scale(${draftVisual.accent_zoom_strength})`
      : 'scale(1)';
  $: yPct = Math.min(88, Math.max(12, draftSubtitle.y_percent ?? 78));
  $: subBoxRgba = (() => {
    const hex = (draftSubtitle.bg_box_color || '#0F172A').replace('#', '');
    const alpha = draftSubtitle.bg_box_opacity ?? 0.72;
    if (hex.length === 6) {
      const r = parseInt(hex.slice(0, 2), 16);
      const g = parseInt(hex.slice(2, 4), 16);
      const b = parseInt(hex.slice(4, 6), 16);
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
    return `rgba(15, 23, 42, ${alpha})`;
  })();
</script>

<svelte:window on:keydown={handleKeydown} />

{#if show}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-xs p-3 sm:p-6"
    role="dialog"
    aria-modal="true"
    aria-label="Настройка оформления клипов"
  >
    <div class="w-full max-w-5xl max-h-[92dvh] bg-[#0f1117] border border-[rgba(226,226,224,0.16)] rounded-[6px] flex flex-col overflow-hidden shadow-2xl">
      <!-- Header -->
      <div class="flex items-center justify-between px-5 py-3.5 border-b border-[rgba(226,226,224,0.12)] bg-[#141720] shrink-0">
        <div class="flex items-center gap-3 min-w-0">
          <Sparkles class="w-4 h-4 text-[#5865f2] shrink-0" />
          <div class="min-w-0">
            <div class="flex items-center gap-2.5">
              <h2 class="text-sm font-semibold text-[#e2e2e4] tracking-tight truncate">Оформление готовых клипов</h2>
              <span class="font-mono text-[10px] px-1.5 py-0.5 border border-[rgba(226,226,224,0.18)] text-[rgba(226,226,224,0.8)] rounded-[2px] whitespace-nowrap">
                {currentPresetLabel}
              </span>
            </div>
            <p class="text-[11px] text-[rgba(226,226,224,0.5)] truncate">
              Кадрирование 9:16, размытый задник, цветокоррекция, акцент-зум и караоке-субтитры
            </p>
          </div>
        </div>
        <div class="flex items-center gap-2 shrink-0">
          <button
            type="button"
            on:click={resetToStandard}
            class="px-2.5 py-1.5 text-[11px] font-mono text-[rgba(226,226,224,0.7)] hover:text-[#e2e2e4] border border-[rgba(226,226,224,0.14)] hover:border-[rgba(226,226,224,0.3)] rounded-[3px] flex items-center gap-1.5 cursor-pointer transition-colors whitespace-nowrap"
          >
            <RotateCcw class="w-3 h-3" />
            <span>Сбросить</span>
          </button>
          <button
            type="button"
            on:click={close}
            aria-label="Закрыть окно"
            class="p-1.5 text-[rgba(226,226,224,0.6)] hover:text-[#e2e2e4] hover:bg-white/5 rounded-[3px] cursor-pointer transition-colors"
          >
            <X class="w-4 h-4" />
          </button>
        </div>
      </div>

      <!-- Body -->
      <div class="flex-1 min-h-0 grid grid-cols-1 lg:grid-cols-12 overflow-hidden">
        <!-- Left Controls Column -->
        <div class="lg:col-span-7 flex flex-col min-h-0 border-b lg:border-b-0 lg:border-r border-[rgba(226,226,224,0.12)]">
          <!-- Tabs -->
          <div class="grid grid-cols-3 border-b border-[rgba(226,226,224,0.12)] bg-[#12141c] shrink-0">
            <button
              type="button"
              on:click={() => (activeTab = 'presets')}
              class="py-2.5 px-3 text-xs font-mono uppercase tracking-wider flex items-center justify-center gap-1.5 border-b-2 transition-colors cursor-pointer whitespace-nowrap {activeTab === 'presets'
                ? 'border-[#5865f2] text-white bg-[#181b26]'
                : 'border-transparent text-[rgba(226,226,224,0.55)] hover:text-[#e2e2e4]'}"
            >
              <Sparkles class="w-3.5 h-3.5" />
              <span>Пресеты</span>
            </button>
            <button
              type="button"
              on:click={() => (activeTab = 'frame')}
              class="py-2.5 px-3 text-xs font-mono uppercase tracking-wider flex items-center justify-center gap-1.5 border-b-2 transition-colors cursor-pointer whitespace-nowrap {activeTab === 'frame'
                ? 'border-[#5865f2] text-white bg-[#181b26]'
                : 'border-transparent text-[rgba(226,226,224,0.55)] hover:text-[#e2e2e4]'}"
            >
              <Sliders class="w-3.5 h-3.5" />
              <span>Кадр и цвет</span>
            </button>
            <button
              type="button"
              on:click={() => (activeTab = 'subtitles')}
              class="py-2.5 px-3 text-xs font-mono uppercase tracking-wider flex items-center justify-center gap-1.5 border-b-2 transition-colors cursor-pointer whitespace-nowrap {activeTab === 'subtitles'
                ? 'border-[#5865f2] text-white bg-[#181b26]'
                : 'border-transparent text-[rgba(226,226,224,0.55)] hover:text-[#e2e2e4]'}"
            >
              <Type class="w-3.5 h-3.5" />
              <span>Субтитры</span>
            </button>
          </div>

          <!-- Scrollable Tab Content -->
          <div class="flex-1 min-h-0 overflow-y-auto p-5 space-y-5">
            {#if activeTab === 'presets'}
              <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                {#each CLIP_VISUAL_PRESETS as preset}
                  {@const isSelected = draftVisual.preset_id === preset.id}
                  <button
                    type="button"
                    on:click={() => applyPreset(preset.id)}
                    class="text-left p-3.5 rounded-[4px] border transition-colors cursor-pointer flex flex-col justify-between gap-2.5 {isSelected
                      ? 'bg-[#5865f2]/12 border-[#5865f2]'
                      : 'bg-[#141720] border-[rgba(226,226,224,0.12)] hover:border-[rgba(226,226,224,0.28)]'}"
                  >
                    <div>
                      <div class="flex items-center justify-between gap-2">
                        <span class="text-xs font-semibold text-[#e2e2e4]">{preset.name}</span>
                        {#if isSelected}
                          <Check class="w-3.5 h-3.5 text-[#5865f2] shrink-0" />
                        {/if}
                      </div>
                      <p class="text-[11px] text-[rgba(226,226,224,0.58)] mt-1 leading-relaxed">
                        {preset.description}
                      </p>
                    </div>
                    <div class="flex items-center justify-between pt-2 border-t border-[rgba(226,226,224,0.08)] text-[10px] font-mono text-[rgba(226,226,224,0.65)]">
                      <span>
                        {preset.visual.framing_mode === 'blur_backdrop'
                          ? 'Размытый задник'
                          : preset.visual.framing_mode === 'hybrid_blur'
                            ? 'Гибрид 4:5'
                            : 'Смарт-кроп 9:16'}
                      </span>
                      <span class="flex items-center gap-1.5">
                        <span
                          class="inline-block w-2.5 h-2.5 rounded-[2px] border border-white/20"
                          style="background-color: {preset.subtitle.color}"
                        ></span>
                        <span
                          class="inline-block w-2.5 h-2.5 rounded-[2px] border border-white/20"
                          style="background-color: {preset.subtitle.accent_color}"
                        ></span>
                      </span>
                    </div>
                  </button>
                {/each}
              </div>

            {:else if activeTab === 'frame'}
              <!-- Framing Mode -->
              <div class="space-y-2">
                <div class="label-mono text-[#e2e2e4]">Композиция вертикального кадра (9:16)</div>
                <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
                  {#each [
                    { id: 'smart_crop', title: 'Смарт-кроп', desc: 'Слежение за лицами' },
                    { id: 'blur_backdrop', title: 'Размытый задник', desc: 'Весь кадр без обрезки' },
                    { id: 'hybrid_blur', title: 'Гибрид 4:5', desc: 'Крупный план + фон' }
                  ] as opt}
                    {@const active = draftVisual.framing_mode === opt.id}
                    <button
                      type="button"
                      on:click={() => {
                        markCustom();
                        draftVisual = { ...draftVisual, framing_mode: opt.id as ClipVisualConfig['framing_mode'] };
                      }}
                      class="p-2.5 text-left rounded-[3px] border transition-colors cursor-pointer {active
                        ? 'bg-[#5865f2]/18 border-[#5865f2] text-white'
                        : 'bg-[#141720] border-[rgba(226,226,224,0.12)] text-[rgba(226,226,224,0.75)] hover:border-[rgba(226,226,224,0.28)]'}"
                    >
                      <div class="text-xs font-medium">{opt.title}</div>
                      <div class="text-[10px] text-[rgba(226,226,224,0.5)] mt-0.5">{opt.desc}</div>
                    </button>
                  {/each}
                </div>
              </div>

              {#if draftVisual.framing_mode !== 'smart_crop'}
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-4 pt-2 border-t border-[rgba(226,226,224,0.1)]">
                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="label-mono">Сила размытия фона</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{draftVisual.blur_strength}px</span>
                    </div>
                    <input
                      type="range"
                      min="6"
                      max="36"
                      step="1"
                      bind:value={draftVisual.blur_strength}
                      on:input={markCustom}
                    />
                  </label>

                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="label-mono">Затемнение задника</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{Math.round(draftVisual.blur_dim * 100)}%</span>
                    </div>
                    <input
                      type="range"
                      min="0"
                      max="0.5"
                      step="0.02"
                      bind:value={draftVisual.blur_dim}
                      on:input={markCustom}
                    />
                  </label>
                </div>
              {/if}

              <!-- Accent Zoom -->
              <div class="pt-3 border-t border-[rgba(226,226,224,0.1)] space-y-3">
                <label class="flex items-center justify-between gap-3 cursor-pointer select-none">
                  <div>
                    <div class="text-xs font-medium text-[#e2e2e4]">Плавный зум на акцентах</div>
                    <div class="text-[11px] text-[rgba(226,226,224,0.5)]">Лёгкое живое приближение кадра для удержания внимания</div>
                  </div>
                  <input
                    type="checkbox"
                    bind:checked={draftVisual.accent_zoom}
                    on:change={markCustom}
                    class="w-4 h-4 accent-[#5865f2] cursor-pointer"
                  />
                </label>

                {#if draftVisual.accent_zoom}
                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="label-mono">Глубина приближения</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{draftVisual.accent_zoom_strength.toFixed(2)}x</span>
                    </div>
                    <input
                      type="range"
                      min="1.02"
                      max="1.12"
                      step="0.01"
                      bind:value={draftVisual.accent_zoom_strength}
                      on:input={markCustom}
                    />
                  </label>
                {/if}
              </div>

              <!-- Color Grading -->
              <div class="pt-3 border-t border-[rgba(226,226,224,0.1)] space-y-3">
                <div class="label-mono text-[#e2e2e4]">Цветокоррекция и тон</div>
                <div class="grid grid-cols-1 sm:grid-cols-3 gap-3.5">
                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="text-[11px] text-[rgba(226,226,224,0.75)]">Контраст</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{draftVisual.color_contrast.toFixed(2)}</span>
                    </div>
                    <input
                      type="range"
                      min="0.85"
                      max="1.3"
                      step="0.02"
                      bind:value={draftVisual.color_contrast}
                      on:input={markCustom}
                    />
                  </label>

                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="text-[11px] text-[rgba(226,226,224,0.75)]">Насыщенность</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{draftVisual.color_saturation.toFixed(2)}</span>
                    </div>
                    <input
                      type="range"
                      min="0.75"
                      max="1.4"
                      step="0.02"
                      bind:value={draftVisual.color_saturation}
                      on:input={markCustom}
                    />
                  </label>

                  <label class="flex flex-col gap-1.5">
                    <div class="flex justify-between text-xs">
                      <span class="text-[11px] text-[rgba(226,226,224,0.75)]">Яркость</span>
                      <span class="font-mono text-[#5865f2] tabular-nums">{draftVisual.color_brightness >= 0 ? '+' : ''}{draftVisual.color_brightness.toFixed(2)}</span>
                    </div>
                    <input
                      type="range"
                      min="-0.12"
                      max="0.12"
                      step="0.01"
                      bind:value={draftVisual.color_brightness}
                      on:input={markCustom}
                    />
                  </label>
                </div>

                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1">
                  <label class="flex items-center justify-between gap-2 p-2.5 border border-[rgba(226,226,224,0.12)] rounded-[3px] bg-[#141720] cursor-pointer">
                    <span class="text-xs text-[#e2e2e4]">Мягкая виньетка по краям</span>
                    <input
                      type="checkbox"
                      bind:checked={draftVisual.vignette}
                      on:change={markCustom}
                      class="w-4 h-4 accent-[#5865f2] cursor-pointer"
                    />
                  </label>

                  <label class="flex items-center justify-between gap-2 p-2.5 border border-[rgba(226,226,224,0.12)] rounded-[3px] bg-[#141720] cursor-pointer">
                    <span class="text-xs text-[#e2e2e4]">Нормализация звука (-14 LUFS)</span>
                    <input
                      type="checkbox"
                      bind:checked={draftVisual.normalize_audio}
                      on:change={markCustom}
                      class="w-4 h-4 accent-[#5865f2] cursor-pointer"
                    />
                  </label>
                </div>
              </div>

            {:else}
              <!-- Subtitles Tab -->
              <div class="space-y-2">
                <div class="label-mono text-[#e2e2e4]">Режим отображения субтитров</div>
                <div class="grid grid-cols-2 sm:grid-cols-4 gap-2">
                  {#each [
                    { id: 'karaoke_word', label: 'Караоке-слово' },
                    { id: 'outline', label: 'Контур' },
                    { id: 'box', label: 'Плашка' },
                    { id: 'minimal', label: 'Минимал' }
                  ] as st}
                    {@const active = (draftSubtitle.style_mode || 'outline') === st.id}
                    <button
                      type="button"
                      on:click={() => {
                        markCustom();
                        draftSubtitle = {
                          ...draftSubtitle,
                          style_mode: st.id as SubtitleStyle['style_mode']
                        };
                      }}
                      class="py-2 px-2.5 text-xs font-mono rounded-[3px] border transition-colors cursor-pointer {active
                        ? 'bg-[#5865f2] border-[#5865f2] text-white'
                        : 'bg-[#141720] border-[rgba(226,226,224,0.12)] text-[rgba(226,226,224,0.75)] hover:border-[rgba(226,226,224,0.3)]'}"
                    >
                      {st.label}
                    </button>
                  {/each}
                </div>
              </div>

              <!-- Quick Palettes -->
              <div class="space-y-2">
                <div class="label-mono text-[#e2e2e4]">Гармоничные палитры</div>
                <div class="grid grid-cols-2 sm:grid-cols-4 gap-2">
                  {#each SUBTITLE_COLOR_PALETTES as pal}
                    <button
                      type="button"
                      on:click={() => applyColorPalette(pal)}
                      class="p-2 bg-[#141720] border border-[rgba(226,226,224,0.14)] hover:border-[#5865f2] rounded-[3px] flex items-center justify-between gap-2 cursor-pointer transition-colors"
                    >
                      <span class="text-xs text-[#e2e2e4]">{pal.label}</span>
                      <span class="flex items-center gap-1">
                        <span class="w-3 h-3 rounded-[2px] border border-white/20" style="background-color: {pal.color}"></span>
                        <span class="w-3 h-3 rounded-[2px] border border-white/20" style="background-color: {pal.accent}"></span>
                      </span>
                    </button>
                  {/each}
                </div>
              </div>

              <!-- Typography & Placement -->
              <div class="grid grid-cols-1 sm:grid-cols-3 gap-3.5 pt-2 border-t border-[rgba(226,226,224,0.1)]">
                <label class="flex flex-col gap-1">
                  <span class="label-mono text-[10px]">Шрифт</span>
                  <select
                    bind:value={draftSubtitle.font_name}
                    on:change={markCustom}
                    class="w-full bg-[#16161a] border border-[rgba(226,226,224,0.16)] rounded-[2px] px-2.5 py-1.5 text-xs text-[#e2e2e4] font-mono focus:border-[#5865f2] focus:outline-none"
                  >
                    {#each SUBTITLE_FONT_OPTIONS as f}
                      <option value={f}>{f}</option>
                    {/each}
                  </select>
                </label>

                <label class="flex flex-col gap-1">
                  <div class="flex justify-between">
                    <span class="label-mono text-[10px]">Размер</span>
                    <span class="font-mono text-[11px] text-[#5865f2] tabular-nums">{draftSubtitle.font_size}px</span>
                  </div>
                  <input
                    type="range"
                    min="14"
                    max="30"
                    step="1"
                    bind:value={draftSubtitle.font_size}
                    on:input={markCustom}
                    class="mt-1.5"
                  />
                </label>

                <label class="flex flex-col gap-1">
                  <div class="flex justify-between">
                    <span class="label-mono text-[10px]">Позиция Y</span>
                    <span class="font-mono text-[11px] text-[#5865f2] tabular-nums">{Math.round(draftSubtitle.y_percent ?? 78)}%</span>
                  </div>
                  <input
                    type="range"
                    min="14"
                    max="88"
                    step="1"
                    bind:value={draftSubtitle.y_percent}
                    on:input={markCustom}
                    class="mt-1.5"
                  />
                </label>
              </div>

              <!-- Custom Colors -->
              <div class="grid grid-cols-3 gap-3 pt-2 border-t border-[rgba(226,226,224,0.1)]">
                <label class="flex items-center justify-between gap-2 p-2 bg-[#141720] border border-[rgba(226,226,224,0.12)] rounded-[3px]">
                  <span class="text-[11px] text-[rgba(226,226,224,0.8)]">Текст</span>
                  <input type="color" bind:value={draftSubtitle.color} on:input={markCustom} class="w-6 h-6 bg-transparent border-0 cursor-pointer" />
                </label>

                <label class="flex items-center justify-between gap-2 p-2 bg-[#141720] border border-[rgba(226,226,224,0.12)] rounded-[3px]">
                  <span class="text-[11px] text-[rgba(226,226,224,0.8)]">Акцент</span>
                  <input type="color" bind:value={draftSubtitle.accent_color} on:input={markCustom} class="w-6 h-6 bg-transparent border-0 cursor-pointer" />
                </label>

                <label class="flex items-center justify-between gap-2 p-2 bg-[#141720] border border-[rgba(226,226,224,0.12)] rounded-[3px]">
                  <span class="text-[11px] text-[rgba(226,226,224,0.8)]">
                    {draftSubtitle.style_mode === 'box' ? 'Плашка' : 'Обводка'}
                  </span>
                  {#if draftSubtitle.style_mode === 'box'}
                    <input type="color" bind:value={draftSubtitle.bg_box_color} on:input={markCustom} class="w-6 h-6 bg-transparent border-0 cursor-pointer" />
                  {:else}
                    <input type="color" bind:value={draftSubtitle.outline_color} on:input={markCustom} class="w-6 h-6 bg-transparent border-0 cursor-pointer" />
                  {/if}
                </label>
              </div>

              <!-- Toggles -->
              <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                <label class="flex items-center justify-between gap-2 p-2.5 border border-[rgba(226,226,224,0.12)] rounded-[3px] bg-[#141720] cursor-pointer">
                  <span class="text-xs text-[#e2e2e4]">ЗАГЛАВНЫЕ БУКВЫ (CAPS)</span>
                  <input
                    type="checkbox"
                    bind:checked={draftSubtitle.uppercase}
                    on:change={markCustom}
                    class="w-4 h-4 accent-[#5865f2] cursor-pointer"
                  />
                </label>

                <label class="flex items-center justify-between gap-2 p-2.5 border border-[rgba(226,226,224,0.12)] rounded-[3px] bg-[#141720] cursor-pointer">
                  <span class="text-xs text-[#e2e2e4]">Поп-ин анимация текста</span>
                  <input
                    type="checkbox"
                    bind:checked={draftSubtitle.pop_animation}
                    on:change={markCustom}
                    class="w-4 h-4 accent-[#5865f2] cursor-pointer"
                  />
                </label>
              </div>
            {/if}
          </div>
        </div>

        <!-- Right Live Preview Column -->
        <div class="lg:col-span-5 bg-[#090a0e] p-4 sm:p-5 flex flex-col justify-between gap-3 min-h-[340px]">
          <div class="flex items-center justify-between gap-2">
            <div class="flex items-center gap-1.5 text-[11px] font-mono text-[rgba(226,226,224,0.7)]">
              <Eye class="w-3.5 h-3.5 text-[#5865f2]" />
              <span>Живое превью</span>
            </div>
            <div class="flex items-center gap-1.5">
              <button
                type="button"
                on:click={() => (sampleKind = sampleKind === 'speech' ? 'anime' : 'speech')}
                class="px-2 py-1 text-[10px] font-mono border border-[rgba(226,226,224,0.15)] text-[rgba(226,226,224,0.75)] hover:text-white rounded-[2px] cursor-pointer"
              >
                {sampleKind === 'speech' ? 'Пример: Речь' : 'Пример: Аниме'}
              </button>
              <button
                type="button"
                on:click={() => (showSafeZone = !showSafeZone)}
                class="px-2 py-1 text-[10px] font-mono border rounded-[2px] cursor-pointer {showSafeZone
                  ? 'border-[#5865f2] bg-[#5865f2]/20 text-white'
                  : 'border-[rgba(226,226,224,0.15)] text-[rgba(226,226,224,0.7)]'}"
              >
                Зоны UI
              </button>
              <button
                type="button"
                on:click={() => (previewAspect = previewAspect === '9:16' ? '16:9' : '9:16')}
                class="px-2 py-1 text-[10px] font-mono border border-[rgba(226,226,224,0.15)] text-[#e2e2e4] rounded-[2px] cursor-pointer tabular-nums"
              >
                {previewAspect}
              </button>
            </div>
          </div>

          <!-- Interactive Frame -->
          <div class="flex-1 flex items-center justify-center min-h-0">
            <div
              class="relative overflow-hidden rounded-[4px] border border-[rgba(226,226,224,0.2)] bg-[#11131a] shadow-inner transition-all duration-300"
              style={previewAspect === '9:16'
                ? 'height: min(410px, 48vh); aspect-ratio: 9 / 16;'
                : 'width: 100%; max-width: 390px; aspect-ratio: 16 / 9;'}
            >
              <!-- Simulated Scene Content (Blur Backdrop vs Smart Crop vs Hybrid) -->
              {#if previewAspect === '9:16' && draftVisual.framing_mode !== 'smart_crop'}
                <!-- Blurred Backdrop Layer -->
                <div
                  class="absolute inset-0 bg-gradient-to-br from-[#1d2b4c] via-[#3a204a] to-[#111827] transition-all duration-300"
                  style="filter: blur({Math.max(4, Math.round(draftVisual.blur_strength * 0.6))}px) brightness({1 - draftVisual.blur_dim}); transform: scale(1.15);"
                ></div>
                <!-- Crisp Centered Foreground 16:9 or 4:5 -->
                <div
                  class="absolute inset-x-0 top-1/2 -translate-y-1/2 overflow-hidden border-y border-white/10 transition-transform duration-700 ease-out"
                  style="aspect-ratio: {draftVisual.framing_mode === 'hybrid_blur' ? '4 / 5' : '16 / 9'}; filter: {previewFilterCss}; transform: translateY(-50%) {previewScaleCss};"
                >
                  <div class="w-full h-full bg-gradient-to-tr from-[#0f172a] via-[#1e293b] to-[#312e81] relative flex items-center justify-center">
                    <div class="w-14 h-14 rounded-full bg-gradient-to-b from-[#60a5fa]/40 to-[#6366f1]/20 border border-white/20 flex items-center justify-center">
                      <div class="w-5 h-5 rounded-full bg-white/30"></div>
                    </div>
                    <span class="absolute bottom-2 left-2.5 font-mono text-[9px] text-white/55 uppercase">
                      {draftVisual.framing_mode === 'hybrid_blur' ? 'Кадр 4:5 (без потери лиц)' : 'Полный кадр 16:9'}
                    </span>
                  </div>
                </div>
              {:else}
                <!-- Full Frame / Smart Crop -->
                <div
                  class="absolute inset-0 bg-gradient-to-tr from-[#0f172a] via-[#1e293b] to-[#312e81] transition-transform duration-700 ease-out flex items-center justify-center"
                  style="filter: {previewFilterCss}; transform: {previewScaleCss};"
                >
                  <div class="w-20 h-20 rounded-full bg-gradient-to-b from-[#60a5fa]/35 to-[#6366f1]/15 border border-white/20 flex items-center justify-center">
                    <div class="w-7 h-7 rounded-full bg-white/30"></div>
                  </div>
                </div>
              {/if}

              <!-- Vignette Overlay -->
              {#if draftVisual.vignette}
                <div
                  class="absolute inset-0 pointer-events-none"
                  style="background: radial-gradient(circle, transparent 48%, rgba(0,0,0,0.62) 100%);"
                ></div>
              {/if}

              <!-- Safe Zone Overlay for Shorts/Reels UI -->
              {#if showSafeZone && previewAspect === '9:16'}
                <div class="absolute inset-0 pointer-events-none border-x border-dashed border-amber-400/25">
                  <div class="absolute right-2 bottom-16 flex flex-col gap-2 items-center opacity-45">
                    <div class="w-5 h-5 rounded-full bg-white/40"></div>
                    <div class="w-5 h-5 rounded-full bg-white/40"></div>
                    <div class="w-5 h-5 rounded-full bg-white/40"></div>
                  </div>
                  <div class="absolute inset-x-0 bottom-0 h-[14%] bg-amber-500/10 border-t border-dashed border-amber-400/40 flex items-center justify-center">
                    <span class="font-mono text-[9px] text-amber-300/80">Зона описания Shorts</span>
                  </div>
                </div>
              {/if}

              <!-- Live Subtitle Overlay -->
              <div
                class="absolute inset-x-3 -translate-y-1/2 flex justify-center pointer-events-none px-1 transition-all duration-150"
                style="top: {yPct}%;"
              >
                <div
                  class="text-center leading-snug font-bold tracking-tight transition-all duration-150 px-2 py-1 rounded-[3px]"
                  style="
                    font-family: {draftSubtitle.font_name || 'Arial'}, sans-serif;
                    font-size: {Math.round((draftSubtitle.font_size || 20) * (previewAspect === '9:16' ? 0.72 : 0.8))}px;
                    background-color: {draftSubtitle.style_mode === 'box' ? subBoxRgba : 'transparent'};
                    text-shadow: {draftSubtitle.style_mode === 'box'
                      ? 'none'
                      : `0 1px 2px ${draftSubtitle.outline_color || '#0A0A0E'}, 0 0 4px ${draftSubtitle.outline_color || '#0A0A0E'}`};
                  "
                >
                  {#each activeWords as word, i}
                    {@const wordDisplay = draftSubtitle.uppercase ? word.toUpperCase() : word}
                    {@const isHighlighted = draftSubtitle.style_mode === 'karaoke_word' && i === activeWordIdx}
                    <span
                      class="inline-block mx-[2px] transition-colors duration-100"
                      style="color: {isHighlighted ? (draftSubtitle.accent_color || '#FFE24A') : (draftSubtitle.color || '#FFFFFF')};"
                    >{wordDisplay}</span>
                  {/each}
                </div>
              </div>
            </div>
          </div>

          <div class="text-[10px] font-mono text-[rgba(226,226,224,0.45)] flex items-center justify-between pt-2 border-t border-[rgba(226,226,224,0.08)]">
            <span>{draftVisual.normalize_audio ? 'Звук: -14 LUFS' : 'Звук: исходный'}</span>
            <span>{draftSubtitle.style_mode === 'karaoke_word' ? 'ASS Караоке' : 'ASS Субтитры'}</span>
          </div>
        </div>
      </div>

      <!-- Footer -->
      <div class="px-5 py-3 border-t border-[rgba(226,226,224,0.12)] bg-[#141720] flex items-center justify-end gap-2.5 shrink-0">
        <button
          type="button"
          on:click={close}
          class="px-4 py-2 text-xs font-mono uppercase tracking-wider text-[rgba(226,226,224,0.75)] hover:text-white border border-[rgba(226,226,224,0.16)] rounded-[3px] cursor-pointer transition-colors"
        >
          Отмена
        </button>
        <button
          type="button"
          on:click={saveAndClose}
          class="px-5 py-2 text-xs font-mono font-bold uppercase tracking-wider bg-[#5865f2] hover:bg-[#4752c4] text-white rounded-[3px] cursor-pointer transition-colors"
        >
          Применить оформление
        </button>
      </div>
    </div>
  </div>
{/if}
