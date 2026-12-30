<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte';

  let { text = '', className = '', hoverOnly = false, children }: { text?: string, className?: string, hoverOnly?: boolean, children?: Snippet } = $props();

  let container: HTMLDivElement | undefined = $state();
  let textElement: HTMLSpanElement | undefined = $state();
  let isOverflowing = $state(false);
  let marqueeDuration = $state(12);

  async function checkOverflow() {
    await tick();
    if (container && textElement) {
      // Add a tiny buffer to avoid subpixel floating point precision issues
      const overflowing = textElement.scrollWidth > container.clientWidth + 2;
      isOverflowing = overflowing;
      if (overflowing) {
        marqueeDuration = Math.max(8, Math.min(28, Math.round((textElement.scrollWidth + 48) / 36)));
      }
    }
  }

  $effect(() => {
    // Re-check whenever the text property changes
    text;
    checkOverflow();
  });

  onMount(() => {
    checkOverflow();

    const resizeObserver = new ResizeObserver(() => {
      checkOverflow();
    });

    if (container) {
      resizeObserver.observe(container);
    }
    if (textElement) {
      resizeObserver.observe(textElement);
    }

    return () => resizeObserver.disconnect();
  });
</script>

<div
  class="marquee-container {className}"
  class:has-mask={isOverflowing}
  class:hover-only={hoverOnly}
  style={isOverflowing ? `--marquee-duration: ${marqueeDuration}s` : undefined}
  bind:this={container}
>
  <div class="marquee-content" class:is-overflowing={isOverflowing} class:hover-only={hoverOnly}>
    <span class="text" bind:this={textElement}>
      {#if children}
        {@render children()}
      {:else}
        {text}
      {/if}
    </span>
    {#if isOverflowing}
      <span class="text duplicate" aria-hidden="true">
        {#if children}
          {@render children()}
        {:else}
          {text}
        {/if}
      </span>
    {/if}
  </div>
</div>

<style>
  .marquee-container {
    width: 100%;
    overflow: hidden;
    position: relative;
    white-space: nowrap;
    display: flex;
    min-width: 0;
  }

  .has-mask:not(.hover-only) {
    /* Fade out the edges nicely for continuously scrolling marquees */
    mask-image: linear-gradient(to right, transparent, black 12px, black calc(100% - 12px), transparent);
    -webkit-mask-image: linear-gradient(to right, transparent, black 12px, black calc(100% - 12px), transparent);
  }

  .marquee-content {
    display: flex;
    gap: 3rem; /* ~48px spacing between original and duplicate */
    white-space: nowrap;
  }

  /* Idle hoverOnly state: crisp left-aligned ellipsis with zero left fade */
  .marquee-container.hover-only .marquee-content {
    max-width: 100%;
    min-width: 0;
    gap: 0;
  }

  .marquee-container.hover-only .text {
    display: block;
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .marquee-container.hover-only .duplicate {
    display: none;
  }

  .is-overflowing:not(.hover-only) {
    flex: 0 0 auto;
    width: max-content;
    will-change: transform;
    animation: marquee-scroll var(--marquee-duration, 12s) linear infinite;
  }

  .marquee-container.hover-only.has-mask:hover,
  :global(.track-row:hover) .marquee-container.hover-only.has-mask,
  :global(.recent-card:hover) .marquee-container.hover-only.has-mask,
  :global(.album-card:hover) .marquee-container.hover-only.has-mask,
  :global(.now-playing:hover) .marquee-container.hover-only.has-mask,
  :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask {
    mask-image: linear-gradient(to right, transparent, black 10px, black calc(100% - 10px), transparent);
    -webkit-mask-image: linear-gradient(to right, transparent, black 10px, black calc(100% - 10px), transparent);
  }

  .marquee-container.hover-only:hover .marquee-content.hover-only.is-overflowing,
  :global(.track-row:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
  :global(.recent-card:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
  :global(.album-card:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
  :global(.now-playing:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
  :global(.track-info-mini:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing {
    flex: 0 0 auto;
    width: max-content;
    max-width: none;
    gap: 3rem;
    will-change: transform;
    animation: marquee-scroll-hover var(--marquee-duration, 12s) linear infinite;
  }

  .marquee-container.hover-only.has-mask:hover .text,
  :global(.track-row:hover) .marquee-container.hover-only.has-mask .text,
  :global(.recent-card:hover) .marquee-container.hover-only.has-mask .text,
  :global(.album-card:hover) .marquee-container.hover-only.has-mask .text,
  :global(.now-playing:hover) .marquee-container.hover-only.has-mask .text,
  :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask .text {
    flex: 0 0 auto;
    max-width: none;
    overflow: visible;
    text-overflow: clip;
  }

  .marquee-container.hover-only.has-mask:hover .duplicate,
  :global(.track-row:hover) .marquee-container.hover-only.has-mask .duplicate,
  :global(.recent-card:hover) .marquee-container.hover-only.has-mask .duplicate,
  :global(.album-card:hover) .marquee-container.hover-only.has-mask .duplicate,
  :global(.now-playing:hover) .marquee-container.hover-only.has-mask .duplicate,
  :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask .duplicate {
    display: inline-block;
  }

  @media (prefers-reduced-motion: reduce) {
    .has-mask:not(.hover-only),
    .marquee-container.hover-only.has-mask:hover,
    :global(.track-row:hover) .marquee-container.hover-only.has-mask,
    :global(.recent-card:hover) .marquee-container.hover-only.has-mask,
    :global(.album-card:hover) .marquee-container.hover-only.has-mask,
    :global(.now-playing:hover) .marquee-container.hover-only.has-mask,
    :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask {
      mask-image: none;
      -webkit-mask-image: none;
    }

    .is-overflowing:not(.hover-only),
    .marquee-container.hover-only:hover .marquee-content.hover-only.is-overflowing,
    :global(.track-row:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
    :global(.recent-card:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
    :global(.album-card:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
    :global(.now-playing:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing,
    :global(.track-info-mini:hover) .marquee-container.hover-only .marquee-content.hover-only.is-overflowing {
      flex: 0 1 auto;
      width: auto;
      max-width: 100%;
      gap: 0;
      will-change: auto;
      animation: none;
    }

    .marquee-container.hover-only.has-mask:hover .text,
    :global(.track-row:hover) .marquee-container.hover-only.has-mask .text,
    :global(.recent-card:hover) .marquee-container.hover-only.has-mask .text,
    :global(.album-card:hover) .marquee-container.hover-only.has-mask .text,
    :global(.now-playing:hover) .marquee-container.hover-only.has-mask .text,
    :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask .text {
      flex: 0 1 auto;
      max-width: 100%;
      overflow: hidden;
      text-overflow: ellipsis;
    }

    .marquee-container.hover-only.has-mask:hover .duplicate,
    :global(.track-row:hover) .marquee-container.hover-only.has-mask .duplicate,
    :global(.recent-card:hover) .marquee-container.hover-only.has-mask .duplicate,
    :global(.album-card:hover) .marquee-container.hover-only.has-mask .duplicate,
    :global(.now-playing:hover) .marquee-container.hover-only.has-mask .duplicate,
    :global(.track-info-mini:hover) .marquee-container.hover-only.has-mask .duplicate {
      display: none;
    }
  }

  .text {
    display: inline-block;
  }

  @keyframes marquee-scroll {
    0% {
      transform: translateX(0);
    }
    /* Wait for ~4 seconds before scrolling (4s out of 12s is ~33.3%) */
    33.3% {
      transform: translateX(0);
    }
    100% {
      /* Shift exactly half of the total width + half the gap (1.5rem) */
      transform: translateX(calc(-50% - 1.5rem));
    }
  }

  @keyframes marquee-scroll-hover {
    0%,
    6% {
      transform: translateX(0);
    }
    100% {
      transform: translateX(calc(-50% - 1.5rem));
    }
  }
</style>
