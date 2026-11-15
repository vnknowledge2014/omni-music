<script lang="ts">
  import { toasts } from '../toastState.svelte.ts'
  import { CircleCheck, CircleAlert, Info, X } from '@lucide/svelte'
  import { i18n } from '../i18n/index.svelte.ts'
</script>

{#if toasts.items.length > 0}
  <div class="toast-host" role="status" aria-live="polite">
    {#each toasts.items as toast (toast.id)}
      <div class="toast {toast.kind} fade-in">
        <span class="toast-icon">
          {#if toast.kind === 'success'}<CircleCheck size={16} />
          {:else if toast.kind === 'error'}<CircleAlert size={16} />
          {:else}<Info size={16} />{/if}
        </span>
        <span class="toast-msg">{toast.message}</span>
        <button type="button" class="toast-close" aria-label={i18n.t('common.close')} onclick={() => toasts.dismiss(toast.id)}>
          <X size={14} />
        </button>
      </div>
    {/each}
  </div>
{/if}

<style>
  .toast-host {
    position: fixed;
    bottom: 118px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 10500;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    inline-size: max-content;
    max-inline-size: min(440px, calc(100% - 32px));
    pointer-events: none;
  }
  @media (max-width: 720px) {
    .toast-host {
      bottom: 132px;
    }
  }
  .toast {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 12px 14px;
    border-radius: 10px;
    background: rgba(28, 28, 32, 0.96);
    border: 1px solid var(--glass-border);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.45);
    backdrop-filter: blur(12px);
    color: var(--text-main);
    font-size: 13px;
    line-height: 1.45;
    pointer-events: auto;
  }
  .toast.success { border-left: 3px solid var(--accent); }
  .toast.error { border-left: 3px solid #ff6b6b; }
  .toast.info { border-left: 3px solid #6ba8ff; }
  .toast-icon { flex-shrink: 0; margin-top: 1px; }
  .toast.success .toast-icon { color: var(--accent); }
  .toast.error .toast-icon { color: #ff6b6b; }
  .toast.info .toast-icon { color: #6ba8ff; }
  .toast-msg { flex: 1; word-break: break-word; }
  .toast-close {
    flex-shrink: 0;
    background: transparent;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    padding: 0;
    line-height: 1;
  }
  .toast-close:hover { color: var(--text-main); }
</style>
