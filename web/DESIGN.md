# DESIGN.md — Omni Music

## Overview
Graphite-and-orange desktop music hub website using one acoustic equalizer-bar motif across typography, layout fields, and interactive controls.

## Colors
- Dark: canvas `#18191b`, surface `#222427`, sunk `#111214`, ink `#eff0f1`, ink-2 `#d0d3d8`, muted `#9c9ea3`, accent `#ff4a1f`, accent-ink `#18191b`, accent-text `#ff6d47`, link `#7dd3fc`, ok `#4ade80`, warn `#fbbf24`.
- Light: canvas `#eff0f1`, surface `#e3e5e8`, sunk `#d7dadf`, ink `#18191b`, ink-2 `#363940`, muted `#52555c`, accent `#b83211`, accent-ink `#eff0f1`, link `#1d4ed8`, ok `#166534`, warn `#92400e`.

## Typography
- Display: League Spartan 700 (`-0.04em` tracking, `0.88–0.95` lh, sentence case, `<= 2` lines).
- Body: Figtree 400/600 (`16–19px`, `1.5` lh, `<= 65ch`).
- Mono: `ui-monospace, SFMono-Regular, Menlo, monospace` ONLY in `<code>` / `<pre>` with `tabular-nums`.

## Layout
- 4px spacing grid; `12–24px` outer margins; `120–160px` desktop section rhythm; breakpoints `1440px`, `768px`, `390px`.
- Tap targets `>= 44px`; zero horizontal overflow; equal-margin framing with `overflow-x: auto` around diagrams if needed.

## Elevation & Depth
- Flat tonal steps (`canvas -> surface -> sunk`) and `#eff0f1` / `#18191b` / `#ff4a1f` alternating fields. Zero resting shadows, gradients, or backdrop blur.

## Shapes
- One radius (`16px`) for hero panels, cards, FAQ tiles, and media frames; square `0px` buttons and equalizer bars (motif-driven consistency).

## Components
- Solid square buttons, native `<details name="omni-faq">` tile accordion, native `<dialog closedby="any">` setup sheet, segmented Dual-Channel switch, accessible inline SVG architecture diagram, range slider, bilingual `EN/VI` toggle, and light/dark toggle.

## Motion & Game-Feel
- Hero 3-photo crossfade (`1.6s` dissolve, `5.5s` hold, visible pause/play button, paused when tab hidden).
- Staggered `transform`/`opacity` reveals (`60–90ms`, `cubic-bezier(0.22, 1, 0.36, 1)`); disabled cleanly under `prefers-reduced-motion: reduce`.

## Do's and Don'ts
- Do: keep one equalizer-bar motif, WCAG AA `>= 4.5:1`, desaturated photos, crisp `currentColor` SVGs, real metrics (`148` ops, `540` Rust tests, `765` Vitest).
- Don't: use OS emojis, hairline boxes, gradients, monospace prose, 3-column icon cards, or headlines over 2 lines.
