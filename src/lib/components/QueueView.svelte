<script lang="ts">
  import { audioState } from '../audio.svelte.ts';
  import { ListMusic, Play, GripVertical } from '@lucide/svelte';
  
  let draggedIndex: number | null = $state(null);

  function playTrack(track: any, index: number) {
    // Works while mirroring too: `playQueued` forwards a "jump to this track"
    // to the device that owns the queue instead of dropping the click.
    audioState.playQueued(track, index);
  }

  function handleDragStart(e: DragEvent, index: number) {
    draggedIndex = index;
    if (e.dataTransfer) {
      e.dataTransfer.effectAllowed = 'move';
      // Required for Firefox
      e.dataTransfer.setData('text/plain', index.toString());
    }
  }

  function handleDragOver(e: DragEvent) {
    e.preventDefault();
    if (e.dataTransfer) {
      e.dataTransfer.dropEffect = 'move';
    }
  }

  function handleDrop(e: DragEvent, dropIndex: number) {
    e.preventDefault();
    if (draggedIndex !== null && draggedIndex !== dropIndex) {
      audioState.reorderUnplayed(draggedIndex, dropIndex);
    }
    draggedIndex = null;
  }
</script>

<div class="queue-view">
  <header class="header">
    <h1>Play Queue</h1>
  </header>

  <section class="queue-section">
    <h2>Now Playing</h2>
    {#if audioState.currentTrack}
      <div class="track-row playing">
        <div class="track-cover">
          {#if audioState.currentTrack.cover}
            <img src={audioState.currentTrack.cover} alt="" />
          {:else}
            <div class="placeholder"><ListMusic size={20} /></div>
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
      <p class="empty-text">Nothing is playing right now.</p>
    {/if}
  </section>

  <section class="queue-section">
    <h2>Next Up</h2>
    {#if audioState.unplayed.length === 0}
      <p class="empty-text">The queue is empty.</p>
    {:else}
      <div class="track-list">
        {#each audioState.unplayed as track, index (track.id + '-' + index)}
          <div 
            class="track-row draggable" 
            role="listitem"
            draggable="true"
            ondragstart={(e) => handleDragStart(e, index)}
            ondragover={handleDragOver}
            ondrop={(e) => handleDrop(e, index)}
            ondragend={() => draggedIndex = null}
            class:dragging={draggedIndex === index}
          >
            <div class="drag-handle"><GripVertical size={16} /></div>
            <div class="track-cover">
              {#if track.cover}
                <img src={track.cover} alt="" />
              {:else}
                <div class="placeholder"><ListMusic size={16} /></div>
              {/if}
            </div>
            <div class="track-title-col">
              <span class="title">{track.title}</span>
              <span class="artist">{track.artist}</span>
            </div>
            <button class="play-btn" onclick={() => playTrack(track, index)} aria-label="Play now">
              <Play size={16} />
            </button>
          </div>
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .queue-view {
    padding: 24px 32px;
    height: 100%;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    margin-bottom: 32px;
  }

  .header h1 {
    margin: 0;
    font-size: 32px;
    font-weight: 800;
    letter-spacing: -0.02em;
    color: var(--text-h);
  }

  .queue-section {
    margin-bottom: 40px;
  }

  .queue-section h2 {
    font-size: 16px;
    font-weight: 700;
    color: var(--text-h);
    margin-bottom: 16px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--glass-border);
  }

  .empty-text {
    color: var(--text-secondary);
    font-size: 14px;
  }

  .track-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .track-row {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 8px 12px;
    border-radius: 8px;
    background: transparent;
    transition: background 0.2s;
  }

  .track-row:hover:not(.playing) {
    background: var(--glass-hover);
  }

  .track-row.playing {
    background: var(--glass-raised);
    border: 1px solid var(--accent-border);
  }

  .draggable {
    cursor: grab;
  }
  
  .draggable:active {
    cursor: grabbing;
  }

  .dragging {
    opacity: 0.5;
    background: var(--glass-raised) !important;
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
    border-radius: 4px;
    object-fit: cover;
  }

  .track-cover .placeholder {
    width: 40px;
    height: 40px;
    border-radius: 4px;
    background: rgba(255, 255, 255, 0.05);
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

  .track-row:hover .play-btn {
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
</style>
