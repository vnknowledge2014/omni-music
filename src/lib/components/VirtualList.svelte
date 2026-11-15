<script lang="ts" generics="T extends { id?: string | number }">
  import type { Snippet } from 'svelte'

  /**
   * Self-contained virtual list for Svelte 5.
   *
   * Renders only the rows visible in the viewport plus a configurable overscan,
   * keeping 50k+ item lists at 60 FPS. A phantom div preserves the native scroll
   * bar height, while the content container is translated to the current slice.
   *
   * Usage:
   *   <VirtualList items={tracks} itemHeight={56} overscan={10}>
   *     {#snippet children(item, index)}
   *       <Row {item} {index} />
   *     {/snippet}
   *   </VirtualList>
   */
  interface Props {
    /** Data array to virtualize. */
    items: readonly T[]
    /** Fixed row height in pixels. */
    itemHeight?: number
    /** Extra rows to render above and below the viewport. */
    overscan?: number
    /** Content snippet for each item. */
    row: Snippet<[T, number]>
  }

  let { items, itemHeight = 56, overscan = 5, row }: Props = $props()

  let viewport: HTMLDivElement
  let scrollTop = $state(0)
  let viewportHeight = $state(0)

  $effect(() => {
    if (!viewport) return

    const sync = () => {
      scrollTop = viewport.scrollTop
      viewportHeight = viewport.clientHeight
    }

    sync()

    const ro = new ResizeObserver(sync)
    ro.observe(viewport)
    viewport.addEventListener('scroll', sync, { passive: true })

    return () => {
      ro.disconnect()
      viewport.removeEventListener('scroll', sync)
    }
  })

  let totalHeight = $derived(Math.max(0, items.length * itemHeight))
  let startIndex = $derived(
    Math.min(
      Math.max(0, Math.floor(scrollTop / itemHeight) - overscan),
      items.length
    )
  )
  let endIndex = $derived(
    Math.min(items.length - 1, Math.ceil((scrollTop + viewportHeight) / itemHeight) + overscan)
  )
  let visibleItems = $derived(items.slice(startIndex, Math.max(startIndex, endIndex + 1)))
  let offsetY = $derived(startIndex * itemHeight)
</script>

<div class="virtual-list" bind:this={viewport}>
  <div class="virtual-list-phantom" style:height="{totalHeight}px"></div>
  <div class="virtual-list-content" style:transform="translateY({offsetY}px)">
    {#each visibleItems as item, i (item.id ?? `idx-${startIndex + i}`)}
      {#if row}
        {@render row(item, startIndex + i)}
      {:else}
        <div style="height: 58px; background: red; color: white;">Missing row snippet</div>
      {/if}
    {/each}
  </div>
</div>

<style>
  .virtual-list {
    position: relative;
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    /* Paint containment prevents the rest of the app from re-layouting on scroll. */
    contain: layout style paint;
  }

  .virtual-list-phantom {
    position: absolute;
    inset: 0 auto auto 0;
    width: 100%;
    pointer-events: none;
  }

  .virtual-list-content {
    position: absolute;
    inset: 0 auto auto 0;
    width: 100%;
    will-change: transform;
  }
</style>
