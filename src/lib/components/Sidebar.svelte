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

  <nav class="nav" aria-label="Main navigation">
    <ul>
      {#each menuItems as item (item.id)}
        <li>
          <button
            id={item.id === 'download' ? 'tour-download' : (item.id === 'shazam' ? 'tour-shazam' : undefined)}
            data-testid={`nav-${item.id}`}
            type="button"
            class="nav-link"
            class:active={activeId === item.id}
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
      <button class="pill" class:active={activePill === 'All'} onclick={() => selectPill('All')}>All</button>
      <button class="pill" class:active={activePill === 'Focus'} onclick={() => selectPill('Focus')}>Focus</button>
      <button class="pill" class:active={activePill === 'Workout'} onclick={() => selectPill('Workout')}>Workout</button>
      <button class="pill" class:active={activePill === 'Relax'} onclick={() => selectPill('Relax')}>Relax</button>
    </div>
  </div>
  {/if}

  <div class="sidebar-spacer"></div>

  {#if innerWidth >= 950}
    <button class="collapse-toggle" onclick={() => isManuallyCollapsed = !isManuallyCollapsed} title={isCollapsed ? i18n.t('sidebar.expand') : i18n.t('sidebar.collapse')}>
      {#if isCollapsed}
        <PanelLeftOpen size="18" />
      {:else}
        <PanelLeftClose size="18" />
        <span class="collapse-label">{i18n.t('sidebar.collapse')}</span>
      {/if}
    </button>
  {/if}
</aside>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    gap: 28px;
    width: 250px;
    min-width: 250px;
    height: 100%;
    padding: 26px 18px;
    box-sizing: border-box;
    border-right: 1px solid var(--glass-border);
    overflow-y: auto;
    transition: width 0.3s cubic-bezier(0.4, 0, 0.2, 1), min-width 0.3s cubic-bezier(0.4, 0, 0.2, 1);
  }

  /* Hide scrollbar for Chrome, Safari and Opera (Tauri WebView) */
  .sidebar::-webkit-scrollbar {
    display: none;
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
    gap: 6px;
  }

  .nav-link {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    padding: 11px 14px;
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
    margin-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    border-top: 1px solid var(--glass-border);
    padding-top: 24px;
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
    font-size: 0.85rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .pill:hover {
    background: rgba(255, 255, 255, 0.1);
    color: var(--text-h);
  }

  .pill.active {
    background: var(--text-h);
    color: #000;
    border-color: var(--text-h);
  }
</style>
