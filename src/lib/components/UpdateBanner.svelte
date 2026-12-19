<!-- src/lib/components/UpdateBanner.svelte -->
<script lang="ts">
  import { updaterStore } from '../stores/updater';
  import {
    Download,
    ExternalLink,
    X,
    ChevronDown,
    ChevronUp,
    Loader2,
    CheckCircle2,
    AlertTriangle,
    Sparkles
  } from '@lucide/svelte';

  let showNotes = false;

  function formatBytes(bytes: number): string {
    if (!bytes || bytes <= 0) return '';
    const k = 1024;
    const sizes = ['Б', 'КБ', 'МБ', 'ГБ'];
    const i = Math.floor(Math.log(bytes) / Math.log(k));
    return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`;
  }

  $: info = $updaterStore.updateInfo;
  $: shouldShow =
    Boolean(info && info.has_update && !info.skipped && !$updaterStore.bannerDismissed) ||
    $updaterStore.downloading ||
    $updaterStore.progress?.status === 'completed';
</script>

{#if shouldShow && info}
  <div class="max-w-[1600px] w-full mx-auto px-6 sm:px-8 pt-4">
    <div class="bg-[#16161a] border border-[#5865f2]/50 rounded-[4px] p-4 shadow-lg space-y-3">
      <div class="flex flex-col md:flex-row md:items-center justify-between gap-3">
        <div class="flex items-start gap-3 min-w-0">
          <div class="w-9 h-9 rounded-[4px] bg-[#5865f2]/15 border border-[#5865f2]/40 flex items-center justify-center text-[#828cf8] shrink-0">
            {#if $updaterStore.downloading}
              <Loader2 class="h-4 w-4 animate-spin" />
            {:else if $updaterStore.progress?.status === 'completed'}
              <CheckCircle2 class="h-4 w-4 text-[#23c55e]" />
            {:else}
              <Sparkles class="h-4 w-4" />
            {/if}
          </div>

          <div class="min-w-0 space-y-0.5">
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-syne text-xs font-bold text-[#e2e2e4]">
                {#if $updaterStore.progress?.status === 'completed'}
                  Обновление v{info.latest_version} готово к установке
                {:else if $updaterStore.downloading}
                  Скачивание обновления v{info.latest_version}
                {:else}
                  Доступна новая версия Video Cutter Pro
                {/if}
              </span>
              <span class="font-mono text-[10px] px-1.5 py-0.5 rounded-[2px] bg-[#5865f2]/15 text-[#828cf8] border border-[#5865f2]/30">
                v{info.current_version} → v{info.latest_version}
              </span>
              {#if info.asset?.size_bytes}
                <span class="font-mono text-[10px] text-[rgba(226,226,224,0.5)]">
                  {info.asset.name} ({formatBytes(info.asset.size_bytes)})
                </span>
              {/if}
            </div>

            {#if $updaterStore.lastMessage && $updaterStore.progress?.status === 'completed'}
              <p class="text-[11px] font-mono text-[#23c55e]">{$updaterStore.lastMessage}</p>
            {:else if $updaterStore.error}
              <p class="text-[11px] font-mono text-red-400 flex items-center gap-1.5">
                <AlertTriangle class="h-3.5 w-3.5 shrink-0" />
                <span>{$updaterStore.error}</span>
              </p>
            {:else if $updaterStore.downloading && $updaterStore.progress}
              <p class="text-[11px] font-mono text-[rgba(226,226,224,0.65)]">
                {$updaterStore.progress.message}
              </p>
            {:else}
              <p class="text-[11px] font-mono text-[rgba(226,226,224,0.6)]">
                {info.release_name || `Релиз v${info.latest_version} опубликован на GitHub.`}
              </p>
            {/if}
          </div>
        </div>

        <div class="flex flex-wrap items-center gap-2 shrink-0">
          {#if $updaterStore.downloading}
            <button
              type="button"
              on:click={() => updaterStore.cancelDownload()}
              class="btn py-1.5 px-3 rounded-[2px] border border-red-500/40 bg-red-950/25 hover:bg-red-900/40 text-red-300 text-[10px] font-mono cursor-pointer"
            >
              Отменить
            </button>
          {:else if $updaterStore.progress?.status !== 'completed'}
            {#if info.asset}
              <button
                type="button"
                on:click={() => updaterStore.startUpdate()}
                class="btn btn-primary py-1.5 px-3.5 rounded-[2px] text-[10px] font-mono flex items-center gap-1.5 cursor-pointer"
              >
                <Download class="h-3.5 w-3.5" />
                <span>Обновить сейчас</span>
              </button>
            {/if}
            <button
              type="button"
              on:click={() => updaterStore.openReleasePage()}
              class="btn py-1.5 px-3 rounded-[2px] border border-[rgba(226,226,224,0.16)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.8)] text-[10px] font-mono flex items-center gap-1 cursor-pointer"
            >
              <ExternalLink class="h-3 w-3" />
              <span>GitHub</span>
            </button>
            {#if info.release_notes}
              <button
                type="button"
                on:click={() => (showNotes = !showNotes)}
                class="btn py-1.5 px-2.5 rounded-[2px] border border-[rgba(226,226,224,0.12)] bg-transparent hover:bg-[#0c0c0e] text-[rgba(226,226,224,0.65)] text-[10px] font-mono flex items-center gap-1 cursor-pointer"
              >
                {#if showNotes}
                  <ChevronUp class="h-3 w-3" />
                  <span>Скрыть</span>
                {:else}
                  <ChevronDown class="h-3 w-3" />
                  <span>Что нового</span>
                {/if}
              </button>
            {/if}
            <button
              type="button"
              on:click={() => updaterStore.skipVersion()}
              class="btn py-1.5 px-2.5 rounded-[2px] text-[rgba(226,226,224,0.45)] hover:text-[#e2e2e4] text-[10px] font-mono cursor-pointer"
            >
              Пропустить
            </button>
          {/if}

          {#if !$updaterStore.downloading}
            <button
              type="button"
              on:click={() => updaterStore.dismissBanner()}
              class="p-1 text-[rgba(226,226,224,0.45)] hover:text-[#e2e2e4] cursor-pointer"
              aria-label="Закрыть уведомление об обновлении"
            >
              <X class="h-4 w-4" />
            </button>
          {/if}
        </div>
      </div>

      {#if $updaterStore.downloading && $updaterStore.progress}
        <div class="space-y-1">
          <div class="w-full h-1.5 bg-[#0c0c0e] border border-[rgba(226,226,224,0.12)] rounded-[1px] overflow-hidden">
            <div
              class="h-full bg-[#5865f2] transition-all duration-200"
              style="width: {Math.max(2, Math.min(100, Math.round($updaterStore.progress.percent)))}%"
            ></div>
          </div>
          <div class="flex justify-between text-[10px] font-mono text-[rgba(226,226,224,0.5)]">
            <span>
              {#if $updaterStore.progress.downloaded_bytes > 0}
                {formatBytes($updaterStore.progress.downloaded_bytes)}
                {#if $updaterStore.progress.total_bytes > 0}
                  / {formatBytes($updaterStore.progress.total_bytes)}
                {/if}
              {:else}
                Соединение с GitHub Releases...
              {/if}
            </span>
            <span>{Math.round($updaterStore.progress.percent)}%</span>
          </div>
        </div>
      {/if}

      {#if showNotes && info.release_notes}
        <div class="bg-[#0c0c0e] border border-[rgba(226,226,224,0.1)] rounded-[2px] p-3 max-h-44 overflow-y-auto">
          <pre class="text-[11px] font-mono text-[rgba(226,226,224,0.75)] whitespace-pre-wrap leading-relaxed">{info.release_notes}</pre>
        </div>
      {/if}
    </div>
  </div>
{/if}
