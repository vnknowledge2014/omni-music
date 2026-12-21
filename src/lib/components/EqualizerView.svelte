<script lang="ts">
  import { call, subscribe } from '../backend'
  import { authState } from '../authState.svelte.ts'
  import { audioState } from '../audio.svelte.ts'
  import { SlidersHorizontal, RefreshCcw, Trash2 } from '@lucide/svelte'
  import { onMount } from 'svelte'
  import { i18n } from '../i18n/index.svelte.ts'

  // ── Professionally tuned presets ──────────────────────────────────
  // Based on mastering engineering standards:
  // - Fletcher-Munson equal-loudness compensation
  // - Harman target response curve for headphones
  // - Genre-specific studio reference curves
  //
  // Frequencies: [32, 64, 125, 250, 500, 1K, 2K, 4K, 8K, 16K]
  const builtInPresets: Record<string, number[]> = {
    'Flat':           [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    // ── Genre presets ──
    'Acoustic':       [2, 1.5, 0, -1, 0, 1.5, 2, 3.5, 3, 2],     // warmth + air, no mud
    // Auto-EQ's default fallback. It was missing here, so whenever Auto-EQ
    // selected it the Equalizer screen highlighted no preset at all.
    'Balanced':       [1.5, 1.5, 0.5, 0, 0, 0, 0.5, 1.5, 1.5, 1],
    'Bass Booster':   [6, 5, 3, 1, 0, 0, 0, 0, 0, 0],             // clean sub + mid-bass
    'Classical':      [0, 0, 0, -1, -1.5, 0, 1, 2, 2.5, 2],       // concert hall clarity
    'Electronic':     [4, 3.5, 1, 0, -1, 0, 2, 3, 4, 3.5],        // punchy bass + sparkle
    'Hip-Hop':        [5, 4.5, 3, 1, -1, -1, 1, 2, 3, 2],         // heavy low-end + presence
    'Jazz':           [1, 1.5, 0, 1, 0, -0.5, 0.5, 2, 2.5, 1.5],  // warm bass + brushed highs
    'Pop':            [-1, 0, 1, 2.5, 3, 2.5, 2, 1, -0.5, -1],    // vocal-forward, radio curve
    'R&B / Soul':     [3, 3.5, 2, 1, 0, 1, 2, 1.5, 1, 0.5],      // smooth bass + silky mids
    'Rock':           [3.5, 3, 1, -1, -1.5, 0, 2.5, 3.5, 4, 3],   // guitar crunch + kick punch
    // ── Utility presets ──
    'Treble Booster': [0, 0, 0, 0, 0, 0.5, 2, 4, 5, 5],           // high-frequency lift
    'Late Night':     [3, 2, 0.5, 0, 1.5, 2, 1.5, 0, -1, -2],     // quiet listening: bass lift, tame treble
    'Vocal Clarity':  [-2, -1.5, 0, 1.5, 3, 4, 3.5, 2, 0, -1],    // speech/vocal presence boost
  }

  let customPresets = $state<Record<string, { id: string, gains: number[] }>>({});
  let loadSeq = 0;

  onMount(() => {
    loadCustomPresets();
    const unlistenPreset = subscribe('custom_presets_changed', () => {
      loadCustomPresets();
    });
    const unlistenResync = subscribe('sse-resync', () => {
      loadCustomPresets();
    });
    return () => {
      unlistenPreset.then((unlisten) => unlisten?.()).catch(() => {});
      unlistenResync.then((unlisten) => unlisten?.()).catch(() => {});
    };
  });

  async function loadCustomPresets() {
    const seq = ++loadSeq;
    try {
      const dbPresets: any = await call('get_eq_presets');
      if (seq !== loadSeq) return;
      if (Array.isArray(dbPresets)) {
        const mapped: Record<string, { id: string, gains: number[] }> = {};
        dbPresets.forEach((p: any) => {
          mapped[p.name] = { id: p.id, gains: p.gains };
        });
        customPresets = mapped;
        if (
          audioState.activePreset &&
          !builtInPresets[audioState.activePreset] &&
          !mapped[audioState.activePreset]
        ) {
          audioState.setActivePreset(null);
        }
      }
    } catch (e) {
      console.warn("Failed to fetch eq presets", e);
    }
  }

  const allPresetNames = $derived([...Object.keys(builtInPresets), ...Object.keys(customPresets)]);

  function handleSliderChange(index: number, event: Event) {
    const value = parseFloat((event.target as HTMLInputElement).value)
    audioState.setEqBand(index, value)
    audioState.setActivePreset(null)
  }

  function applyPreset(name: string) {
    let preset: number[] | undefined;
    if (builtInPresets[name]) {
      preset = builtInPresets[name];
    } else if (customPresets[name]) {
      preset = customPresets[name].gains;
    }
    
    if (preset) {
      preset.forEach((val, i) => audioState.setEqBand(i, val))
      audioState.setActivePreset(name)
    }
  }

  async function deletePreset(name: string) {
    if (!authState.canWrite) return;
    if (customPresets[name]) {
      try {
        await call('delete_eq_preset', { id: customPresets[name].id });
        await loadCustomPresets();
      } catch (e) {
        console.error("Failed to delete preset", e);
      }
    }
  }

  function resetEq() {
    applyPreset('Flat')
  }
</script>

<div class="eq-view">
  <div class="header">
    <h1>{i18n.t('eq.title')}</h1>
    <p class="subtitle">{i18n.t('eq.subtitle')}</p>
  </div>

  <div class="presets glass">
    <div class="presets-header">
      <h3>{i18n.t('eq.presets')}</h3>
      <label class="auto-eq-toggle">
        <span>{i18n.t('eq.auto_eq')}</span>
        <span class="toggle-switch">
          <input 
            type="checkbox" 
            role="switch"
            checked={audioState.autoEqEnabled} 
            onchange={(e) => {
              audioState.setAutoEqEnabled((e.target as HTMLInputElement).checked)
            }}
          />
          <span class="toggle-slider"></span>
        </span>
      </label>
    </div>
    <div class="preset-buttons" class:disabled={audioState.autoEqEnabled} style={audioState.autoEqEnabled ? "opacity: 0.5; pointer-events: none;" : ""}>
      {#each allPresetNames as presetName}
        <div class="preset-wrapper">
          <button type="button" class="filter-pill preset-btn hover-lift" class:active={audioState.activePreset === presetName} disabled={audioState.autoEqEnabled} onclick={() => applyPreset(presetName)}>
            {presetName}
          </button>
          {#if customPresets[presetName] && authState.canWrite}
            <button
              type="button"
              class="delete-preset-btn hover-lift"
              disabled={audioState.autoEqEnabled}
              onclick={() => deletePreset(presetName)}
              aria-label={`${i18n.t('eq.delete_preset')}: ${presetName}`}
              title={i18n.t('eq.delete_preset')}
            >
              <Trash2 size="12" aria-hidden="true" />
            </button>
          {/if}
        </div>
      {/each}
      <button
        type="button"
        class="icon-btn round reset-btn hover-lift"
        disabled={audioState.autoEqEnabled}
        onclick={resetEq}
        aria-label={i18n.t('eq.reset')}
        title={i18n.t('eq.reset')}
      >
        <RefreshCcw size="15" aria-hidden="true" />
      </button>
    </div>
  </div>

  <div class="bands-container glass" class:disabled={audioState.autoEqEnabled} style={audioState.autoEqEnabled ? "opacity: 0.5; pointer-events: none;" : ""}>
    {#each audioState.eqFrequencies as freq, i}
      <div class="band">
        <span class="gain-value">{audioState.eqBands[i] > 0 ? '+' : ''}{audioState.eqBands[i].toFixed(1)} dB</span>
        <div class="slider-wrapper">
          <input 
            type="range" 
            class="slider"
            min="-12" 
            max="12" 
            step="0.5" 
            aria-label={`${freq >= 1000 ? `${freq / 1000} kHz` : `${freq} Hz`} ${i18n.t('eq.title')}`}
            aria-valuetext={`${audioState.eqBands[i] > 0 ? '+' : ''}${audioState.eqBands[i].toFixed(1)} dB`}
            value={audioState.eqBands[i]} 
            oninput={(e) => handleSliderChange(i, e)}
            disabled={audioState.autoEqEnabled}
          />
        </div>
        <span class="freq-label">
          {freq >= 1000 ? `${freq / 1000}k` : freq}
        </span>
      </div>
    {/each}
  </div>
</div>

<style>
  .eq-view {
    display: flex;
    flex-direction: column;
    height: 100%;
    padding: 28px 32px;
    gap: 24px;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .header h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .subtitle {
    margin: 0;
    color: var(--text-secondary);
    font-size: 13.5px;
  }

  .presets {
    padding: 20px 24px;
    border-radius: 16px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .presets-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }

  .presets h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
    color: var(--text-h);
  }

  .auto-eq-toggle {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    cursor: pointer;
    font-size: 13.5px;
    font-weight: 500;
    color: var(--text-secondary);
  }

  .preset-buttons {
    display: flex;
    align-items: center;
    align-items: safe center;
    flex-wrap: wrap;
    gap: 10px;
  }

  .preset-wrapper {
    position: relative;
    display: inline-flex;
  }

  .delete-preset-btn {
    position: absolute;
    top: -6px;
    right: -6px;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    background: #ef4444;
    color: white;
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    opacity: 0;
    transition: all 0.2s ease;
  }

  .preset-wrapper:hover .delete-preset-btn,
  .preset-wrapper:focus-within .delete-preset-btn,
  .delete-preset-btn:focus-visible {
    opacity: 1;
  }

  .delete-preset-btn:hover {
    transform: scale(1.1);
  }

  .bands-container {
    display: flex;
    justify-content: space-between;
    padding: 40px 20px;
    border-radius: 16px;
    flex: 1 1 auto;
    min-height: 300px;
    overflow-x: auto;
  }

  .band {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: space-between;
    flex: 1;
    gap: 16px;
    min-width: 40px;
  }

  .slider-wrapper {
    position: relative;
    height: 200px;
    width: 40px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .slider {
    appearance: none;
    width: 200px; /* actually the height, since we rotate it */
    height: 4px;
    background: var(--glass-border);
    border-radius: 2px;
    outline: none;
    transform: rotate(-90deg);
    margin: 0;
  }

  .slider::-webkit-slider-thumb {
    appearance: none;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--accent);
    cursor: pointer;
    transition: transform 0.1s ease;
    box-shadow: 0 0 10px var(--accent-soft);
  }

  .slider::-webkit-slider-thumb:hover {
    transform: scale(1.2);
  }

  .gain-value {
    font-size: 12px;
    color: var(--text-secondary);
    font-family: monospace;
    width: 48px;
    text-align: center;
  }

  .freq-label {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-h);
  }

  @container app-main (inline-size < 640px) {
    .eq-view {
      padding: 18px 16px;
      gap: 20px;
    }

    .header h1 {
      font-size: 24px;
    }

    .presets {
      padding: 16px;
    }

    .bands-container {
      padding: 24px 12px;
    }
  }

  @media (max-width: 720px) {
    .eq-view {
      padding: 18px 16px;
      gap: 20px;
    }

    .presets {
      padding: 16px;
    }

    .bands-container {
      padding: 24px 12px;
    }
  }
</style>
