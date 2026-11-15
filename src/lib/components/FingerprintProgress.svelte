<script lang="ts">
  import { subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte';
  import { i18n } from '../i18n/index.svelte.ts';

  let processed = $state(0);
  let total = $state(0);
  let currentTrack = $state('');
  
  let unlistenFn: (() => void) | null = null;
  let destroyed = false;

  onMount(async () => {
    const unlisten = await subscribe<{ processed: number, total: number, current_track: string }>('fingerprint-progress', (event) => {
      processed = event.payload.processed;
      total = event.payload.total;
      currentTrack = event.payload.current_track;
    });
    if (destroyed) {
      unlisten();
    } else {
      unlistenFn = unlisten;
    }
  });

  onDestroy(() => {
    destroyed = true;
    if (unlistenFn) {
      unlistenFn();
      unlistenFn = null;
    }
  });
</script>

{#if total > 0 && processed < total}
  <div class="fingerprint-progress-container fade-in">
    <div class="progress-info">
      <span class="label">{i18n.t('fingerprint.processing')}</span>
      <span class="count">{processed} / {total}</span>
    </div>
    <div class="progress-bar-bg">
      <div class="progress-bar-fill" style="width: {(processed / total) * 100}%"></div>
    </div>
    {#if currentTrack}
      <div class="track-name">{currentTrack}</div>
    {/if}
  </div>
{/if}

<style>
  .fingerprint-progress-container {
    position: fixed;
    bottom: 112px;
    right: 24px;
    background: var(--surface-modal);
    backdrop-filter: blur(20px) saturate(140%);
    -webkit-backdrop-filter: blur(20px) saturate(140%);
    border: 1px solid var(--glass-border-strong);
    border-radius: 14px;
    padding: 14px 16px;
    width: min(300px, calc(100vw - 32px));
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.52);
    z-index: 9000;
  }

  @media (max-width: 720px) {
    .fingerprint-progress-container {
      bottom: 132px;
      right: 16px;
    }
  }

  .progress-info {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 8px;
    font-size: 13px;
    font-weight: 600;
  }

  .label {
    color: var(--text-main, #fff);
  }

  .count {
    color: var(--accent, #1db954);
  }

  .progress-bar-bg {
    width: 100%;
    height: 6px;
    background: rgba(255, 255, 255, 0.1);
    border-radius: 3px;
    overflow: hidden;
    margin-bottom: 6px;
  }

  .progress-bar-fill {
    height: 100%;
    background: var(--accent, #1db954);
    transition: width 0.3s ease;
  }

  .track-name {
    font-size: 11px;
    color: var(--text-secondary, #b3b3b3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
