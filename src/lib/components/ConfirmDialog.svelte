<script lang="ts">
  import { onMount } from 'svelte'
  import { fade, scale } from 'svelte/transition'
  import { AlertTriangle } from '@lucide/svelte'
  import { confirmState, registerConfirmHost, answerConfirm } from '../dialogs.svelte.ts'

  // Only the first question is on screen; the rest wait their turn.
  const current = $derived(confirmState.queue[0] ?? null)
  let cancelButton: HTMLButtonElement | null = $state(null)

  onMount(() => registerConfirmHost())

  // Focus lands on Cancel, not Confirm: a stray Enter must not delete anything.
  $effect(() => {
    if (current && cancelButton) cancelButton.focus()
  })

  function answer(value: boolean) {
    if (current) answerConfirm(current.id, value)
  }

  function onKeydown(e: KeyboardEvent) {
    if (!current) return
    if (e.key === 'Escape') {
      e.preventDefault()
      answer(false)
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if current}
  <!-- The backdrop is deliberately inert: a mis-click outside must not count
       as either answer when the thing being confirmed cannot be undone. -->
  <div class="confirm-overlay" transition:fade={{ duration: 150 }}>
    <div
      class="confirm-modal glass"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="confirm-title"
      aria-describedby="confirm-message"
      transition:scale={{ duration: 180, start: 0.96 }}
    >
      <div class="confirm-head">
        <div class="confirm-icon" class:danger={current.danger}>
          <AlertTriangle size={20} />
        </div>
        <h2 id="confirm-title">{current.title}</h2>
      </div>

      <p id="confirm-message">{current.message}</p>

      <div class="confirm-actions">
        <button class="btn-secondary" bind:this={cancelButton} onclick={() => answer(false)}>
          {current.cancelLabel}
        </button>
        <button
          class="btn-primary"
          class:danger={current.danger}
          onclick={() => answer(true)}
        >
          {current.okLabel}
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .confirm-overlay {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    z-index: 11000;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
  }

  .confirm-modal {
    border-radius: 16px;
    padding: 24px;
    width: 100%;
    max-width: 420px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    box-shadow: 0 24px 48px rgba(0, 0, 0, 0.5);
  }

  .confirm-head {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .confirm-icon {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: 12px;
    background: var(--accent-soft);
    color: var(--accent);
    flex-shrink: 0;
  }

  .confirm-icon.danger {
    background: rgba(255, 85, 85, 0.16);
    color: var(--text-error);
  }

  h2 {
    margin: 0;
    font-size: 1.05rem;
    color: var(--text-h);
  }

  p {
    margin: 0;
    color: var(--text-secondary);
    font-size: 0.92rem;
    line-height: 1.55;
    /* Messages carry their own line breaks. */
    white-space: pre-line;
    word-break: break-word;
  }

  .confirm-actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 4px;
  }

  .confirm-actions :global(button) {
    justify-content: center;
  }

  .btn-primary.danger {
    background: var(--text-error);
    color: #fff;
  }

  .btn-primary.danger:hover {
    background: #ff6f6f;
  }
</style>
