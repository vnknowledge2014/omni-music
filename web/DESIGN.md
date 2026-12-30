# DESIGN.md — Omni Music

## Overview
Apple-keynote cinema product website in graphite and safety orange using one acoustic equalizer-bar motif across videos, controls, and typography.

## Colors
- Dark: canvas `#0c0d0f`, surface `#18191b`, sunk `#060708`, ink `#eff0f1`, ink-2 `#d0d3d8`, muted `#9c9ea3`, accent `#ff4a1f`, accent-ink `#141518`, accent-text `#ff6d47`, link `#7dd3fc`, ok `#4ade80`, warn `#fbbf24`.
- Light: canvas `#eff0f1`, surface `#e3e5e8`, sunk `#d7dadf`, ink `#141518`, ink-2 `#363940`, muted `#52555c`, accent `#b83211`, accent-ink `#eff0f1`, link `#1d4ed8`, ok `#166534`, warn `#92400e`.

## Typography
- Display: League Spartan 700 (`-0.04em` tracking, `0.90–0.95` lh, sentence case, `<= 2` lines).
- Body: Figtree 400/600 (`15–18px`, `1.5` lh, `<= 65ch`).
- Code: `ui-monospace, SFMono-Regular, Menlo, monospace` ONLY inside `<code>` / `<pre>` (`tabular-nums`).

## Layout
- 4px grid; `16–32px` margins; `16:9` hero commercial stage -> `16:9` 3-chapter demo theater -> GSAP pinned DSP showcase -> 4-field flow + SVG diagram -> specimens -> bandwidth slider -> FAQ -> 4-platform CTA (macOS/Linux/NixOS/Windows) -> block-built footer.
- Tap targets `>= 44px`; zero horizontal overflow across `1440px`, `768px`, `390px`.

## Elevation & Depth
- Flat tonal steps (`sunk -> canvas -> surface`) plus `#ff4a1f` focal CTA band. Zero resting shadows, gradients, or backdrop blur.

## Shapes
- One radius (`16px`) for video frames, cards, dialogs, and tiles; square `0px` buttons and equalizer bars.

## Components
- Solid square buttons, native `<dialog closedby="any">` cinema & setup sheets, chapter-seek demo player, `<details name="omni-faq">` accordion, Dual-Channel switch, accessible SVG diagram, range slider, EN/VI toggle, light/dark toggle.

## Motion & Game-Feel
- Auto-playing muted commercial hero with visible Pause/Play and Watch with Sound buttons.
- GSAP ScrollTrigger + Lenis pinned DSP stage on desktop (`phone: 'rest'`); static under `prefers-reduced-motion: reduce`.

## Do's and Don'ts
- Do: real captured UI videos, equalizer-bar motif, WCAG AA `>= 4.5:1`, crisp `currentColor` SVGs, real metrics (`148` ops, `540` Rust, `765` Vitest).
- Don't: OS emojis, hairline boxes, gradients, monospace prose, fake mockups, or headlines over 2 lines.
