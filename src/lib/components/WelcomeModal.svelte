<script lang="ts">
  import { onMount } from 'svelte';
  import { i18n, type Locale } from '../i18n/index.svelte.ts';
  import { Check, ChevronDown, Sparkles } from '@lucide/svelte';
  import { fade, scale } from 'svelte/transition';

  let { onStartTour, onSkipTour } = $props<{
    onStartTour: () => void;
    onSkipTour: () => void;
  }>();
  let isLanguageOpen = $state(false);

  function selectLanguage(lang: Locale) {
    i18n.setLocale(lang);
    isLanguageOpen = false;
  }
</script>

<div class="welcome-overlay" transition:fade={{ duration: 300 }}>
  <div class="welcome-modal glass" transition:scale={{ duration: 300, start: 0.95 }}>
    <div class="welcome-header">
      <div class="icon-wrapper">
        <Sparkles size={32} class="ai-icon" />
      </div>
      <h1 class="text-gradient">{i18n.t('tour.welcome_title')}</h1>
      <p>{i18n.t('tour.welcome_desc')}</p>
    </div>

    <div class="language-selection">
      <span class="setting-label" style="margin-bottom: 8px; display: block; text-align: left; font-size: 0.9rem;">
        {i18n.t('settings.language')}
      </span>
      <div class="custom-select">
        <button class="select-trigger" onclick={() => (isLanguageOpen = !isLanguageOpen)}>
          {i18n.locale === 'en'
            ? i18n.t('settings.language_en')
            : i18n.locale === 'zh'
              ? i18n.t('settings.language_zh')
              : i18n.t('settings.language_vi')}
          <ChevronDown size={16} />
        </button>
        {#if isLanguageOpen}
          <div
            class="backdrop"
            onclick={() => (isLanguageOpen = false)}
            onkeydown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') isLanguageOpen = false;
            }}
            role="button"
            tabindex="-1"
            aria-label="Close"
          ></div>
          <div class="select-options fade-in" style="bottom: 100%; top: auto; margin-bottom: 8px;">
            <button
              class="option-item {i18n.locale === 'en' ? 'selected' : ''}"
              onclick={() => selectLanguage('en')}
            >
              {i18n.t('settings.language_en')}
              {#if i18n.locale === 'en'}<Check size={16} class="check-icon" />{/if}
            </button>
            <button
              class="option-item {i18n.locale === 'vi' ? 'selected' : ''}"
              onclick={() => selectLanguage('vi')}
            >
              {i18n.t('settings.language_vi')}
              {#if i18n.locale === 'vi'}<Check size={16} class="check-icon" />{/if}
            </button>
            <button
              class="option-item {i18n.locale === 'zh' ? 'selected' : ''}"
              onclick={() => selectLanguage('zh')}
            >
              {i18n.t('settings.language_zh')}
              {#if i18n.locale === 'zh'}<Check size={16} class="check-icon" />{/if}
            </button>
          </div>
        {/if}
      </div>
    </div>

    <div class="welcome-actions">
      <button class="btn-skip" onclick={onSkipTour}>{i18n.t('tour.done')} / Skip</button>
      <button class="btn-start" onclick={onStartTour}>{i18n.t('tour.next')} / Start</button>
    </div>
  </div>
</div>

<style>
  .welcome-overlay {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background: rgba(0, 0, 0, 0.7);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    z-index: 10000;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .welcome-modal {
    background: rgba(30, 30, 30, 0.8);
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 16px;
    padding: 32px;
    width: 90%;
    max-width: 440px;
    text-align: center;
    box-shadow: 0 24px 48px rgba(0, 0, 0, 0.5);
    display: flex;
    flex-direction: column;
    gap: 24px;
  }

  .welcome-header h1 {
    font-size: 1.8rem;
    margin: 16px 0 8px;
  }

  .welcome-header p {
    color: var(--text-muted);
    line-height: 1.5;
    margin: 0;
  }

  .icon-wrapper {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 64px;
    height: 64px;
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.1);
    border-radius: 50%;
    margin-bottom: 8px;
    color: var(--accent);
  }

  .language-selection {
    text-align: left;
    position: relative;
    z-index: 10;
  }

  .welcome-actions {
    display: flex;
    gap: 12px;
    margin-top: 8px;
  }

  .btn-start, .btn-skip {
    flex: 1;
    padding: 12px;
    border-radius: 8px;
    font-weight: 600;
    font-size: 1rem;
    cursor: pointer;
    transition: all 0.2s;
    border: none;
  }

  .btn-start {
    background: var(--accent);
    color: #000;
  }

  .btn-start:hover {
    transform: translateY(-2px);
    box-shadow: 0 4px 12px rgba(var(--accent-rgb, 29, 185, 84), 0.3);
  }

  .btn-skip {
    background: rgba(255, 255, 255, 0.1);
    color: white;
  }

  .btn-skip:hover {
    background: rgba(255, 255, 255, 0.15);
  }

  /* Custom Select Styles (Reused from SettingsView) */
  .custom-select {
    position: relative;
    width: 100%;
  }
  .select-trigger {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px 14px;
    background: rgba(0, 0, 0, 0.2);
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    color: var(--text-h);
    font-size: 0.95rem;
    cursor: pointer;
    transition: all 0.2s;
  }
  .select-trigger:hover {
    border-color: rgba(255, 255, 255, 0.2);
  }
  .select-options {
    position: absolute;
    left: 0;
    right: 0;
    background: #222;
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    overflow: hidden;
    z-index: 100;
    box-shadow: 0 10px 24px rgba(0, 0, 0, 0.5);
  }
  .option-item {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px 14px;
    background: none;
    border: none;
    color: var(--text-muted);
    font-size: 0.95rem;
    text-align: left;
    cursor: pointer;
    transition: all 0.2s;
  }
  .option-item:hover {
    background: rgba(255, 255, 255, 0.05);
    color: var(--text-h);
  }
  .option-item.selected {
    color: var(--accent);
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.05);
  }
  :global(.check-icon) {
    color: var(--accent);
  }
  .backdrop {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 90;
  }
  .fade-in {
    animation: fadeIn 0.2s ease-out;
  }
  @keyframes fadeIn {
    from { opacity: 0; transform: translateY(-4px); }
    to { opacity: 1; transform: translateY(0); }
  }
</style>
