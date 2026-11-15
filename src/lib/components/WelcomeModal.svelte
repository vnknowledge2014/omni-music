<script lang="ts">
  import { i18n, type Locale } from '../i18n/index.svelte.ts';
  import { Sparkles } from '@lucide/svelte';
  import { fade, scale } from 'svelte/transition';
  import OmniSelect from './OmniSelect.svelte';

  let { onStartTour, onSkipTour } = $props<{
    onStartTour: () => void;
    onSkipTour: () => void;
  }>();

  const languageOptions = $derived<Array<{ value: Locale; label: string }>>([
    { value: 'en', label: i18n.t('settings.language_en') },
    { value: 'vi', label: i18n.t('settings.language_vi') },
    { value: 'zh', label: i18n.t('settings.language_zh') },
  ]);

  function handleKeydown(e: KeyboardEvent) {
    if (e.key !== 'Tab' || !modalEl) return;
    const focusables = modalEl.querySelectorAll<HTMLElement>(
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    );
    if (focusables.length === 0) return;
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  }

  let modalEl: HTMLDivElement | null = $state(null);

  $effect(() => {
    modalEl?.focus();
  });

  function selectLanguage(lang: Locale) {
    i18n.setLocale(lang);
  }
</script>

<div class="welcome-overlay" transition:fade={{ duration: 300 }}>
  <div
    bind:this={modalEl}
    tabindex="-1"
    role="dialog"
    aria-modal="true"
    aria-labelledby="welcome-modal-title"
    class="welcome-modal glass"
    transition:scale={{ duration: 300, start: 0.95 }}
    onkeydown={handleKeydown}
  >
    <div class="welcome-header">
      <div class="icon-wrapper">
        <Sparkles size={30} class="ai-icon" aria-hidden="true" />
      </div>
      <h1 id="welcome-modal-title">{i18n.t('tour.welcome_title')}</h1>
      <p>{i18n.t('tour.welcome_desc')}</p>
    </div>

    <div class="language-selection">
      <span class="setting-label" style="margin-bottom: 8px; display: block; text-align: left; font-size: 0.9rem;">
        {i18n.t('settings.language')}
      </span>
      <OmniSelect
        fullWidth
        preferPlacement="top"
        ariaLabel={i18n.t('settings.language')}
        value={i18n.locale}
        options={languageOptions}
        onchange={(lang) => selectLanguage(lang)}
        testId="welcome-language-select"
      />
    </div>

    <div class="welcome-actions">
      <button type="button" class="btn-skip" onclick={onSkipTour}>{i18n.t('tour.skip')}</button>
      <button type="button" class="btn-start" onclick={onStartTour}>{i18n.t('tour.start')}</button>
    </div>
  </div>
</div>

<style>
  .welcome-overlay {
    position: fixed;
    inset: 0;
    background: rgba(5, 6, 9, 0.72);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    z-index: 10000;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }

  .welcome-modal {
    background: var(--surface-modal);
    border: 1px solid var(--glass-border-strong);
    border-radius: 18px;
    padding: 32px;
    width: 100%;
    max-width: 440px;
    max-inline-size: 100%;
    max-height: 90vh;
    max-block-size: 90dvh;
    overflow-y: auto;
    overscroll-behavior: contain;
    text-align: center;
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    display: flex;
    flex-direction: column;
    gap: 24px;
  }

  .welcome-header h1 {
    font-size: 26px;
    font-weight: 800;
    letter-spacing: -0.03em;
    color: var(--text-h);
    margin: 14px 0 8px;
  }

  .welcome-header p {
    color: var(--text-secondary);
    font-size: 14px;
    line-height: 1.55;
    margin: 0;
  }

  .icon-wrapper {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 60px;
    height: 60px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    border-radius: 18px;
    margin-bottom: 4px;
    color: var(--accent);
  }

  .language-selection {
    text-align: left;
    position: relative;
    z-index: 10;
  }

  .welcome-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    margin-top: 4px;
  }

  .btn-start, .btn-skip {
    flex: 1 1 132px;
    padding: 11px 20px;
    border-radius: 999px;
    font-weight: 700;
    font-size: 14px;
    cursor: pointer;
    transition: background 0.2s ease, transform 0.2s ease, border-color 0.2s ease, box-shadow 0.2s ease;
  }

  .btn-start {
    background: var(--accent);
    color: #06130b;
    border: 1px solid transparent;
    box-shadow: var(--shadow-soft);
  }

  .btn-start:hover {
    background: var(--accent-bright);
    transform: translateY(-1px);
    box-shadow: 0 6px 18px var(--accent-glow);
  }

  .btn-skip {
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border-strong);
    color: var(--text-h);
    font-weight: 600;
  }

  .btn-skip:hover {
    background: rgba(255, 255, 255, 0.1);
    border-color: rgba(255, 255, 255, 0.22);
  }
</style>
