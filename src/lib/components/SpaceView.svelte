<script lang="ts">
  import { call, subscribe } from '../backend'
  import { onMount } from 'svelte';
  import MainView from './MainView.svelte';
  import { mapRustTrack, type Track } from '../audio.svelte.ts';
  import { i18n } from '../i18n/index.svelte.ts';

  interface Props {
    space: string;
  }
  let { space }: Props = $props();

  let tracks: Track[] = $state([]);
  let loading = $state(false);
  let error = $state('');

  let spaceLoadSeq = 0;

  async function loadSpace(currentSpace: string) {
    const seq = ++spaceLoadSeq;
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
      if (seq !== spaceLoadSeq) return;
      tracks = raw.map(mapRustTrack);
    } catch (err) {
      if (seq !== spaceLoadSeq) return;
      error = String(err);
    } finally {
      if (seq === spaceLoadSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    loadSpace(space);
  });

  onMount(() => {
    let mounted = true;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    const scheduleReload = () => {
      if (reloadTimer) return;
      reloadTimer = setTimeout(() => {
        reloadTimer = null;
        if (mounted) void loadSpace(space);
      }, 100);
    };
    const track = (ev: string) =>
      subscribe(ev, scheduleReload).then((u) => {
        if (!mounted) {
          try { u?.(); } catch {}
          return undefined;
        }
        return u;
      });
    const unlisteners = [
      track('metadata_fixed'),
      track('library-updated'),
      track('audio-library-updated'),
      track('sse-resync'),
    ];
    return () => {
      mounted = false;
      if (reloadTimer) {
        clearTimeout(reloadTimer);
        reloadTimer = null;
      }
      for (const p of unlisteners) {
        p.then((u) => u?.()).catch(() => {});
      }
    };
  });
</script>

{#if loading}
  <div class="loading">{i18n.t('spaces.loading')}</div>
{:else if error}
  <div class="error">{error}</div>
{:else}
  <MainView
    title={i18n.t('spaces.title', {
      name: space === 'Focus'
        ? i18n.t('spaces.focus')
        : space === 'Workout'
        ? i18n.t('spaces.workout')
        : space === 'Relax'
        ? i18n.t('spaces.relax')
        : space === 'All'
        ? i18n.t('spaces.all')
        : space
    })}
    {tracks}
    showSparkles={true}
  />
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
