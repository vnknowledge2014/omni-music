<script lang="ts">
  import { call, subscribe } from '../backend'
  import { audioState } from '../audio.svelte.ts'
  import { SlidersHorizontal, RefreshCcw, Trash2 } from '@lucide/svelte'
  import { onMount } from 'svelte'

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

  onMount(() => {
    loadCustomPresets();
    const unlistenPromise = subscribe('custom_presets_changed', () => {
      loadCustomPresets();
    });
    return () => {
      unlistenPromise.then((unlisten) => unlisten?.()).catch(() => {});
    };
  });

  async function loadCustomPresets() {
    try {
      const dbPresets: any = await call('get_eq_presets');
      if (Array.isArray(dbPresets)) {
        const mapped: Record<string, { id: string, gains: number[] }> = {};
        dbPresets.forEach((p: any) => {
          mapped[p.name] = { id: p.id, gains: p.gains };
        });
        customPresets = mapped;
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
    <div class="title-group">
      <SlidersHorizontal size="28" class="text-gradient" />
      <h1 class="text-gradient">Equalizer</h1>
    </div>
    <p class="subtitle">Fine-tune your audio experience with a professional 10-band equalizer.</p>
  </div>

  <div class="presets glass">
    <div class="presets-header" style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 16px;">
      <h3 style="margin: 0;">Presets</h3>
      <label class="auto-eq-toggle" style="display: flex; align-items: center; gap: 8px; cursor: pointer;">
        <span style="font-size: 14px; color: var(--text-secondary);">Auto-EQ (AI)</span>
        <input 
          type="checkbox" 
          checked={audioState.autoEqEnabled} 
          onchange={(e) => {
            audioState.setAutoEqEnabled((e.target as HTMLInputElement).checked)
          }}
          style="accent-color: var(--primary);"
        />
      </label>
    </div>
    <div class="preset-buttons" class:disabled={audioState.autoEqEnabled} style={audioState.autoEqEnabled ? "opacity: 0.5; pointer-events: none;" : ""}>
      {#each allPresetNames as presetName}
        <div class="preset-wrapper" style="position: relative; display: inline-block;">
          <button class="preset-btn hover-lift" class:active={audioState.activePreset === presetName} onclick={() => applyPreset(presetName)}>
            {presetName}
          </button>
          {#if customPresets[presetName]}
            <button class="delete-preset-btn hover-lift" onclick={() => deletePreset(presetName)} title="Delete preset">
              <Trash2 size="14" />
            </button>
          {/if}
        </div>
      {/each}
      <button class="reset-btn hover-lift" onclick={resetEq} title="Reset to Flat">
        <RefreshCcw size="16" />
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
    padding: 24px 32px;
    gap: 32px;
    overflow-y: auto;
  }

  .header {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .title-group {
    display: flex;
    align-items: center;
    gap: 16px;
  }

  .header h1 {
    margin: 0;
    font-size: 34px;
    letter-spacing: -0.04em;
  }

  .subtitle {
    margin: 0;
    color: var(--text-secondary);
    font-size: 14px;
  }

  .presets {
    padding: 24px;
    border-radius: 16px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .presets h3 {
    margin: 0;
    font-size: 16px;
    color: var(--text-h);
  }

  .preset-buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }

  .preset-btn {
    padding: 8px 16px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    background: var(--glass-surface);
    color: var(--text);
    font-size: 14px;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .preset-btn:hover, .preset-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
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

  .preset-wrapper:hover .delete-preset-btn {
    opacity: 1;
  }

  .delete-preset-btn:hover {
    transform: scale(1.1);
  }

  .reset-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: 50%;
    border: 1px solid var(--glass-border);
    background: var(--glass-surface);
    color: var(--text-muted);
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .reset-btn:hover {
    color: var(--text-h);
    background: var(--glass-hover);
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
</style>
