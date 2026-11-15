<script lang="ts">
  import { call, isTauri } from '../backend'
  import { authState } from '../authState.svelte.ts'
  import { onMount, onDestroy } from 'svelte';
  import { toasts } from '../toastState.svelte.ts';
  import { contextMenuState, closeContextMenu } from '../contextMenu.svelte.ts';
  import { audioState } from '../audio.svelte.ts';
  import { ListPlus, PlaySquare, RefreshCcw, HardDriveDownload } from '@lucide/svelte';
  import { i18n } from '../i18n/index.svelte.ts';

  let menuElement: HTMLElement | null = $state(null);

  function handleClickOutside(e: MouseEvent) {
    if (contextMenuState.isOpen && menuElement && !menuElement.contains(e.target as Node)) {
      closeContextMenu();
    }
  }

  // Named so it can actually be removed again — the previous inline closure
  // was registered on every mount and never unregistered.
  function handleContextMenuOutside(e: MouseEvent) {
    // Never close on the click that just opened it: the menu is rendered
    // before this bubble listener runs, so "outside" is trivially true for the
    // row that was right-clicked.
    if (e.timeStamp === contextMenuState.openedBy) return;
    if (contextMenuState.isOpen && menuElement && !menuElement.contains(e.target as Node)) {
      closeContextMenu();
    }
  }

  onMount(() => {
    document.addEventListener('click', handleClickOutside);
    document.addEventListener('contextmenu', handleContextMenuOutside);
  });

  onDestroy(() => {
    document.removeEventListener('click', handleClickOutside);
    document.removeEventListener('contextmenu', handleContextMenuOutside);
  });

  function playNext() {
    if (contextMenuState.track) {
      audioState.insertNext(contextMenuState.track);
    }
    closeContextMenu();
  }

  /**
   * `convert_stream_to_download` has existed in the backend since day one but
   * nothing ever called it — there was no way to keep a streamed track.
   */
  async function downloadStream() {
    const track = contextMenuState.track;
    closeContextMenu();
    if (!track || !isTauri() || !authState.canWrite) return;
    try {
      await call('convert_stream_to_download', {
        trackId: track.id,
        agentModel: /* resolved by the backend from shared settings */ '',
        apiKey: '',
        apiBaseUrl: /* resolved by the backend from shared settings */ '',
      });
    } catch (e) {
      toasts.error(i18n.t('context_menu.download_failed', { error: String(e) }));
    }
  }

  function addToQueue() {
    if (contextMenuState.track) {
      audioState.addToQueue(contextMenuState.track);
    }
    closeContextMenu();
  }

  // Clamp coordinates against viewport edges so menus near bottom/right never clip off-screen
  let menuWidth = $state(220);
  let menuHeight = $state(160);

  $effect(() => {
    if (contextMenuState.isOpen && menuElement) {
      void contextMenuState.x;
      void contextMenuState.y;
      const rect = menuElement.getBoundingClientRect();
      if (rect.width > 0) menuWidth = rect.width;
      if (rect.height > 0) menuHeight = rect.height;
    }
  });

  let posX = $derived.by(() => {
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
    const pad = 8;
    return Math.max(pad, Math.min(contextMenuState.x, Math.max(pad, vw - menuWidth - pad)));
  });

  let posY = $derived.by(() => {
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const pad = 8;
    return Math.max(pad, Math.min(contextMenuState.y, Math.max(pad, vh - menuHeight - pad)));
  });

  let styleStr = $derived(`top: ${posY}px; left: ${posX}px;`);
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && contextMenuState.isOpen) {
      closeContextMenu();
    }
  }}
/>

{#if contextMenuState.isOpen}
  <div class="context-menu glass" role="menu" bind:this={menuElement} style={styleStr}>
    <ul>
      {#if authState.canPlayback || authState.isGuest}
        <li>
          <button type="button" onclick={playNext}>
            <PlaySquare size={16} aria-hidden="true" />
            {i18n.t('context_menu.play_next')}
          </button>
        </li>
        <li>
          <button type="button" onclick={addToQueue}>
            <ListPlus size={16} aria-hidden="true" />
            {i18n.t('context_menu.add_to_queue')}
          </button>
        </li>
      {/if}
      <!-- Downloading and metadata repair write to the library on this machine,
           so both commands are desktop-only. Offering them in a browser gave a
           raw "not exposed over HTTP" error on click. -->
      {#if isTauri() && authState.canWrite && contextMenuState.track?.source_type === 'stream'}
        <li class="divider"></li>
        <li>
          <button type="button" onclick={downloadStream}>
            <HardDriveDownload size={16} />
            {i18n.t('context_menu.download_offline')}
          </button>
        </li>
      {/if}
      {#if isTauri() && authState.canWrite && contextMenuState.track?.source_type !== 'stream'}
        <li class="divider"></li>
        <li>
          <button type="button" onclick={() => {
            if (contextMenuState.track) {
              const track = contextMenuState.track!;
              // Dispatch event so MainView shows progress toast
              document.dispatchEvent(new CustomEvent('fixMetadataStarted', { 
                detail: { trackId: track.id, trackName: `${track.title} — ${track.artist}` }
              }));
              call('fix_metadata', {
                trackId: track.id,
                filePath: track.file_path,
                title: track.title,
                artist: track.artist,
                agentModel: /* resolved by the backend from shared settings */ '',
                apiKey: /* API key lives in the OS keychain; Rust resolves it. */ '',
                apiBaseUrl: /* resolved by the backend from shared settings */ ''
              }).catch((e) => { console.error('Fix metadata error:', e); toasts.error(i18n.t('context_menu.fix_failed', { error: String(e) })); });
            }
            closeContextMenu();
          }}>
            <RefreshCcw size={16} />
            {i18n.t('context_menu.fix_metadata')}
          </button>
        </li>
      {/if}
      <!-- Future: Add to Playlist -->
    </ul>
  </div>
{/if}

<style>
  .context-menu {
    position: fixed;
    z-index: 9999;
    min-width: 212px;
    background: var(--surface-menu);
    border: 1px solid var(--glass-border-strong);
    border-radius: 12px;
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.52);
    padding: 6px;
    /* Adjust origin so it pops outwards */
    transform-origin: top left;
    animation: popIn 0.15s ease-out;
  }

  @keyframes popIn {
    from {
      opacity: 0;
      transform: scale(0.96);
    }
    to {
      opacity: 1;
      transform: scale(1);
    }
  }

  .context-menu ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .context-menu li button {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 9px 12px;
    background: transparent;
    border: none;
    border-radius: 8px;
    color: var(--text-h);
    font-size: 13.5px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background 0.14s ease, color 0.14s ease;
  }

  .context-menu li button:hover {
    background: var(--glass-hover);
  }

  .context-menu li.divider {
    height: 1px;
    background: var(--glass-border);
    margin: 4px 6px;
  }
</style>
