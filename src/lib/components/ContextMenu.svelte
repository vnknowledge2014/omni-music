<script lang="ts">
  import { call, isTauri } from '../backend'
  import { onMount, onDestroy } from 'svelte';
  import { toasts } from '../toastState.svelte.ts';
  import { contextMenuState, closeContextMenu } from '../contextMenu.svelte.ts';
  import { audioState } from '../audio.svelte.ts';
  import { ListPlus, PlaySquare, PlusCircle, RefreshCcw, HardDriveDownload } from '@lucide/svelte';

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
    if (!track) return;
    try {
      await call('convert_stream_to_download', {
        trackId: track.id,
        agentModel: /* resolved by the backend from shared settings */ '',
        apiKey: '',
        apiBaseUrl: /* resolved by the backend from shared settings */ '',
      });
    } catch (e) {
      toasts.error(`Không tải được bài này: ${e}`);
    }
  }

  function addToQueue() {
    if (contextMenuState.track) {
      audioState.addToQueue(contextMenuState.track);
    }
    closeContextMenu();
  }

  // Calculate position to prevent overflowing off-screen
  let posX = $derived(contextMenuState.x);
  let posY = $derived(contextMenuState.y);

  // We can refine position in an effect if we want to check window boundaries
  let styleStr = $derived(`top: ${posY}px; left: ${posX}px;`);
</script>

{#if contextMenuState.isOpen}
  <div class="context-menu glass" bind:this={menuElement} style={styleStr}>
    <ul>
      <li>
        <button onclick={playNext}>
          <PlaySquare size={16} />
          Play Next
        </button>
      </li>
      <li>
        <button onclick={addToQueue}>
          <ListPlus size={16} />
          Add to Queue
        </button>
      </li>
      <!-- Downloading and metadata repair write to the library on this machine,
           so both commands are desktop-only. Offering them in a browser gave a
           raw "not exposed over HTTP" error on click. -->
      {#if isTauri() && contextMenuState.track?.source_type === 'stream'}
        <li class="divider"></li>
        <li>
          <button onclick={downloadStream}>
            <HardDriveDownload size={16} />
            Tải về máy (giữ vĩnh viễn)
          </button>
        </li>
      {/if}
      {#if isTauri() && contextMenuState.track?.source_type !== 'stream'}
        <li class="divider"></li>
        <li>
          <button onclick={() => {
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
              }).catch((e) => { console.error('Fix metadata error:', e); toasts.error(`Không sửa được metadata: ${e}`); });
            }
            closeContextMenu();
          }}>
            <RefreshCcw size={16} />
            Fix Metadata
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
    min-width: 200px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    box-shadow: 0 8px 32px rgba(0,0,0,0.5);
    padding: 6px 0;
    /* Adjust origin so it pops outwards */
    transform-origin: top left;
    animation: popIn 0.15s ease-out;
  }

  @keyframes popIn {
    from {
      opacity: 0;
      transform: scale(0.95);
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
  }

  .context-menu li button {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 10px 16px;
    background: transparent;
    border: none;
    color: var(--text-h);
    font-size: 14px;
    text-align: left;
    cursor: pointer;
    transition: background 0.1s;
  }

  .context-menu li button:hover {
    background: var(--glass-hover);
  }

  .context-menu li.divider {
    height: 1px;
    background: var(--glass-border);
    margin: 4px 0;
  }
</style>
