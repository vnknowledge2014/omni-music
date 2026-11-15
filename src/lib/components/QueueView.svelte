<script lang="ts">
  import { audioState, resolveCoverUrl } from '../audio.svelte.ts';
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts';
  import { roomSync } from '../roomSync.svelte.ts';
  import { Music, Play, GripVertical, Radio, Headphones, Trash2 } from '@lucide/svelte';
  import { i18n } from '../i18n/index.svelte.ts';

  const covers = createBrokenImageTracker();
  
  let draggedIndex: number | null = $state(null);
  let dragOverIndex: number | null = $state(null);
  let pointerDragActive = false;
  const isRoomMode = $derived(roomSync.activePlaybackSource === 'room');

  function openRoomView() {
    const roomId = roomSync.currentRoom?.meta.id;
    if (!roomId || typeof window === 'undefined') return;
    window.dispatchEvent(new CustomEvent('omni-navigate-rooms', { detail: { room_id: roomId } }));
  }

  function playTrack(track: any, index: number) {
    // Works while mirroring too: `playQueued` forwards a "jump to this track"
    // to the device that owns the queue instead of dropping the click.
    audioState.playQueued(track, index);
  }

  function handlePointerDown(e: PointerEvent, index: number, enabled = true) {
    if (!enabled) return;
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    const targetEl = e.target as HTMLElement | null;
    if (targetEl?.closest('button, input, a')) return;
    const rowEl = e.currentTarget as HTMLElement;
    try {
      rowEl.setPointerCapture(e.pointerId);
    } catch {
      /* synthetic pointer event */
    }
    draggedIndex = index;
    dragOverIndex = index;
    pointerDragActive = true;
    document.documentElement.dataset.internalDrag = 'true';
  }

  function handlePointerMove(e: PointerEvent) {
    if (!pointerDragActive || draggedIndex === null) return;
    const rowEl = e.currentTarget as HTMLElement;
    const listEl = rowEl.parentElement;
    if (!listEl) return;
    const children = Array.from(listEl.children) as HTMLElement[];
    for (let i = 0; i < children.length; i++) {
      const rect = children[i].getBoundingClientRect();
      if (e.clientY >= rect.top && e.clientY <= rect.bottom) {
        dragOverIndex = i;
        break;
      }
    }
  }

  function finishPointerDrag(e: PointerEvent, commit: boolean) {
    if (!pointerDragActive) return;
    const rowEl = e.currentTarget as HTMLElement;
    try {
      rowEl.releasePointerCapture(e.pointerId);
    } catch {
      /* ignore if not captured */
    }
    const from = draggedIndex;
    const to = dragOverIndex;
    pointerDragActive = false;
    draggedIndex = null;
    dragOverIndex = null;
    delete document.documentElement.dataset.internalDrag;
    if (commit && from !== null && to !== null && from !== to) {
      if (isRoomMode) {
        if (roomSync.canManageQueue) {
          void roomSync.reorderQueue(from, to);
        }
      } else {
        audioState.reorderUnplayed(from, to);
      }
    }
  }
</script>

<div class="queue-view">
  <header class="header">
    <div class="header-row">
      <h1>{i18n.t('queue.title')}</h1>
      {#if roomSync.isInRoom}
        <div class="queue-source-bar">
          <div
            class="queue-source-switcher"
            role="group"
            aria-label={i18n.t('player.playback_source')}
          >
            <button
              type="button"
              class="queue-source-pill"
              class:active={isRoomMode}
              aria-pressed={isRoomMode}
              onclick={() => roomSync.selectPlaybackSource('room')}
            >
              <Radio size={14} aria-hidden="true" />
              <span>{i18n.t('player.source_room')}</span>
            </button>
            <button
              type="button"
              class="queue-source-pill"
              class:active={!isRoomMode}
              aria-pressed={!isRoomMode}
              onclick={() => roomSync.selectPlaybackSource('personal')}
            >
              <Headphones size={14} aria-hidden="true" />
              <span>{i18n.t('player.source_personal')}</span>
            </button>
          </div>
          {#if roomSync.currentRoom}
            <button
              type="button"
              class="open-room-btn"
              onclick={openRoomView}
            >
              <Radio size={14} aria-hidden="true" />
              <span>{roomSync.currentRoom.meta.name}</span>
            </button>
          {/if}
        </div>
      {/if}
    </div>
  </header>

  {#if isRoomMode}
    <section class="queue-section">
      <h2>{i18n.t('queue.now_playing')}</h2>
      {#if roomSync.currentTrack}
        <div class="track-row playing">
          <div class="track-cover">
            {#if covers.usable(resolveCoverUrl(roomSync.currentTrack.cover_url))}
              <img src={covers.usable(resolveCoverUrl(roomSync.currentTrack.cover_url))} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="placeholder" aria-hidden="true"><Music size={18} /></div>
            {/if}
          </div>
          <div class="track-title-col">
            <span class="title">{roomSync.currentTrack.title}</span>
            <span class="artist">{roomSync.currentTrack.artist}</span>
          </div>
          {#if roomSync.isPlaying}
            <div class="equalizer" aria-hidden="true">
              <span></span><span></span><span></span>
            </div>
          {/if}
        </div>
      {:else}
        <p class="empty-text">{i18n.t('queue.nothing_playing')}</p>
      {/if}
    </section>

    <section class="queue-section">
      <h2>{i18n.t('queue.next_up')}</h2>
      {#if roomSync.queue.length === 0}
        <p class="empty-text">{i18n.t('queue.empty')}</p>
      {:else}
        <div class="track-list">
          {#each roomSync.queue as entry, index (entry.id + '-' + index)}
            <div
              class="track-row"
              class:draggable={roomSync.canManageQueue}
              role="listitem"
              onpointerdown={(e) => handlePointerDown(e, index, roomSync.canManageQueue)}
              onpointermove={handlePointerMove}
              onpointerup={(e) => finishPointerDrag(e, true)}
              onpointercancel={(e) => finishPointerDrag(e, false)}
              class:dragging={draggedIndex === index}
              class:drag-over={dragOverIndex === index && draggedIndex !== null && draggedIndex !== index}
            >
              {#if roomSync.canManageQueue}
                <div class="drag-handle" aria-hidden="true"><GripVertical size={16} /></div>
              {/if}
              <div class="track-cover">
                {#if covers.usable(resolveCoverUrl(entry.cover_url))}
                  <img src={covers.usable(resolveCoverUrl(entry.cover_url))} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
                {:else}
                  <div class="placeholder" aria-hidden="true"><Music size={16} /></div>
                {/if}
              </div>
              <div class="track-title-col">
                <span class="title">{entry.title}</span>
                <span class="artist">{entry.artist}</span>
              </div>
              {#if roomSync.canManageQueue}
                <button
                  type="button"
                  class="play-btn"
                  onclick={() => roomSync.removeFromQueue(entry.position)}
                  aria-label={i18n.t('settings.remove')}
                  title={i18n.t('settings.remove')}
                >
                  <Trash2 size={16} aria-hidden="true" />
                </button>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </section>
  {:else}
    <section class="queue-section">
      <h2>{i18n.t('queue.now_playing')}</h2>
      {#if audioState.currentTrack}
        <div class="track-row playing">
          <div class="track-cover">
            {#if covers.usable(audioState.currentTrack.cover)}
              <img src={covers.usable(audioState.currentTrack.cover)} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
            {:else}
              <div class="placeholder" aria-hidden="true"><Music size={18} /></div>
            {/if}
          </div>
          <div class="track-title-col">
            <span class="title">{audioState.currentTrack.title}</span>
            <span class="artist">{audioState.currentTrack.artist}</span>
          </div>
          <div class="equalizer" aria-hidden="true">
            <span></span><span></span><span></span>
          </div>
        </div>
      {:else}
        <p class="empty-text">{i18n.t('queue.nothing_playing')}</p>
      {/if}
    </section>

    <section class="queue-section">
      <h2>{i18n.t('queue.next_up')}</h2>
      {#if audioState.unplayed.length === 0}
        <p class="empty-text">{i18n.t('queue.empty')}</p>
      {:else}
        <div class="track-list">
          {#each audioState.unplayed as track, index (track.id + '-' + index)}
            <div 
              class="track-row draggable" 
              role="listitem"
              onpointerdown={(e) => handlePointerDown(e, index, true)}
              onpointermove={handlePointerMove}
              onpointerup={(e) => finishPointerDrag(e, true)}
              onpointercancel={(e) => finishPointerDrag(e, false)}
              class:dragging={draggedIndex === index}
              class:drag-over={dragOverIndex === index && draggedIndex !== null && draggedIndex !== index}
            >
              <div class="drag-handle" aria-hidden="true"><GripVertical size={16} /></div>
              <div class="track-cover">
                {#if covers.usable(track.cover)}
                  <img src={covers.usable(track.cover)} alt="" loading="lazy" decoding="async" onerror={covers.handleError} />
                {:else}
                  <div class="placeholder" aria-hidden="true"><Music size={16} /></div>
                {/if}
              </div>
              <div class="track-title-col">
                <span class="title">{track.title}</span>
                <span class="artist">{track.artist}</span>
              </div>
              <button type="button" class="play-btn" onclick={() => playTrack(track, index)} aria-label={i18n.t('queue.play_now')}>
                <Play size={16} aria-hidden="true" />
              </button>
            </div>
          {/each}
        </div>
      {/if}
    </section>
  {/if}
</div>

<style>
  .queue-view {
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    margin-bottom: 24px;
  }

  .header-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 16px;
  }

  .queue-source-bar {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .queue-source-switcher {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 4px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--glass-border);
  }

  .queue-source-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 14px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: background 0.2s ease, color 0.2s ease, box-shadow 0.2s ease;
  }

  .queue-source-pill:hover:not(.active) {
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.05);
  }

  .queue-source-pill.active {
    background: var(--accent-soft);
    color: var(--accent);
    box-shadow: inset 0 0 0 1px var(--accent-border);
  }

  .open-room-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 7px 14px;
    border-radius: 999px;
    border: 1px solid var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: background 0.2s ease, transform 0.2s ease;
  }

  .open-room-btn:hover {
    background: rgba(var(--accent-rgb), 0.26);
  }

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .queue-section {
    margin-bottom: 32px;
  }

  .queue-section h2 {
    font-size: 15px;
    font-weight: 700;
    color: var(--text-h);
    margin-bottom: 12px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--glass-border);
  }

  .empty-text {
    color: var(--text-secondary);
    font-size: 13.5px;
    padding: 16px 18px;
    border-radius: 12px;
    border: 1px dashed var(--glass-border-strong);
    background: rgba(255, 255, 255, 0.02);
  }

  .track-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .track-row {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 9px 14px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.02);
    border: 1px solid transparent;
    transition: background 0.18s ease, border-color 0.18s ease;
  }

  .track-row:hover:not(.playing) {
    background: var(--glass-hover);
    border-color: var(--glass-border);
  }

  .track-row.playing {
    background: rgba(var(--accent-rgb), 0.08);
    border: 1px solid var(--accent-border);
  }

  .draggable {
    cursor: grab;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
  }
  
  .draggable:active {
    cursor: grabbing;
  }

  .dragging {
    opacity: 0.55;
    background: var(--accent-soft) !important;
    border-color: var(--accent-border) !important;
  }

  .drag-over {
    border-color: var(--accent) !important;
    box-shadow: 0 0 0 1px rgba(var(--accent-rgb), 0.45);
  }

  .drag-handle {
    color: var(--text-muted);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: grab;
  }

  .track-cover img {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    object-fit: cover;
    display: block;
  }

  .track-cover .placeholder {
    width: 40px;
    height: 40px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .track-title-col {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }

  .track-title-col .title {
    color: var(--text-h);
    font-weight: 500;
    font-size: 14px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-title-col .artist {
    color: var(--text-secondary);
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  
  .track-row.playing .title {
    color: var(--accent);
  }

  .play-btn {
    background: transparent;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    opacity: 0;
    transition: opacity 0.2s, color 0.2s, background 0.2s;
  }

  .track-row:hover .play-btn,
  .track-row:focus-within .play-btn,
  .play-btn:focus-visible {
    opacity: 1;
  }

  .play-btn:hover {
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.1);
  }

  .equalizer {
    display: inline-flex;
    align-items: flex-end;
    gap: 2px;
    height: 14px;
    margin-right: 8px;
  }

  .equalizer span {
    width: 3px;
    height: 100%;
    background: var(--accent);
    border-radius: 2px;
    animation: equalizer 0.8s ease-in-out infinite alternate;
  }

  .equalizer span:nth-child(2) {
    animation-delay: -0.25s;
  }

  .equalizer span:nth-child(3) {
    animation-delay: -0.5s;
  }

  @media (hover: none) {
    .play-btn {
      opacity: 1;
    }
  }

  @container app-main (inline-size < 640px) {
    .queue-view {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }

    .track-row {
      gap: 10px;
      padding: 8px 10px;
    }
  }

  @media (max-width: 720px) {
    .queue-view {
      padding: 18px 16px;
    }

    .header h1 {
      font-size: 24px;
    }

    .track-row {
      gap: 10px;
      padding: 8px 10px;
    }
  }
</style>
