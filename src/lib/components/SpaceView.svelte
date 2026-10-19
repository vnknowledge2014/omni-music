<script lang="ts">
  import { call } from '../backend'
  import MainView from './MainView.svelte';
  import { mapRustTrack, type Track } from '../audio.svelte.ts';

  interface Props {
    space: string;
  }
  let { space }: Props = $props();

  let tracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');

  async function loadSpace(currentSpace: string) {
    loading = true;
    error = '';
    try {
      let raw: any[] = [];
      if (currentSpace === 'Focus') {
        raw = (await call('get_focus_space')) as any[];
      } else if (currentSpace === 'Workout') {
        raw = (await call('get_workout_space')) as any[];
      } else if (currentSpace === 'Relax') {
        raw = (await call('get_relax_space')) as any[];
      }
      tracks = raw.map(mapRustTrack);
    } catch (err) {
      error = String(err);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    loadSpace(space);
  });
</script>

{#if loading}
  <div class="loading">Loading Space...</div>
{:else if error}
  <div class="error">{error}</div>
{:else}
  <MainView title={`✨ Omni AI ${space}`} {tracks} />
{/if}

<style>
  .loading, .error {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 100%;
    color: var(--text-secondary);
  }
  .error {
    color: #ff6b6b;
  }
</style>
