<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte';

  let { text = '', className = '', hoverOnly = false, children }: { text?: string, className?: string, hoverOnly?: boolean, children?: Snippet } = $props();

  let container: HTMLDivElement | undefined = $state();
  let textElement: HTMLSpanElement | undefined = $state();
  let isOverflowing = $state(false);

  async function checkOverflow() {
    await tick();
    if (container && textElement) {
      // Add a tiny buffer to avoid subpixel floating point precision issues
      isOverflowing = textElement.scrollWidth > container.clientWidth + 2;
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

    return () => resizeObserver.disconnect();
  });
</script>

<div class="marquee-container {className}" class:has-mask={isOverflowing} bind:this={container}>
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
  }

  .has-mask {
    /* Fade out the edges nicely for that premium feel */
    mask-image: linear-gradient(to right, transparent, black 12px, black calc(100% - 12px), transparent);
    -webkit-mask-image: linear-gradient(to right, transparent, black 12px, black calc(100% - 12px), transparent);
  }

  .marquee-content {
    display: flex;
    gap: 3rem; /* ~48px spacing between original and duplicate */
    white-space: nowrap;
  }

  .is-overflowing:not(.hover-only) {
    will-change: transform;
    animation: marquee-scroll 12s linear infinite;
  }

  :global(.track-row:hover) .hover-only.is-overflowing,
  .marquee-container:hover .hover-only.is-overflowing {
    will-change: transform;
    animation: marquee-scroll 12s linear infinite;
  }

  @media (prefers-reduced-motion: reduce) {
    .is-overflowing:not(.hover-only),
    :global(.track-row:hover) .hover-only.is-overflowing,
    .marquee-container:hover .hover-only.is-overflowing {
      will-change: auto;
      animation: none;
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
</style>
