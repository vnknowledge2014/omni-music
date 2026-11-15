<script lang="ts" module>
  export interface OmniSelectOption<V extends string = string> {
    value: V
    label: string
    disabled?: boolean
  }
</script>

<script lang="ts" generics="T extends string = string">
  import { Check, ChevronDown } from '@lucide/svelte'
  import { portalToBody } from '../actions/portal'
  import { tick } from 'svelte'
  import { i18n } from '../i18n/index.svelte'

  interface Props {
    options: OmniSelectOption<T>[]
    value?: T
    onchange?: (value: T) => void
    id?: string
    ariaLabel?: string
    disabled?: boolean
    active?: boolean
    size?: 'sm' | 'md'
    fullWidth?: boolean
    minMenuWidth?: number
    preferPlacement?: 'auto' | 'top' | 'bottom'
    class?: string
    testId?: string
  }

  let {
    options,
    value = $bindable('' as T),
    onchange,
    id,
    ariaLabel,
    disabled = false,
    active = false,
    size = 'md',
    fullWidth = false,
    minMenuWidth = 156,
    preferPlacement = 'auto',
    class: className = '',
    testId,
  }: Props = $props()

  const uid = `omni-select-${Math.random().toString(36).slice(2, 9)}`
  const listboxId = `${uid}-listbox`

  let open = $state(false)
  let activeIndex = $state(-1)
  let triggerEl = $state<HTMLButtonElement | null>(null)
  let menuEl = $state<HTMLDivElement | null>(null)
  let menuStyle = $state('')

  let selectedOption = $derived(
    options.find((opt) => opt.value === value) ?? options[0] ?? { value: '', label: '' }
  )

  function updatePosition() {
    if (!triggerEl || typeof window === 'undefined') return
    const rect = triggerEl.getBoundingClientRect()
    const vw = window.innerWidth || 1024
    const vh = window.innerHeight || 768
    const margin = 12
    const gap = 6

    const menuWidth = Math.min(Math.max(rect.width, minMenuWidth), Math.max(140, vw - margin * 2))
    const left = Math.min(Math.max(margin, rect.left), Math.max(margin, vw - menuWidth - margin))

    const measuredHeight = menuEl?.offsetHeight || Math.min(options.length * 38 + 14, 280)
    const spaceBelow = vh - rect.bottom - margin - gap
    const spaceAbove = rect.top - margin - gap

    const placeTop =
      preferPlacement === 'top'
        ? spaceAbove >= 110 || spaceAbove >= spaceBelow
        : preferPlacement === 'bottom'
          ? false
          : spaceBelow < measuredHeight && spaceAbove > spaceBelow

    if (placeTop) {
      const maxH = Math.max(120, Math.min(320, spaceAbove))
      menuStyle = `left: ${Math.round(left)}px; bottom: ${Math.round(vh - rect.top + gap)}px; width: ${Math.round(menuWidth)}px; max-height: ${Math.round(maxH)}px;`
    } else {
      const maxH = Math.max(120, Math.min(320, spaceBelow))
      menuStyle = `left: ${Math.round(left)}px; top: ${Math.round(rect.bottom + gap)}px; width: ${Math.round(menuWidth)}px; max-height: ${Math.round(maxH)}px;`
    }
  }

  function findInitialIndex(): number {
    const idx = options.findIndex((o) => o.value === value && !o.disabled)
    if (idx >= 0) return idx
    return options.findIndex((o) => !o.disabled)
  }

  function findNextEnabled(start: number, step: 1 | -1): number {
    if (options.length === 0) return -1
    let idx = start
    for (let i = 0; i < options.length; i++) {
      idx = (idx + step + options.length) % options.length
      if (!options[idx]?.disabled) return idx
    }
    return -1
  }

  async function focusOptionAt(index: number) {
    activeIndex = index
    await tick()
    const item = menuEl?.querySelectorAll<HTMLButtonElement>('[role="option"]')[index]
    item?.focus({ preventScroll: false })
  }

  async function openMenu(initialIndex?: number) {
    if (disabled || options.length === 0) return
    open = true
    activeIndex = initialIndex ?? findInitialIndex()
    updatePosition()
    await tick()
    updatePosition()
    if (activeIndex >= 0) {
      await focusOptionAt(activeIndex)
    }
  }

  function closeMenu(restoreFocus = false) {
    if (!open) return
    open = false
    activeIndex = -1
    if (restoreFocus) {
      triggerEl?.focus()
    }
  }

  function selectAt(index: number) {
    const opt = options[index]
    if (!opt || opt.disabled) return
    const changed = opt.value !== value
    value = opt.value
    closeMenu(true)
    if (changed || onchange) {
      onchange?.(opt.value)
    }
  }

  function handleTriggerClick() {
    if (disabled) return
    if (open) {
      closeMenu(true)
    } else {
      void openMenu()
    }
  }

  function handleTriggerKeydown(e: KeyboardEvent) {
    if (disabled) return
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      if (!open) {
        void openMenu(findInitialIndex())
      } else {
        const next = findNextEnabled(activeIndex, 1)
        if (next >= 0) void focusOptionAt(next)
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      if (!open) {
        const lastIdx = findNextEnabled(0, -1)
        void openMenu(findInitialIndex() >= 0 ? findInitialIndex() : lastIdx)
      } else {
        const prev = findNextEnabled(activeIndex, -1)
        if (prev >= 0) void focusOptionAt(prev)
      }
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      e.stopPropagation()
      if (open && activeIndex >= 0) {
        selectAt(activeIndex)
      } else {
        void openMenu()
      }
    } else if (e.key === 'Escape' && open) {
      e.preventDefault()
      e.stopPropagation()
      closeMenu(true)
    }
  }

  function handleListboxKeydown(e: KeyboardEvent) {
    if (!open) return
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      const next = findNextEnabled(activeIndex, 1)
      if (next >= 0) void focusOptionAt(next)
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      const prev = findNextEnabled(activeIndex, -1)
      if (prev >= 0) void focusOptionAt(prev)
    } else if (e.key === 'Home') {
      e.preventDefault()
      const first = options.findIndex((o) => !o.disabled)
      if (first >= 0) void focusOptionAt(first)
    } else if (e.key === 'End') {
      e.preventDefault()
      for (let i = options.length - 1; i >= 0; i--) {
        if (!options[i]?.disabled) {
          void focusOptionAt(i)
          break
        }
      }
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      e.stopPropagation()
      if (activeIndex >= 0) selectAt(activeIndex)
    } else if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      closeMenu(true)
    } else if (e.key === 'Tab') {
      closeMenu(false)
    }
  }

  $effect(() => {
    if (!open || typeof window === 'undefined') return
    const onReposition = () => updatePosition()
    window.addEventListener('resize', onReposition)
    window.addEventListener('scroll', onReposition, true)
    return () => {
      window.removeEventListener('resize', onReposition)
      window.removeEventListener('scroll', onReposition, true)
    }
  })
</script>

<div
  class="omni-select custom-select {size} {fullWidth ? 'full-width' : ''} {className}"
  data-testid={testId}
>
  <button
    bind:this={triggerEl}
    type="button"
    {id}
    class="select-trigger"
    class:open
    class:active
    aria-label={ariaLabel}
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-controls={open ? listboxId : undefined}
    {disabled}
    onclick={handleTriggerClick}
    onkeydown={handleTriggerKeydown}
  >
    <span class="select-label">{selectedOption.label}</span>
    <ChevronDown size={size === 'sm' ? 15 : 16} class="chevron-icon" aria-hidden="true" />
  </button>

  {#if open}
    <div class="omni-select-portal" use:portalToBody>
      <div
        class="omni-select-backdrop"
        role="button"
        tabindex="-1"
        aria-label={i18n.t('common.close')}
        onclick={() => closeMenu(true)}
        onkeydown={(e) => {
          if (e.key === 'Enter' || e.key === ' ' || e.key === 'Escape') {
            e.preventDefault()
            closeMenu(true)
          }
        }}
      ></div>
      <div
        bind:this={menuEl}
        id={listboxId}
        class="select-options menu-surface fade-in"
        role="listbox"
        tabindex="-1"
        aria-label={ariaLabel}
        style={menuStyle}
        onkeydown={handleListboxKeydown}
      >
        {#each options as opt, index (opt.value)}
          {@const isSelected = opt.value === value}
          <button
            type="button"
            role="option"
            class="option-item"
            class:selected={isSelected}
            class:active-focus={index === activeIndex}
            aria-selected={isSelected}
            disabled={opt.disabled}
            onmouseenter={() => {
              if (!opt.disabled) activeIndex = index
            }}
            onclick={() => selectAt(index)}
          >
            <span class="option-label">{opt.label}</span>
            {#if isSelected}
              <Check size={15} class="check-icon" aria-hidden="true" />
            {/if}
          </button>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .omni-select {
    position: relative;
    display: inline-flex;
    min-inline-size: 0;
    max-inline-size: 100%;
  }

  .omni-select.full-width {
    display: flex;
    width: 100%;
  }

  .select-trigger {
    display: inline-flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    width: 100%;
    min-inline-size: 0;
    background: var(--surface-input);
    border: 1px solid var(--glass-border-strong);
    color: var(--text-h);
    padding: 9px 14px;
    min-height: 40px;
    border-radius: 10px;
    font-size: 13.5px;
    font-weight: 500;
    line-height: 1.3;
    cursor: pointer;
    text-align: left;
    transition:
      background 0.18s ease,
      border-color 0.18s ease,
      box-shadow 0.18s ease;
  }

  .omni-select.sm .select-trigger {
    padding: var(--omni-select-padding, 6px 12px);
    min-height: var(--omni-select-height, 36px);
    font-size: var(--omni-select-font-size, 13px);
    gap: 8px;
  }

  .select-trigger.active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
    font-weight: 600;
  }

  .select-trigger:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.08);
    border-color: rgba(255, 255, 255, 0.22);
  }

  .select-trigger.active:hover:not(:disabled) {
    background: var(--accent-soft);
    border-color: var(--accent);
  }

  .select-trigger.open,
  .select-trigger:focus-visible {
    outline: none;
    background: rgba(255, 255, 255, 0.08);
    border-color: var(--accent);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }

  .select-trigger.active.open,
  .select-trigger.active:focus-visible {
    background: var(--accent-soft);
  }

  .select-trigger:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .select-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-inline-size: 0;
    flex: 1 1 auto;
  }

  .select-trigger :global(.chevron-icon) {
    flex-shrink: 0;
    color: var(--text-secondary);
    transition:
      transform 0.18s ease,
      color 0.18s ease;
  }

  .select-trigger.active :global(.chevron-icon) {
    color: var(--accent);
  }

  .select-trigger.open :global(.chevron-icon) {
    transform: rotate(180deg);
    color: var(--accent);
  }

  .omni-select-backdrop {
    position: fixed;
    inset: 0;
    z-index: 10040;
    background: transparent;
  }

  .select-options {
    position: fixed;
    z-index: 10050;
    background: var(--surface-menu);
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    border: 1px solid var(--glass-border-strong);
    border-radius: 12px;
    padding: 6px;
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.56);
    display: flex;
    flex-direction: column;
    gap: 2px;
    overflow-y: auto;
    overscroll-behavior: contain;
    box-sizing: border-box;
  }

  .option-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    width: 100%;
    padding: 8px 12px;
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 500;
    border-radius: 8px;
    cursor: pointer;
    text-align: left;
    transition:
      background 0.15s ease,
      color 0.15s ease,
      border-color 0.15s ease;
  }

  .option-item:hover:not(:disabled),
  .option-item.active-focus:not(.selected):not(:disabled),
  .option-item:focus-visible:not(.selected) {
    outline: none;
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .option-item.selected {
    color: var(--accent);
    background: var(--accent-soft);
    border-color: var(--accent-border);
    font-weight: 600;
  }

  .option-item.selected:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .option-item:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .option-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-inline-size: 0;
  }

  .option-item :global(.check-icon) {
    flex-shrink: 0;
    color: var(--accent);
  }
</style>
