<script lang="ts">
  import { subscribe } from '../backend'
  import { onMount, onDestroy } from 'svelte';

  let processed = $state(0);
  let total = $state(0);
  let currentTrack = $state('');
  
  let unlistenFn: (() => void) | null = null;

  onMount(async () => {
    const unlisten = await subscribe<{ processed: number, total: number, current_track: string }>('fingerprint-progress', (event) => {
      processed = event.payload.processed;
      total = event.payload.total;
      currentTrack = event.payload.current_track;
    });
    unlistenFn = unlisten;
  });

  onDestroy(() => {
    if (unlistenFn) unlistenFn();
  });
</script>

{#if total > 0 && processed < total}
  <div class="fingerprint-progress-container fade-in">
    <div class="progress-info">
      <span class="label">Processing Audio...</span>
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
    position: absolute;
    bottom: 24px;
    right: 24px;
    background: rgba(30, 30, 30, 0.9);
    backdrop-filter: blur(8px);
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 12px;
    padding: 16px;
    width: 300px;
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.5);
    z-index: 100;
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
    color: var(--text-primary, #fff);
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
