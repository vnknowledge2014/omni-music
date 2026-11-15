<script lang="ts">
  import type { Component } from 'svelte'
  import { PanelLeftClose, PanelLeftOpen } from '@lucide/svelte'

  export interface MenuItem {
    id: string
    label: string
    icon?: Component
  }

  interface Props {
    menuItems?: MenuItem[]
    activeId?: string
    activePill?: string
  }

  let { menuItems = [], activeId = $bindable('home'), activePill = $bindable('All') }: Props = $props()

  let innerWidth = $state(window.innerWidth);
  let isManuallyCollapsed = $state(false);
  let isCollapsed = $derived(innerWidth < 950 ? true : isManuallyCollapsed);

  const select = (id: string) => {
    activeId = id
    activePill = 'All' // Reset pill when navigating
  }
  
  const selectPill = (pill: string) => {
    activePill = pill
    activeId = 'home' // Go to home to see the space
  }
  import { i18n } from '../i18n/index.svelte.ts'
</script>

<svelte:window bind:innerWidth />

<aside id="tour-sidebar" class="sidebar glass" class:collapsed={isCollapsed}>
  {#if !isCollapsed}
    <div class="logo">
      <img src="/app-icon.png" alt="Logo" class="logo-icon" />
      <span class="logo-text">Omni Music</span>
    </div>
  {:else}
    <div class="logo collapsed-logo">
      <img src="/app-icon.png" alt="Logo" class="logo-icon" />
    </div>
  {/if}

  <nav class="nav" aria-label={i18n.t('sidebar.nav_label')}>
    <ul>
      {#each menuItems as item (item.id)}
        <li>
          <button
            id={item.id === 'download' ? 'tour-download' : (item.id === 'shazam' ? 'tour-shazam' : undefined)}
            data-testid={`nav-${item.id}`}
            type="button"
            class="nav-link"
            class:active={activeId === item.id}
            aria-current={activeId === item.id ? 'page' : undefined}
            aria-label={isCollapsed ? item.label : undefined}
            onclick={() => select(item.id)}
            title={isCollapsed ? item.label : undefined}
          >
            {#if item.icon}
              {@const Icon = item.icon}
              <span class="nav-icon" aria-hidden="true">
                <Icon size="20" />
              </span>
            {/if}
            {#if !isCollapsed}
              <span class="nav-label fade-in">{item.label}</span>
            {/if}
          </button>
        </li>
      {/each}
    </ul>
  </nav>

  {#if !isCollapsed}
  <div class="library-section fade-in">
    <div class="library-header">
      <span class="section-title">{i18n.t('sidebar.omni_ai_spaces')}</span>
    </div>
    <div class="pill-filters">
      <button class="pill" class:active={activePill === 'All'} onclick={() => selectPill('All')}>{i18n.t('spaces.all')}</button>
      <button class="pill" class:active={activePill === 'Focus'} onclick={() => selectPill('Focus')}>{i18n.t('spaces.focus')}</button>
      <button class="pill" class:active={activePill === 'Workout'} onclick={() => selectPill('Workout')}>{i18n.t('spaces.workout')}</button>
      <button class="pill" class:active={activePill === 'Relax'} onclick={() => selectPill('Relax')}>{i18n.t('spaces.relax')}</button>
    </div>
  </div>
  {:else}
  <div class="library-section collapsed-spaces">
    <button
      type="button"
      class="collapsed-space-cycle"
      title={`${i18n.t('sidebar.omni_ai_spaces')}: ${activePill === 'Focus' ? i18n.t('spaces.focus') : activePill === 'Workout' ? i18n.t('spaces.workout') : activePill === 'Relax' ? i18n.t('spaces.relax') : i18n.t('spaces.all')}`}
      aria-label={`${i18n.t('sidebar.omni_ai_spaces')}: ${activePill === 'Focus' ? i18n.t('spaces.focus') : activePill === 'Workout' ? i18n.t('spaces.workout') : activePill === 'Relax' ? i18n.t('spaces.relax') : i18n.t('spaces.all')}`}
      onclick={() => {
        const order = ['All', 'Focus', 'Workout', 'Relax'] as const
        const idx = (order as readonly string[]).indexOf(activePill)
        selectPill(order[(idx + 1) % order.length])
      }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M12 3l1.9 5.8L20 11l-6.1 2.2L12 19l-1.9-5.8L4 11l6.1-2.2z" />
      </svg>
      {#if activePill !== 'All'}
        <span class="collapsed-space-dot" aria-hidden="true"></span>
      {/if}
    </button>
  </div>
  {/if}

  <div class="sidebar-spacer"></div>

  {#if innerWidth >= 950}
    <button
      type="button"
      class="collapse-toggle"
      onclick={() => isManuallyCollapsed = !isManuallyCollapsed}
      aria-label={isCollapsed ? i18n.t('sidebar.expand') : i18n.t('sidebar.collapse')}
      title={isCollapsed ? i18n.t('sidebar.expand') : i18n.t('sidebar.collapse')}
    >
      {#if isCollapsed}
        <PanelLeftOpen size="18" aria-hidden="true" />
      {:else}
        <PanelLeftClose size="18" aria-hidden="true" />
        <span class="collapse-label">{i18n.t('sidebar.collapse')}</span>
      {/if}
    </button>
  {/if}
</aside>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    gap: 12px;
    width: 250px;
    min-width: 250px;
    min-height: 0;
    height: 100%;
    padding: 18px 14px 12px;
    box-sizing: border-box;
    border-right: 1px solid var(--glass-border);
    overflow: hidden;
    overscroll-behavior: contain;
    transition: width 0.3s cubic-bezier(0.4, 0, 0.2, 1), min-width 0.3s cubic-bezier(0.4, 0, 0.2, 1);
  }

  .logo {
    flex-shrink: 0;
  }

  .nav {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    overscroll-behavior: contain;
    scrollbar-gutter: stable;
    scrollbar-width: thin;
    scrollbar-color: rgba(255, 255, 255, 0.18) transparent;
  }

  .nav::-webkit-scrollbar {
    width: 5px;
  }

  .nav::-webkit-scrollbar-thumb {
    background: rgba(255, 255, 255, 0.18);
    border-radius: 999px;
  }

  .nav::-webkit-scrollbar-thumb:hover {
    background: rgba(255, 255, 255, 0.32);
  }

  .sidebar.collapsed {
    width: 80px;
    min-width: 80px;
    padding: 26px 12px;
    align-items: center;
  }

  .logo {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 12px;
    font-weight: 800;
    font-size: 20px;
    color: var(--text-h);
    letter-spacing: -0.02em;
    overflow: hidden;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .collapsed-logo {
    justify-content: center;
    padding: 0;
  }

  .sidebar-spacer {
    flex: 1 1 auto;
  }

  .collapse-toggle {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 10px 14px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: transparent;
    color: var(--text-muted);
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    transition: color 0.2s ease, background 0.2s ease;
    flex-shrink: 0;
  }

  .sidebar.collapsed .collapse-toggle {
    justify-content: center;
    padding: 10px;
  }

  .collapse-toggle:hover {
    color: var(--text-h);
    background: var(--glass-raised);
  }

  .logo-icon {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    object-fit: cover;
    flex-shrink: 0;
  }

  .nav ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .nav-link {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    padding: 9px 12px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 15px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition:
      color 0.2s ease,
      background 0.2s ease,
      border-color 0.2s ease;
    overflow: hidden;
    white-space: nowrap;
  }

  .sidebar.collapsed .nav-link {
    padding: 11px;
    justify-content: center;
  }

  .sidebar.collapsed .nav-icon {
    margin: 0;
  }

  .nav-link:hover {
    color: var(--text-h);
    background: var(--glass-raised);
    border-color: var(--glass-border);
  }

  .nav-link.active {
    color: var(--text-h);
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .nav-icon {
    display: inline-flex;
    justify-content: center;
    align-items: center;
    width: 24px;
    height: 24px;
    font-size: 18px;
    line-height: 1;
  }

  .nav-label {
    line-height: 1;
  }

  .library-section {
    flex-shrink: 0;
    margin-top: 4px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    border-top: 1px solid var(--glass-border);
    padding-top: 12px;
  }

  .collapsed-spaces {
    align-items: center;
    padding-top: 10px;
  }

  .collapsed-space-cycle {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    border: 1px solid var(--glass-border);
    background: rgba(255, 255, 255, 0.04);
    color: var(--text-secondary, #a1a1aa);
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease, border-color 0.15s ease;
  }

  .collapsed-space-cycle:hover {
    background: rgba(255, 255, 255, 0.1);
    color: var(--text-primary, #fff);
    border-color: rgba(29, 185, 84, 0.4);
  }

  .collapsed-space-dot {
    position: absolute;
    top: 6px;
    right: 6px;
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: var(--accent-color, #1db954);
  }

  .collapse-toggle {
    flex-shrink: 0;
  }

  .library-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 4px;
  }

  .section-title {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    color: var(--text-muted);
  }

  .pill-filters {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .pill {
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    color: var(--text-secondary);
    padding: 6px 14px;
    border-radius: 999px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition:
      background 0.18s ease,
      border-color 0.18s ease,
      color 0.18s ease;
  }

  .pill:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .pill.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent-border);
  }

  .sidebar-spacer {
    display: none;
  }

  @media (max-height: 820px) {
    .sidebar {
      gap: 10px;
      padding: 14px 12px 10px;
    }

    .nav ul {
      gap: 2px;
    }

    .nav-link {
      padding: 7px 12px;
    }

    .library-section {
      gap: 8px;
      padding-top: 10px;
      margin-top: 2px;
    }
  }

  @media (max-width: 720px) {
    .sidebar {
      width: 100%;
      min-width: auto;
      height: auto;
      flex-direction: row;
      align-items: center;
      justify-content: space-between;
      gap: 10px;
      padding: 10px 14px;
      overflow: visible;
    }

    .nav {
      flex: 1 1 auto;
      min-width: 0;
      overflow-x: auto;
      overflow-y: hidden;
    }

    .nav-link {
      flex-shrink: 0;
      width: auto;
    }

    .sidebar-spacer,
    .collapsed-spaces {
      display: none;
    }
  }
</style>
