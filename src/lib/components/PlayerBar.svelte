<script lang="ts">
  import { onDestroy, tick } from 'svelte'
  import { call, subscribe, isTauri } from '../backend'
  import { portalToBody } from '../actions/portal'
  import { computePopoverAboveAnchor } from '../popoverPosition'
  import { safeLocalGet, safeLocalRemove, safeLocalSet } from '../storage'
  import { deviceId, isGuestMode } from '../deviceSync'
  import { roomSync } from '../roomSync.svelte'
  import { authState } from '../authState.svelte'
  import {
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Music,
    Volume2,
    VolumeX,
    Shuffle,
    Repeat,
    Repeat1,
    Sparkles,
    List,
    Heart,
    Moon,
    PictureInPicture,
    Maximize2,
    Download,
    EllipsisVertical,
    Cloud,
    HardDrive,
    MonitorSpeaker,
    Radio,
    Headphones,
    Check,
    ListMusic,
  } from '@lucide/svelte'
  import { audioState, formatDuration, resolveCoverUrl } from '../audio.svelte.ts'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { downloadState } from '../downloadState.svelte.ts'
  import { i18n } from '../i18n/index.svelte.ts'
  import MarqueeText from './MarqueeText.svelte'

  let { showContextPane = $bindable(false), isMiniPlayer = false } = $props()

  let isMoreMenuOpen = $state(false)
  const covers = createBrokenImageTracker()

  $effect(() => {
    const closeMenu = (e: MouseEvent) => {
      const target = e.target as HTMLElement
      if (
        !target.closest('.more-menu-wrapper') &&
        !target.closest('.btn-sleep') &&
        !target.closest('.sleep-timer-portal')
      ) {
        isMoreMenuOpen = false
        showSleepTimer = false
      }
    }
    if (isMoreMenuOpen || showSleepTimer) {
      setTimeout(() => window.addEventListener('click', closeMenu), 0)
    }
    return () => window.removeEventListener('click', closeMenu)
  })

  let isScrubbing = $state(false)
  let scrubValue = $state(0)

  const isRoomMode = $derived(roomSync.activePlaybackSource === 'room')
  const roomTrack = $derived(roomSync.currentTrack)
  const personalTrack = $derived(audioState.currentTrack)
  const matchedRoomLibraryTrack = $derived(
    isRoomMode && roomTrack ? audioState.tracks.find((t) => t.id === roomTrack.id) ?? null : null,
  )
  const activeTrackId = $derived(isRoomMode ? (roomTrack?.id ?? null) : (personalTrack?.id ?? null))
  const hasActiveTrack = $derived(isRoomMode ? Boolean(roomTrack) : Boolean(personalTrack))
  const activeCover = $derived(
    isRoomMode ? resolveCoverUrl(roomTrack?.cover_url) : personalTrack?.cover,
  )
  const activeTitle = $derived(
    isRoomMode
      ? roomTrack?.title || i18n.t('rooms.not_playing')
      : personalTrack?.title || i18n.t('player.not_playing'),
  )
  const activeArtist = $derived(
    isRoomMode
      ? roomTrack?.artist || roomSync.currentRoom?.meta.name || ''
      : personalTrack?.artist || i18n.t('player.select_track'),
  )
  const activeIsFavorite = $derived(
    isRoomMode ? Boolean(matchedRoomLibraryTrack?.is_favorite) : Boolean(personalTrack?.is_favorite),
  )
  const activeDuration = $derived(isRoomMode ? roomSync.duration : audioState.duration)
  const activeCurrentTime = $derived(isRoomMode ? roomSync.localCurrentTime : audioState.currentTime)
  const activeIsBuffering = $derived(!isRoomMode && audioState.isBuffering)
  const canControlActiveTransport = $derived(!isRoomMode || roomSync.canControlPlayback)
  const canSeekActive = $derived(
    isRoomMode ? roomSync.canControlPlayback && Boolean(roomTrack) : Boolean(personalTrack),
  )
  const canTogglePrimary = $derived(
    isRoomMode
      ? roomSync.autoplayBlocked && roomSync.isPlaying
        ? true
        : roomSync.canControlPlayback
          ? Boolean(roomTrack) || roomSync.queue.length > 0
          : roomSync.isPlaying
      : Boolean(personalTrack),
  )
  const activeIsPlaying = $derived(
    isRoomMode
      ? roomSync.isPlaying && !roomSync.localRoomAudioMuted && !roomSync.autoplayBlocked
      : audioState.isPlaying,
  )
  const activeRepeatMode = $derived<'none' | 'all' | 'one'>(
    isRoomMode
      ? roomSync.repeatMode === 'off'
        ? 'none'
        : roomSync.repeatMode
      : audioState.repeatMode,
  )
  const activeVolume = $derived(
    isRoomMode
      ? roomSync.localRoomAudioMuted
        ? 0
        : roomSync.effectiveVolume
      : audioState.volume,
  )
  const activeIsMuted = $derived(
    isRoomMode
      ? roomSync.localRoomAudioMuted || roomSync.effectiveVolume === 0
      : audioState.volume === 0,
  )
  const primaryActionLabel = $derived(
    isRoomMode && roomSync.autoplayBlocked && !roomSync.localRoomAudioMuted
      ? i18n.t('rooms.tap_to_enable_audio')
      : !isRoomMode && audioState.autoplayBlocked
        ? i18n.t('rooms.tap_to_enable_audio')
        : isRoomMode && !roomSync.canControlPlayback
          ? roomSync.localRoomAudioMuted
            ? i18n.t('player.unmute_room_local')
            : i18n.t('player.mute_room_local')
          : activeIsPlaying
            ? i18n.t('player.pause')
            : i18n.t('player.play'),
  )

  $effect(() => {
    // Reset scrubbing state if playback source, active track, or seek permission changes mid-drag
    void isRoomMode
    void (isRoomMode ? roomTrack?.id : personalTrack?.id)
    void canSeekActive
    isScrubbing = false
  })

  let scrubReleaseTimer: ReturnType<typeof setTimeout> | null = null
  const clearScrubReleaseTimer = () => {
    if (scrubReleaseTimer) {
      clearTimeout(scrubReleaseTimer)
      scrubReleaseTimer = null
    }
  }

  $effect(() => {
    if (!isScrubbing || typeof window === 'undefined') return
    const scheduleRelease = () => {
      clearScrubReleaseTimer()
      // Defer briefly so native `onchange` on the range input runs first.
      scrubReleaseTimer = setTimeout(() => {
        scrubReleaseTimer = null
        isScrubbing = false
      }, 50)
    }
    const immediateRelease = () => {
      clearScrubReleaseTimer()
      isScrubbing = false
    }
    window.addEventListener('pointerup', scheduleRelease, true)
    window.addEventListener('mouseup', scheduleRelease, true)
    window.addEventListener('touchend', scheduleRelease, true)
    window.addEventListener('pointercancel', immediateRelease, true)
    window.addEventListener('blur', immediateRelease)
    return () => {
      clearScrubReleaseTimer()
      window.removeEventListener('pointerup', scheduleRelease, true)
      window.removeEventListener('mouseup', scheduleRelease, true)
      window.removeEventListener('touchend', scheduleRelease, true)
      window.removeEventListener('pointercancel', immediateRelease, true)
      window.removeEventListener('blur', immediateRelease)
    }
  })

  onDestroy(() => {
    clearScrubReleaseTimer()
  })

  function openCurrentRoomView() {
    const roomId = roomSync.currentRoom?.meta.id
    if (!roomId || typeof window === 'undefined') return
    window.dispatchEvent(new CustomEvent('omni-navigate-rooms', { detail: { room_id: roomId } }))
  }

  function handlePrimaryPlayToggle() {
    if (isRoomMode) {
      if (roomSync.autoplayBlocked && roomSync.isPlaying) {
        void roomSync.unlockRoomAudio()
        return
      }
      if (roomSync.canControlPlayback) {
        if (roomSync.isPlaying && roomSync.localRoomAudioMuted) {
          roomSync.setRoomAudioMuted(false)
        } else if (roomSync.isPlaying) {
          void roomSync.pause()
        } else {
          void roomSync.play()
        }
      } else if (roomSync.isPlaying) {
        roomSync.toggleLocalMute()
      }
      return
    }
    if (audioState.autoplayBlocked) {
      void audioState.unlockPersonalAudio()
      return
    }
    audioState.togglePlay()
  }

  function handlePreviousTrack() {
    if (isRoomMode) {
      if (roomSync.canControlPlayback) {
        void roomSync.previous()
      }
      return
    }
    audioState.playPrevious()
  }

  function handleNextTrack() {
    if (isRoomMode) {
      if (roomSync.canControlPlayback) {
        void roomSync.skip()
      }
      return
    }
    audioState.playNext()
  }

  function handleToggleRepeat() {
    if (isRoomMode) {
      if (roomSync.canControlPlayback) {
        void roomSync.cycleRepeatMode()
      }
      return
    }
    audioState.toggleRepeat()
  }

  function handleToggleMute() {
    if (isRoomMode) {
      roomSync.toggleLocalMute()
      return
    }
    audioState.toggleMute()
  }

  const handleSeekStart = () => {
    if (!canSeekActive) return
    clearScrubReleaseTimer()
    scrubValue = progress
    isScrubbing = true
  }

  const handleSeekInput = (event: Event) => {
    if (!canSeekActive) return
    const target = event.target as HTMLInputElement
    const pct = Number(target.value)
    if (Number.isFinite(pct)) {
      scrubValue = Math.max(0, Math.min(100, pct))
    }
  }

  const handleSeekEnd = (event: Event) => {
    clearScrubReleaseTimer()
    if (!canSeekActive) {
      isScrubbing = false
      return
    }
    const target = event.target as HTMLInputElement
    const pct = Number(target.value)
    const clampedPct = Number.isFinite(pct) ? Math.max(0, Math.min(100, pct)) : scrubValue
    const seconds = (clampedPct / 100) * activeDuration
    scrubValue = clampedPct
    if (isRoomMode) {
      void roomSync.seek(seconds)
    } else {
      audioState.seek(seconds)
    }
    isScrubbing = false
  }

  const isVolumeSliderLocked = $derived(
    isRoomMode && roomSync.isVolumeSynced && !roomSync.canControlPlayback,
  )

  const handleVolumeInput = (event: Event) => {
    if (isVolumeSliderLocked) return
    const target = event.target as HTMLInputElement
    const val = Number(target.value)
    if (isRoomMode) {
      if (roomSync.localRoomAudioMuted && val > 0) {
        roomSync.setRoomAudioMuted(false)
      }
      if (roomSync.isVolumeSynced && roomSync.canControlPlayback) {
        void roomSync.setVolume(val)
      } else {
        roomSync.setLocalVolume(val)
      }
      return
    }
    audioState.setVolume(val)
  }

  let favoritePending = $state(false)

  async function toggleFavorite() {
    if (!authState.canWrite || !activeTrackId || favoritePending) return
    const targetId = activeTrackId
    const prevFav = activeIsFavorite
    const nextFav = !prevFav
    const inRoom = isRoomMode
    favoritePending = true
    if (!inRoom && audioState.currentTrack && audioState.currentTrack.id === targetId) {
      audioState.currentTrack.is_favorite = nextFav
    }
    const libTrack = audioState.tracks.find((t) => t.id === targetId)
    if (libTrack && libTrack !== audioState.currentTrack) {
      libTrack.is_favorite = nextFav
    }
    try {
      await call('toggle_favorite', { trackId: targetId })
    } catch (e) {
      if (!inRoom && audioState.currentTrack && audioState.currentTrack.id === targetId) {
        audioState.currentTrack.is_favorite = prevFav
      }
      if (libTrack && libTrack !== audioState.currentTrack) {
        libTrack.is_favorite = prevFav
      }
      console.error('Failed to toggle favorite', e)
    } finally {
      favoritePending = false
    }
  }

  // Sleep timer — driven by an absolute end-timestamp (instead of a naive
  // per-minute countdown) so it stays accurate regardless of setInterval
  // drift, and survives a page/WebView reload via localStorage.
  const SLEEP_TIMER_KEY = 'omni_sleep_timer_end'
  let showSleepTimer = $state(false)
  let sleepTimerMinutes = $state(0)
  let sleepTimerEndAt: number | null = $state(null)
  let sleepTimerInterval: ReturnType<typeof setInterval> | null = null
  let playerBarEl = $state<HTMLElement | null>(null)
  let sleepBtnEl = $state<HTMLButtonElement | null>(null)
  let moreBtnEl = $state<HTMLButtonElement | null>(null)
  let sleepMenuEl = $state<HTMLDivElement | null>(null)
  let sleepTimerAnchorSource = $state<'sleep' | 'more'>('sleep')
  let sleepTimerStyle = $state('')

  function isVisibleTrigger(el: HTMLElement | null): el is HTMLElement {
    if (!el) return false
    const rect = el.getBoundingClientRect()
    return rect.width > 0 && rect.height > 0
  }

  function updateSleepTimerPosition() {
    if (typeof window === 'undefined') return
    const preferred = sleepTimerAnchorSource === 'more' ? moreBtnEl : sleepBtnEl
    const alternate = sleepTimerAnchorSource === 'more' ? sleepBtnEl : moreBtnEl
    const anchorEl = isVisibleTrigger(preferred)
      ? preferred
      : isVisibleTrigger(alternate)
        ? alternate
        : null
    const anchorRect = anchorEl ? anchorEl.getBoundingClientRect() : null
    const playerBarTop = playerBarEl?.getBoundingClientRect().top ?? null
    const menuWidth = sleepMenuEl?.offsetWidth || 172
    const { left, bottom } = computePopoverAboveAnchor(
      anchorRect,
      menuWidth,
      window.innerWidth || 1024,
      window.innerHeight || 768,
      { margin: 12, gap: 10, playerBarTop },
    )
    sleepTimerStyle = `left: ${left}px; bottom: ${bottom}px;`
  }

  async function toggleSleepTimer(source: 'sleep' | 'more') {
    if (showSleepTimer && sleepTimerAnchorSource === source) {
      showSleepTimer = false
      return
    }
    sleepTimerAnchorSource = source
    isMoreMenuOpen = false
    showSleepTimer = true
    updateSleepTimerPosition()
    await tick()
    updateSleepTimerPosition()
  }

  $effect(() => {
    if (!showSleepTimer || typeof window === 'undefined') return
    const onReposition = () => updateSleepTimerPosition()
    window.addEventListener('resize', onReposition)
    window.addEventListener('scroll', onReposition, true)
    return () => {
      window.removeEventListener('resize', onReposition)
      window.removeEventListener('scroll', onReposition, true)
    }
  })

  function persistSleepTimer() {
    if (sleepTimerEndAt) {
      safeLocalSet(SLEEP_TIMER_KEY, String(sleepTimerEndAt))
    } else {
      safeLocalRemove(SLEEP_TIMER_KEY)
    }
  }

  function stopSleepTimer() {
    if (sleepTimerInterval) {
      clearInterval(sleepTimerInterval)
      sleepTimerInterval = null
    }
    sleepTimerEndAt = null
    sleepTimerMinutes = 0
    persistSleepTimer()
  }

  function tickSleepTimer() {
    if (!sleepTimerEndAt) return
    const remainingMs = sleepTimerEndAt - Date.now()
    if (remainingMs <= 0) {
      stopSleepTimer()
      if (audioState.isPlaying) audioState.togglePlay()
      if (roomSync.isInRoom) {
        if (roomSync.canControlPlayback) {
          void roomSync.pause()
        } else {
          void roomSync.leaveRoom()
        }
      }
      return
    }
    sleepTimerMinutes = Math.ceil(remainingMs / 60000)
  }

  function startSleepTimer(minutes: number) {
    showSleepTimer = false
    if (minutes <= 0) {
      stopSleepTimer()
      return
    }
    if (sleepTimerInterval) clearInterval(sleepTimerInterval)
    sleepTimerEndAt = Date.now() + minutes * 60000
    sleepTimerMinutes = minutes
    persistSleepTimer()
    sleepTimerInterval = setInterval(tickSleepTimer, 1000)
  }

  // The sleep timer lives in this component, so the chat tool reaches it here.
  // Addressed to the device the user is talking to: a timer set from the phone
  // should not silence the desktop.
  const unlistenSleepTimer = subscribe<{ minutes: number; target_device_id?: string | null }>(
    'agent-sleep-timer',
    (event) => {
      const { minutes, target_device_id } = event.payload
      if (isGuestMode() && target_device_id !== deviceId()) {
        return
      }
      if (
        target_device_id &&
        target_device_id !== deviceId() &&
        !(isTauri() && target_device_id === 'desktop')
      ) {
        return
      }
      startSleepTimer(Math.round(minutes ?? 0))
    },
  )

  onDestroy(() => {
    clearScrubReleaseTimer()
    unlistenSleepTimer.then((fn) => fn?.()).catch(() => {})
  })

  // Restore an in-progress sleep timer across reloads, and clean up the
  // interval when this (always-mounted) component is destroyed.
  $effect(() => {
    const raw = safeLocalGet(SLEEP_TIMER_KEY)
    if (raw) {
      const endAt = parseInt(raw, 10)
      if (Number.isFinite(endAt) && endAt > Date.now()) {
        sleepTimerEndAt = endAt
        sleepTimerMinutes = Math.ceil((endAt - Date.now()) / 60000)
        sleepTimerInterval = setInterval(tickSleepTimer, 1000)
      } else {
        safeLocalRemove(SLEEP_TIMER_KEY)
      }
    }
    return () => {
      if (sleepTimerInterval) clearInterval(sleepTimerInterval)
    }
  })

  const progress = $derived(
    activeDuration > 0 ? Math.min(100, (activeCurrentTime / activeDuration) * 100) : 0,
  )

  const displayProgress = $derived(isScrubbing ? scrubValue : progress)
  const displayTime = $derived(
    isScrubbing ? (scrubValue / 100) * activeDuration : activeCurrentTime,
  )
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      isMoreMenuOpen = false
      showSleepTimer = false
    }
  }}
/>

{#if isMiniPlayer}
  <!-- Mini Player Layout (Square, Edge-to-Edge Cover) -->
  <div
    class="mini-player-container glass"
    data-tauri-drag-region
    style="background-image: url('{activeCover || ''}')"
  >
    <div class="cover-overlay" data-tauri-drag-region></div>

    {#if !hasActiveTrack}
      <div class="placeholder-icon" data-tauri-drag-region>
        <Music size="48" color="rgba(255,255,255,0.2)" aria-hidden="true" />
      </div>
    {/if}

    <div class="mini-player-content fade-in" data-tauri-drag-region>
      <div class="top-bar" class:has-switcher={roomSync.isInRoom}>
        {#if roomSync.isInRoom}
          <div
            class="mini-source-switcher"
            role="group"
            aria-label={i18n.t('player.playback_source')}
          >
            <button
              type="button"
              class="mini-source-pill"
              class:active={isRoomMode}
              aria-pressed={isRoomMode}
              aria-label={i18n.t('player.switch_to_room')}
              title={i18n.t('player.switch_to_room')}
              onclick={() => roomSync.selectPlaybackSource('room')}
            >
              <Radio size="13" aria-hidden="true" />
              <span>{i18n.t('player.source_room')}</span>
            </button>
            <button
              type="button"
              class="mini-source-pill"
              class:active={!isRoomMode}
              aria-pressed={!isRoomMode}
              aria-label={i18n.t('player.switch_to_personal')}
              title={i18n.t('player.switch_to_personal')}
              data-no-room-unlock
              onclick={() => roomSync.selectPlaybackSource('personal')}
            >
              <Headphones size="13" aria-hidden="true" />
              <span>{i18n.t('player.source_personal')}</span>
            </button>
          </div>
        {/if}
        <button
          type="button"
          class="icon-btn-mini hover-scale press"
          aria-label={i18n.t('player.maximize')}
          title={i18n.t('player.maximize')}
          onclick={() => document.dispatchEvent(new CustomEvent('toggleMiniPlayer'))}
        >
          <Maximize2 size="16" aria-hidden="true" />
        </button>
      </div>

      <div class="bottom-section">
        <div class="track-info-mini">
          <span class="track-title-mini">
            <MarqueeText text={activeTitle} hoverOnly={true} />
          </span>
          <span class="track-artist-mini">
            <MarqueeText text={activeArtist} hoverOnly={true} />
          </span>
        </div>

        <div class="controls-mini">
          <button
            type="button"
            class="icon-btn-mini hover-scale press"
            aria-label={i18n.t('player.previous')}
            title={canControlActiveTransport
              ? i18n.t('player.previous')
              : i18n.t('rooms.listener_disabled')}
            disabled={!canControlActiveTransport}
            onclick={handlePreviousTrack}
          >
            <SkipBack size="24" fill="currentColor" aria-hidden="true" />
          </button>
          <button
            type="button"
            class="play-btn-mini hover-scale press"
            aria-label={primaryActionLabel}
            title={primaryActionLabel}
            onclick={handlePrimaryPlayToggle}
            disabled={!canTogglePrimary}
          >
            {#if activeIsPlaying}
              <Pause size="32" fill="currentColor" aria-hidden="true" />
            {:else}
              <Play size="32" fill="currentColor" style="margin-left: 4px" aria-hidden="true" />
            {/if}
          </button>
          <button
            type="button"
            class="icon-btn-mini hover-scale press"
            aria-label={i18n.t('player.next')}
            title={canControlActiveTransport
              ? i18n.t('player.next')
              : i18n.t('rooms.listener_disabled')}
            disabled={!canControlActiveTransport}
            onclick={handleNextTrack}
          >
            <SkipForward size="24" fill="currentColor" aria-hidden="true" />
          </button>
        </div>

        <div class="scrubber-mini">
          <input
            type="range"
            min="0"
            max="100"
            step="0.1"
            aria-label={i18n.t('player.playback_progress')}
            value={displayProgress}
            onpointerdown={handleSeekStart}
            ontouchstart={handleSeekStart}
            oninput={handleSeekInput}
            onchange={handleSeekEnd}
            onblur={() => { isScrubbing = false }}
            disabled={!canSeekActive}
          />
        </div>
      </div>
    </div>
  </div>
{:else}
  <!-- Standard Player Layout -->
  <footer id="tour-player-bar" class="player-bar glass" class:in-room={roomSync.isInRoom} bind:this={playerBarEl}>
    {#if roomSync.isInRoom}
      <div
        class="mobile-room-source-strip"
        role="group"
        aria-label={i18n.t('player.playback_source')}
      >
        <button
          type="button"
          class="source-pill"
          class:active={isRoomMode}
          aria-pressed={isRoomMode}
          onclick={() => roomSync.selectPlaybackSource('room')}
        >
          <Radio size="13" aria-hidden="true" />
          <span>{i18n.t('player.source_room')}</span>
          {#if roomSync.isPlaying}
            <span class="source-live-dot" aria-hidden="true"></span>
          {/if}
        </button>
        <button
          type="button"
          class="source-pill"
          class:active={!isRoomMode}
          aria-pressed={!isRoomMode}
          data-no-room-unlock
          onclick={() => roomSync.selectPlaybackSource('personal')}
        >
          <Headphones size="13" aria-hidden="true" />
          <span>{i18n.t('player.source_personal')}</span>
          {#if audioState.isPlaying}
            <span class="source-live-dot" aria-hidden="true"></span>
          {/if}
        </button>
        {#if roomSync.currentRoom}
          <button
            type="button"
            class="mobile-open-room-btn"
            onclick={openCurrentRoomView}
            aria-label={i18n.t('player.open_room', { name: roomSync.currentRoom.meta.name })}
          >
            <span>{roomSync.currentRoom.meta.name}</span>
          </button>
        {/if}
      </div>
    {/if}

    <div class="now-playing">
      {#if hasActiveTrack || (isRoomMode && roomSync.currentRoom)}
        <div class="cover" aria-hidden="true">
          {#if covers.usable(activeCover)}
            <img src={covers.usable(activeCover)} alt={activeTitle} onerror={covers.handleError} />
          {:else}
            <div class="cover-placeholder"><Music size="24" aria-hidden="true" /></div>
          {/if}
        </div>
        <div class="track-info">
          <span class="track-title">
            {#if isRoomMode ? roomTrack?.source_type === 'stream' : personalTrack?.source_type === 'stream'}
              <span class="stream-badge" title={i18n.t('player.streaming_from_yt')}>
                <Cloud size="12" aria-hidden="true" /> {i18n.t('player.stream_badge')}
              </span>
              {#if !isRoomMode && audioState.activePlaybackMode === 'mix'}
                <span
                  class="mode-badge"
                  title={audioState.activeCollectionTitle || i18n.t('player.mode_radio_mix')}
                >
                  <Radio size="11" aria-hidden="true" /> {i18n.t('player.mode_radio_mix')}
                </span>
              {:else if !isRoomMode && audioState.activePlaybackMode === 'playlist'}
                <span
                  class="mode-badge"
                  title={audioState.activeCollectionTitle || i18n.t('player.mode_yt_playlist')}
                >
                  <ListMusic size="11" aria-hidden="true" /> {i18n.t('player.mode_yt_playlist')}
                </span>
              {/if}
            {:else if isRoomMode ? roomTrack?.video_id : personalTrack?.video_id}
              <span class="offline-badge" title={i18n.t('player.stream_upgraded')}>
                <HardDrive size="12" aria-hidden="true" /> {i18n.t('player.offline_badge')}
              </span>
            {/if}
            <MarqueeText text={activeTitle} hoverOnly={true} />
          </span>
          <div class="track-subline">
            {#if isRoomMode && roomSync.currentRoom}
              <button
                type="button"
                class="room-badge"
                data-testid="player-room-badge"
                title={i18n.t('player.open_room', { name: roomSync.currentRoom.meta.name })}
                aria-label={i18n.t('player.open_room', { name: roomSync.currentRoom.meta.name })}
                onclick={openCurrentRoomView}
              >
                <Radio size="11" aria-hidden="true" />
                <span class="room-badge-text">{roomSync.currentRoom.meta.name}</span>
              </button>
              {#if roomSync.localRoomAudioMuted}
                <span class="muted-badge" title={i18n.t('player.room_muted_badge')}>
                  <VolumeX size="11" aria-hidden="true" />
                </span>
              {:else if roomSync.autoplayBlocked}
                <button
                  type="button"
                  class="autoplay-unlock-badge"
                  data-testid="playerbar-unlock-audio-btn"
                  title={i18n.t('rooms.tap_to_enable_audio')}
                  aria-label={i18n.t('rooms.tap_to_enable_audio')}
                  onclick={() => roomSync.unlockRoomAudio()}
                >
                  <Volume2 size="11" aria-hidden="true" />
                  <span>{i18n.t('rooms.tap_to_enable_audio')}</span>
                </button>
              {/if}
            {:else if !isRoomMode && audioState.isMirroring}
              <!-- Another device owns playback; transport here forwards to it. -->
              <button
                type="button"
                class="device-badge"
                title={i18n.t('player.playing_on_device', { device: audioState.activeDeviceName })}
                onclick={() => audioState.takeOverPlayback()}
              >
                <MonitorSpeaker size="12" aria-hidden="true" /> {audioState.activeDeviceName}
              </button>
            {:else if !isRoomMode && audioState.autoplayBlocked}
              <button
                type="button"
                class="autoplay-unlock-badge"
                data-testid="playerbar-personal-unlock-audio-btn"
                title={i18n.t('rooms.tap_to_enable_audio')}
                aria-label={i18n.t('rooms.tap_to_enable_audio')}
                onclick={() => audioState.unlockPersonalAudio()}
              >
                <Volume2 size="11" aria-hidden="true" />
                <span>{i18n.t('rooms.tap_to_enable_audio')}</span>
              </button>
            {/if}
            <span class="track-artist"><MarqueeText text={activeArtist} hoverOnly={true} /></span>
          </div>
        </div>
        {#if authState.canWrite && activeTrackId}
          <button
            type="button"
            class="icon-btn btn-fav-inline hover-lift press {activeIsFavorite ? 'favorite-active' : ''}"
            aria-label={i18n.t('player.toggle_favorite')}
            aria-pressed={activeIsFavorite}
            disabled={favoritePending}
            onclick={toggleFavorite}
          >
            <Heart size="18" fill={activeIsFavorite ? 'currentColor' : 'none'} aria-hidden="true" />
          </button>
        {/if}
      {:else}
        <div class="cover" aria-hidden="true">
          <div class="cover-placeholder"><Music size="24" aria-hidden="true" /></div>
        </div>
        <div class="track-info">
          <span class="track-title"><MarqueeText text={i18n.t('player.not_playing')} hoverOnly={true} /></span>
          <span class="track-artist"><MarqueeText text={i18n.t('player.select_track')} hoverOnly={true} /></span>
        </div>
      {/if}
    </div>

    <div class="controls">
      <div class="buttons">
        <button
          type="button"
          class="icon-btn hide-mobile-transport hover-lift press {!isRoomMode && audioState.isShuffle ? 'active' : ''}"
          aria-label={i18n.t('player.shuffle')}
          aria-pressed={!isRoomMode && audioState.isShuffle}
          title={isRoomMode ? i18n.t('player.room_shuffle_disabled') : i18n.t('player.shuffle')}
          disabled={isRoomMode}
          onclick={audioState.toggleShuffle}
        >
          <Shuffle size="18" aria-hidden="true" />
        </button>
        <button
          type="button"
          class="icon-btn hover-lift press"
          aria-label={i18n.t('player.previous')}
          title={canControlActiveTransport
            ? i18n.t('player.previous')
            : i18n.t('rooms.listener_disabled')}
          disabled={!canControlActiveTransport}
          onclick={handlePreviousTrack}
        >
          <SkipBack size="20" fill="currentColor" aria-hidden="true" />
        </button>
        <button
          type="button"
          class="play-btn hover-lift press"
          data-testid="player-play-toggle"
          aria-label={primaryActionLabel}
          title={isRoomMode && !roomSync.canControlPlayback && !roomSync.isPlaying
            ? i18n.t('rooms.listener_disabled')
            : primaryActionLabel}
          onclick={handlePrimaryPlayToggle}
          disabled={!canTogglePrimary}
        >
          {#if activeIsPlaying}
            <Pause size="20" fill="currentColor" aria-hidden="true" />
          {:else}
            <Play size="20" fill="currentColor" style="margin-left: 2px" aria-hidden="true" />
          {/if}
        </button>
        <button
          type="button"
          class="icon-btn hover-lift press"
          aria-label={i18n.t('player.next')}
          title={canControlActiveTransport
            ? i18n.t('player.next')
            : i18n.t('rooms.listener_disabled')}
          disabled={!canControlActiveTransport}
          onclick={handleNextTrack}
        >
          <SkipForward size="20" fill="currentColor" aria-hidden="true" />
        </button>
        <button
          type="button"
          class="icon-btn hide-mobile-transport hover-lift press {activeRepeatMode !== 'none' ? 'active' : ''}"
          aria-label={i18n.t('player.repeat')}
          aria-pressed={activeRepeatMode !== 'none'}
          title={canControlActiveTransport
            ? i18n.t('player.repeat')
            : i18n.t('rooms.listener_disabled')}
          disabled={!canControlActiveTransport}
          onclick={handleToggleRepeat}
        >
          {#if activeRepeatMode === 'one'}
            <Repeat1 size="18" aria-hidden="true" />
          {:else}
            <Repeat size="18" aria-hidden="true" />
          {/if}
        </button>
      </div>

      <div class="scrubber" class:buffering={activeIsBuffering}>
        <span class="time">
          {#if activeIsBuffering}
            {#if audioState.bufferProgress != null}
              <span class="buffering-pct">{Math.round(audioState.bufferProgress)}%</span>
            {:else}
              <span class="buffering-dots">•••</span>
            {/if}
          {:else}
            {formatDuration(displayTime)}
          {/if}
        </span>
        <input
          type="range"
          min="0"
          max="100"
          step="0.1"
          aria-label={i18n.t('player.playback_progress')}
          title={isRoomMode && !roomSync.canControlPlayback
            ? i18n.t('rooms.listener_disabled')
            : i18n.t('player.playback_progress')}
          value={displayProgress}
          disabled={!canSeekActive}
          onpointerdown={handleSeekStart}
          ontouchstart={handleSeekStart}
          oninput={handleSeekInput}
          onchange={handleSeekEnd}
          onblur={() => { isScrubbing = false }}
        />
        <span class="time">{formatDuration(activeDuration)}</span>
      </div>
    </div>

    <div class="extra-controls">
      {#if roomSync.isInRoom}
        <div
          class="source-switcher desktop-source-switcher"
          role="group"
          aria-label={i18n.t('player.playback_source')}
          data-testid="player-source-switcher"
        >
          <button
            type="button"
            class="source-pill"
            class:active={isRoomMode}
            aria-pressed={isRoomMode}
            data-testid="player-source-room"
            title={i18n.t('player.switch_to_room')}
            onclick={() => roomSync.selectPlaybackSource('room')}
          >
            <Radio size="14" aria-hidden="true" />
            <span>{i18n.t('player.source_room')}</span>
            {#if roomSync.isPlaying}
              <span class="source-live-dot" aria-hidden="true"></span>
            {/if}
          </button>
          <button
            type="button"
            class="source-pill"
            class:active={!isRoomMode}
            aria-pressed={!isRoomMode}
            data-testid="player-source-personal"
            data-no-room-unlock
            title={i18n.t('player.switch_to_personal')}
            onclick={() => roomSync.selectPlaybackSource('personal')}
          >
            <Headphones size="14" aria-hidden="true" />
            <span>{i18n.t('player.source_personal')}</span>
            {#if audioState.isPlaying}
              <span class="source-live-dot" aria-hidden="true"></span>
            {/if}
          </button>
        </div>
      {/if}
      {#if downloadState.isActive}
        <div
          class="dl-pill"
          class:dl-done={downloadState.phase === 'done'}
          class:dl-error={downloadState.phase === 'error'}
          title={downloadState.title}
        >
          <Download size={14} aria-hidden="true" />
          <span class="dl-pill-pct">{downloadState.percent}%</span>
          <div class="dl-pill-bar">
            <div class="dl-pill-fill" style="width: {downloadState.percent}%"></div>
          </div>
        </div>
      {/if}
      <div style="position: relative;" class="btn-sleep">
        <button
          bind:this={sleepBtnEl}
          type="button"
          class="icon-btn hover-lift press {sleepTimerMinutes > 0 ? 'active' : ''}"
          aria-label={i18n.t('player.sleep_timer')}
          aria-expanded={showSleepTimer}
          title={sleepTimerMinutes > 0
            ? i18n.t('player.sleep_timer_left', { minutes: sleepTimerMinutes })
            : i18n.t('player.set_sleep_timer')}
          onclick={() => void toggleSleepTimer('sleep')}
        >
          <Moon size="18" fill={sleepTimerMinutes > 0 ? 'currentColor' : 'none'} aria-hidden="true" />
        </button>
      </div>

      {#if showSleepTimer}
        <!-- Backdrop: portaled click-away overlay behind the sleep timer menu -->
        <div
          use:portalToBody
          class="sleep-timer-backdrop"
          role="presentation"
          onclick={() => (showSleepTimer = false)}
        ></div>
        <!-- Portal: mounted on document.body to escape the footer's backdrop-filter stacking context -->
        <div use:portalToBody class="sleep-timer-portal" style={sleepTimerStyle}>
          <div bind:this={sleepMenuEl} class="sleep-timer-menu glass">
            <div class="timer-title">
              <span>{i18n.t('player.sleep_timer')}</span>
              {#if sleepTimerMinutes > 0}
                <span class="timer-remaining-pill">{sleepTimerMinutes}m</span>
              {/if}
            </div>
            <button type="button" class="timer-option" class:active={sleepTimerMinutes === 0} onclick={() => startSleepTimer(0)}>
              <span>{i18n.t('player.timer_off')}</span>
              {#if sleepTimerMinutes === 0}
                <Check size={14} aria-hidden="true" />
              {/if}
            </button>
            {#each [15, 30, 45] as mins}
              <button type="button" class="timer-option" class:active={sleepTimerMinutes > 0 && sleepTimerMinutes === mins} onclick={() => startSleepTimer(mins)}>
                <span>{i18n.t('player.minutes', { count: mins })}</span>
                {#if sleepTimerMinutes > 0 && sleepTimerMinutes === mins}
                  <Check size={14} aria-hidden="true" />
                {/if}
              </button>
            {/each}
            <button type="button" class="timer-option" class:active={sleepTimerMinutes > 0 && sleepTimerMinutes === 60} onclick={() => startSleepTimer(60)}>
              <span>{i18n.t('player.one_hour')}</span>
              {#if sleepTimerMinutes > 0 && sleepTimerMinutes === 60}
                <Check size={14} aria-hidden="true" />
              {/if}
            </button>
          </div>
        </div>
      {/if}
      <button
        type="button"
        class="icon-btn btn-queue hover-lift press"
        data-testid="btn-queue"
        aria-label={i18n.t('player.queue')}
        title={i18n.t('player.queue')}
        onclick={() => document.dispatchEvent(new CustomEvent('navToQueue'))}
      >
        <List size="18" aria-hidden="true" />
      </button>
      <button
        type="button"
        class="icon-btn hover-lift press {showContextPane ? 'active' : ''}"
        data-testid="btn-omni-context"
        aria-label={i18n.t('player.omni_context')}
        aria-pressed={showContextPane}
        title={i18n.t('player.omni_context')}
        onclick={() => (showContextPane = !showContextPane)}
      >
        <Sparkles size="18" aria-hidden="true" />
      </button>
      <button
        type="button"
        class="icon-btn btn-mute-desktop hover-lift press"
        aria-label={isRoomMode
          ? roomSync.localRoomAudioMuted
            ? i18n.t('player.unmute_room_local')
            : i18n.t('player.mute_room_local')
          : i18n.t('player.mute')}
        aria-pressed={activeIsMuted}
        title={isRoomMode
          ? roomSync.localRoomAudioMuted
            ? i18n.t('player.unmute_room_local')
            : i18n.t('player.mute_room_local')
          : i18n.t('player.mute')}
        onclick={handleToggleMute}
      >
        {#if activeIsMuted}
          <VolumeX size="18" aria-hidden="true" />
        {:else}
          <Volume2 size="18" aria-hidden="true" />
        {/if}
      </button>
      <input
        type="range"
        class="volume-slider"
        min="0"
        max="100"
        step="1"
        aria-label={isRoomMode
          ? roomSync.isVolumeSynced
            ? i18n.t('player.room_volume_synced')
            : i18n.t('player.room_volume_local')
          : i18n.t('player.volume')}
        title={isRoomMode
          ? roomSync.isVolumeSynced
            ? i18n.t('player.room_volume_synced')
            : i18n.t('player.room_volume_local')
          : i18n.t('player.volume')}
        disabled={isVolumeSliderLocked}
        value={activeVolume}
        oninput={handleVolumeInput}
      />
      <span class="volume-value">{activeVolume}%</span>
      {#if isTauri()}
      <button
        type="button"
        class="icon-btn btn-miniplayer hover-lift press"
        aria-label={i18n.t('player.mini_player')}
        title={i18n.t('player.mini_player')}
        onclick={() => document.dispatchEvent(new CustomEvent('toggleMiniPlayer'))}
      >
        <PictureInPicture size="18" aria-hidden="true" />
      </button>
      {/if}

      <div class="more-menu-wrapper" style="position: relative;">
        <button
          bind:this={moreBtnEl}
          type="button"
          class="icon-btn btn-more hover-lift press {isMoreMenuOpen ? 'active' : ''}"
          aria-label={i18n.t('player.more_options')}
          aria-expanded={isMoreMenuOpen}
          title={i18n.t('player.more_options')}
          onclick={() => (isMoreMenuOpen = !isMoreMenuOpen)}
        >
          <EllipsisVertical size="18" aria-hidden="true" />
        </button>

        {#if isMoreMenuOpen}
          <div class="more-menu glass fade-in">
            {#if roomSync.isInRoom}
              <button
                type="button"
                class="more-menu-item"
                onclick={() => {
                  roomSync.selectPlaybackSource(isRoomMode ? 'personal' : 'room')
                  isMoreMenuOpen = false
                }}
              >
                {#if isRoomMode}
                  <Headphones size="16" aria-hidden="true" />
                  <span>{i18n.t('player.switch_to_personal')}</span>
                {:else}
                  <Radio size="16" aria-hidden="true" />
                  <span>{i18n.t('player.switch_to_room')}</span>
                {/if}
              </button>
              {#if roomSync.currentRoom}
                <button
                  type="button"
                  class="more-menu-item"
                  onclick={() => {
                    openCurrentRoomView()
                    isMoreMenuOpen = false
                  }}
                >
                  <Radio size="16" aria-hidden="true" color="var(--accent)" />
                  <span>{i18n.t('player.open_room', { name: roomSync.currentRoom.meta.name })}</span>
                </button>
              {/if}
            {/if}
            <button
              type="button"
              class="more-menu-item"
              onclick={() => {
                showContextPane = !showContextPane
                isMoreMenuOpen = false
              }}
            >
              <Sparkles
                size="16"
                aria-hidden="true"
                color={showContextPane ? 'var(--accent)' : 'currentColor'}
              />
              <span style={showContextPane ? 'color: var(--accent)' : ''}
                >{i18n.t('player.omni_context')}</span
              >
            </button>
            <button
              type="button"
              class="more-menu-item"
              onclick={() => void toggleSleepTimer('more')}
            >
              <Moon
                size="16"
                aria-hidden="true"
                fill={sleepTimerMinutes > 0 ? 'var(--accent)' : 'none'}
                color={sleepTimerMinutes > 0 ? 'var(--accent)' : 'currentColor'}
              />
              <span style={sleepTimerMinutes > 0 ? 'color: var(--accent)' : ''}
                >{i18n.t('player.sleep_timer')}{sleepTimerMinutes > 0 ? ` (${sleepTimerMinutes}m)` : ''}</span
              >
            </button>
            <button
              type="button"
              class="more-menu-item"
              onclick={() => {
                document.dispatchEvent(new CustomEvent('navToQueue'))
                isMoreMenuOpen = false
              }}
            >
              <List size="16" aria-hidden="true" />
              <span>{i18n.t('player.queue')}</span>
            </button>
            <button
              type="button"
              class="more-menu-item"
              onclick={() => {
                handleToggleMute()
                isMoreMenuOpen = false
              }}
            >
              {#if activeIsMuted}
                <VolumeX size="16" aria-hidden="true" />
              {:else}
                <Volume2 size="16" aria-hidden="true" />
              {/if}
              <span>{isRoomMode
                ? roomSync.localRoomAudioMuted
                  ? i18n.t('player.unmute_room_local')
                  : i18n.t('player.mute_room_local')
                : i18n.t('player.mute')}</span>
            </button>
            {#if isTauri()}
              <button
                type="button"
                class="more-menu-item"
                onclick={() => {
                  isMoreMenuOpen = false
                  document.dispatchEvent(new CustomEvent('toggleMiniPlayer'))
                }}
              >
                <PictureInPicture size="16" aria-hidden="true" />
                <span>{i18n.t('player.mini_player')}</span>
              </button>
            {/if}
            {#if authState.canWrite && activeTrackId}
              <button
                type="button"
                class="more-menu-item"
                disabled={favoritePending}
                onclick={() => {
                  toggleFavorite()
                  isMoreMenuOpen = false
                }}
              >
                <Heart
                  size="16"
                  aria-hidden="true"
                  fill={activeIsFavorite ? 'var(--accent)' : 'none'}
                  color={activeIsFavorite ? 'var(--accent)' : 'currentColor'}
                />
                <span style={activeIsFavorite ? 'color: var(--accent)' : ''}
                  >{i18n.t('player.toggle_favorite')}</span
                >
              </button>
            {/if}
          </div>
        {/if}
      </div>
    </div>

    {#if audioState.error}
      {@const shortError =
        audioState.error.length > 80 ? audioState.error.slice(0, 80) + '…' : audioState.error}
      <div class="error-toast" role="alert" title={audioState.error}>{shortError}</div>
    {/if}

    {#if audioState.upgradeToastMessage}
      <div class="upgrade-toast" role="status">
        <Sparkles size="14" style="margin-right: 6px;" />
        {audioState.upgradeToastMessage}
      </div>
    {/if}
  </footer>
{/if}

<style>
  .player-bar {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
    align-items: center;
    gap: 16px;
    width: 100%;
    height: 105px;
    padding: 12px 28px;
    box-sizing: border-box;
    border-top: 1px solid var(--glass-border);
    flex-shrink: 0;
    z-index: 100;
  }

  .now-playing {
    display: flex;
    align-items: center;
    justify-self: start;
    gap: 14px;
    inline-size: 100%;
    min-inline-size: 0;
    max-inline-size: 340px;
  }

  .cover {
    width: 58px;
    height: 58px;
    border-radius: 8px;
    overflow: hidden;
    flex-shrink: 0;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
  }

  .cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .cover-placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    color: var(--text-muted);
    font-size: 24px;
  }

  .track-info {
    display: flex;
    flex-direction: column;
    gap: 3px;
    flex: 1;
    min-width: 0;
  }

  .track-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-h);
    font-weight: 600;
    font-size: 14px;
    letter-spacing: -0.01em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* The title takes whatever the badges leave, and is allowed to shrink.
     `.marquee-container` asks for `width: 100%`, and a flex item's automatic
     minimum size is its own content — so it refused to shrink, overflowed, and
     the row's `overflow: hidden` clipped from the right. With a device badge
     and a stream badge both present that clipped the title away entirely and
     cut the stream badge mid-word. `min-width: 0` is what lets it shrink. */
  .track-title :global(.marquee-container) {
    flex: 1 1 0;
    min-width: 0;
    width: auto;
  }


  /* Stream and Offline are two states of one thing — where this track's audio
     comes from — so they share a pill and differ only by icon and word.
     Stream used to carry none of this: with no font-size it inherited the
     title's 14px/600 and read as part of the song name, and with no gap the
     cloud glyph collided with the word beside it. */
  .stream-badge,
  .offline-badge,
  .mode-badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 6px;
    border-radius: 4px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--accent);
    background: rgba(30, 215, 96, 0.14);
    vertical-align: middle;
    /* The title beside it is a marquee that can grow without bound; without
       this the badge is what gets squeezed away. */
    flex-shrink: 0;
  }

  .track-subline {
    display: flex;
    align-items: center;
    gap: 6px;
    min-inline-size: 0;
  }

  .track-artist {
    display: block;
    min-inline-size: 0;
    color: var(--text-secondary);
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .track-subline .track-artist {
    flex: 1 1 0;
  }

  .controls {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    justify-self: center;
    inline-size: clamp(210px, 34vw, 540px);
    min-inline-size: 0;
    max-inline-size: 100%;
    gap: 8px;
  }

  .buttons {
    display: flex;
    align-items: center;
    gap: 16px;
  }

  .icon-btn,
  .play-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: none;
    border-radius: 50%;
    background: transparent;
    color: var(--text-h);
    cursor: pointer;
    transition:
      transform 0.15s ease,
      background 0.2s ease,
      box-shadow 0.2s ease;
  }

  .icon-btn {
    width: 36px;
    height: 36px;
    font-size: 20px;
  }

  .play-btn {
    width: 46px;
    height: 46px;
    background: var(--accent);
    color: #000;
    font-size: 18px;
    box-shadow: var(--shadow-accent);
  }

  .play-btn:disabled {
    background: var(--text-disabled);
    color: var(--text-muted);
    box-shadow: none;
    cursor: not-allowed;
  }

  .icon-btn:disabled,
  .icon-btn-mini:disabled {
    opacity: 0.35;
    cursor: not-allowed;
    transform: none;
  }

  .icon-btn:hover:not(:disabled),
  .play-btn:hover:not(:disabled) {
    transform: scale(1.08);
    color: var(--text-h);
  }

  .scrubber input:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .source-switcher {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid var(--glass-border);
    flex-shrink: 0;
    margin-right: 4px;
  }

  .source-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 10px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
    transition:
      background 0.2s ease,
      color 0.2s ease,
      box-shadow 0.2s ease;
  }

  .source-pill:hover {
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.07);
  }

  .source-pill.active {
    background: rgba(29, 185, 84, 0.2);
    color: var(--accent);
    box-shadow: inset 0 0 0 1px rgba(29, 185, 84, 0.42);
  }

  .source-live-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 6px var(--accent);
    flex-shrink: 0;
  }

  .room-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 1px 7px;
    border: 1px solid rgba(29, 185, 84, 0.35);
    border-radius: 999px;
    font-size: 10px;
    font-weight: 600;
    color: var(--accent);
    background: rgba(29, 185, 84, 0.14);
    cursor: pointer;
    vertical-align: middle;
    flex-shrink: 0;
    max-inline-size: 52%;
    overflow: hidden;
  }

  .room-badge:hover {
    background: rgba(29, 185, 84, 0.26);
  }

  .room-badge-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .muted-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 2px 5px;
    border-radius: 4px;
    color: #fbbf24;
    background: rgba(251, 191, 36, 0.16);
    flex-shrink: 0;
  }

  .autoplay-unlock-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 7px;
    border-radius: 999px;
    border: 1px solid rgba(30, 215, 96, 0.45);
    color: var(--accent, #1ed760);
    background: rgba(30, 215, 96, 0.16);
    font-size: 10.5px;
    font-weight: 700;
    cursor: pointer;
    flex-shrink: 0;
    white-space: nowrap;
    transition: background 0.18s ease;
  }

  .autoplay-unlock-badge:hover {
    background: rgba(30, 215, 96, 0.28);
  }

  .mobile-room-source-strip {
    display: none;
  }

  .mini-source-switcher {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 2px;
    border-radius: 999px;
    background: rgba(0, 0, 0, 0.45);
    border: 1px solid rgba(255, 255, 255, 0.16);
    -webkit-app-region: no-drag;
  }

  .mini-source-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    border: none;
    border-radius: 999px;
    background: transparent;
    color: rgba(255, 255, 255, 0.72);
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
    -webkit-app-region: no-drag;
  }

  .mini-source-pill.active {
    background: rgba(29, 185, 84, 0.35);
    color: #fff;
  }

  .icon-btn.active {
    color: var(--accent);
  }

  .icon-btn.active:hover {
    color: #2bf07a;
  }

  .favorite-active {
    color: #ff4757;
  }
  .favorite-active:hover {
    color: #ff6b81;
  }

  .device-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 1px 7px;
    border: none;
    border-radius: 4px;
    font-size: 10px;
    font-weight: 600;
    color: #6ba8ff;
    background: rgba(107, 168, 255, 0.16);
    cursor: pointer;
    vertical-align: middle;
    /* A long device name must not starve the title beside it. */
    flex-shrink: 0;
    max-width: 45%;
    overflow: hidden;
  }
  .device-badge:hover { background: rgba(107, 168, 255, 0.28); }


  .scrubber {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    max-width: 520px;
  }

  .scrubber input,
  .extra-controls input {
    flex: 1;
    accent-color: var(--accent);
    cursor: pointer;
  }

  .time {
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    color: var(--text-secondary);
    min-width: 36px;
    text-align: center;
  }

  .scrubber.buffering input {
    animation: pulse-buffering 1.2s infinite ease-in-out;
    pointer-events: none;
    opacity: 0.6;
  }

  @keyframes pulse-buffering {
    0% {
      opacity: 0.3;
    }
    50% {
      opacity: 0.9;
    }
    100% {
      opacity: 0.3;
    }
  }

  .buffering-pct {
    color: var(--accent);
    font-variant-numeric: tabular-nums;
    font-size: 0.75rem;
  }

  .buffering-dots {
    display: inline-block;
    animation: pulse-buffering 1s infinite alternate;
    letter-spacing: 2px;
  }

  .extra-controls {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: flex-end;
    justify-self: end;
    min-inline-size: 0;
    max-inline-size: 100%;
    gap: 6px;
  }

  .extra-controls .volume-slider {
    width: 92px;
    max-width: 92px;
    flex: 0 0 92px;
  }

  .volume-value {
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--text-secondary);
    min-width: 34px;
    text-align: right;
  }

  /* Fixed-position portal so the panel is reachable regardless of which
     trigger (desktop button or mobile "More" menu) opened it, and
     independent of any hidden ancestor at narrow widths. */
  .sleep-timer-backdrop {
    position: fixed;
    inset: 0;
    z-index: 999;
    background: transparent;
  }

  .sleep-timer-portal {
    position: fixed;
    z-index: 1000;
  }

  .sleep-timer-menu {
    width: 172px;
    border-radius: 12px;
    background: var(--surface-menu, rgba(20, 22, 28, 0.96));
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    border: 1px solid var(--glass-border-strong);
    padding: 6px;
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.52);
    transform-origin: bottom center;
    animation: sleepMenuPop 0.14s ease-out;
  }

  @keyframes sleepMenuPop {
    from {
      opacity: 0;
      transform: translateY(6px) scale(0.96);
    }
    to {
      opacity: 1;
      transform: translateY(0) scale(1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .sleep-timer-menu {
      animation: none;
    }
  }

  .timer-title {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    padding: 6px 10px 8px;
    border-bottom: 1px solid var(--glass-border);
    margin-bottom: 4px;
  }

  .timer-remaining-pill {
    padding: 1px 6px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 700;
    text-transform: none;
    letter-spacing: 0;
    font-variant-numeric: tabular-nums;
    color: var(--accent);
    background: rgba(30, 215, 96, 0.16);
  }

  .timer-option {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    padding: 8px 10px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--text-h);
    font-size: 13px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition:
      background 0.15s ease,
      color 0.15s ease;
  }

  .timer-option:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .timer-option.active {
    color: var(--accent);
    background: rgba(30, 215, 96, 0.12);
  }

  .timer-option.active:hover {
    background: rgba(30, 215, 96, 0.18);
  }

  /* --- New Square Mini Player Styles --- */
  .mini-player-container {
    position: fixed;
    inset: 0;
    inline-size: 100%;
    block-size: 100%;
    background-size: cover;
    background-position: center;
    background-color: var(--glass-raised); /* Fallback */
    overflow: hidden;
    border-radius: 12px;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    z-index: 9999;
    /* -webkit-app-region: drag; removed to let data-tauri-drag-region handle it */
  }

  .cover-overlay {
    position: absolute;
    inset: 0;
    background: linear-gradient(
      to bottom,
      rgba(0, 0, 0, 0.1) 0%,
      rgba(0, 0, 0, 0.5) 50%,
      rgba(0, 0, 0, 0.9) 100%
    );
    pointer-events: none;
    z-index: 2;
  }

  .placeholder-icon {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 2;
  }

  .mini-player-content {
    position: absolute;
    inset: 0;
    z-index: 10;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    padding: 16px;
    background: rgba(0, 0, 0, 0.4);
    backdrop-filter: blur(12px);
    -webkit-backdrop-filter: blur(12px);
    opacity: 0;
    pointer-events: none;
    transition: opacity 0.3s ease;
  }

  .mini-player-container:hover .mini-player-content,
  .mini-player-container:focus-within .mini-player-content {
    opacity: 1;
    pointer-events: auto;
  }

  .top-bar {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 8px;
    -webkit-app-region: no-drag;
  }

  .top-bar.has-switcher {
    justify-content: space-between;
  }

  .bottom-section {
    display: flex;
    flex-direction: column;
    gap: 16px;
    -webkit-app-region: no-drag;
  }

  .track-info-mini {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: center;
  }

  .track-title-mini {
    color: #fff;
    font-weight: 700;
    font-size: 16px;
    letter-spacing: -0.01em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 2px 4px rgba(0, 0, 0, 0.5);
  }

  .track-artist-mini {
    color: rgba(255, 255, 255, 0.7);
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 1px 2px rgba(0, 0, 0, 0.5);
  }

  .controls-mini {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 20px;
  }

  .icon-btn-mini {
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.8);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 8px;
    border-radius: 50%;
    transition: all 0.2s ease;
    -webkit-app-region: no-drag;
  }

  .icon-btn-mini:hover {
    color: #fff;
    background: rgba(255, 255, 255, 0.1);
  }

  .play-btn-mini {
    background: #fff;
    color: #000;
    border: none;
    border-radius: 50%;
    width: 56px;
    height: 56px;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition:
      transform 0.2s ease,
      box-shadow 0.2s ease;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.3);
    -webkit-app-region: no-drag;
  }

  .play-btn-mini:hover:not(:disabled) {
    transform: scale(1.05);
  }

  .play-btn-mini:disabled {
    background: rgba(255, 255, 255, 0.2);
    color: rgba(255, 255, 255, 0.5);
    box-shadow: none;
    cursor: not-allowed;
  }

  .scrubber-mini {
    width: 100%;
    padding: 0 8px;
  }

  .scrubber-mini input {
    width: 100%;
    accent-color: #fff;
    height: 4px;
    background: rgba(255, 255, 255, 0.2);
    border-radius: 2px;
    cursor: pointer;
    -webkit-app-region: no-drag;
  }
  /* ─── Download Pill ─── */
  .dl-pill {
    display: flex;
    align-items: center;
    gap: 6px;
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.15);
    border: 1px solid rgba(var(--accent-rgb, 29, 185, 84), 0.3);
    border-radius: 20px;
    padding: 4px 12px 4px 8px;
    margin-right: 8px;
    color: var(--accent);
    font-size: 0.78rem;
    font-weight: 600;
    white-space: nowrap;
    animation: pillPulse 2s ease-in-out infinite;
    position: relative;
    overflow: hidden;
    min-width: 80px;
  }
  .dl-pill.dl-done {
    animation: none;
    border-color: var(--accent);
  }
  .dl-pill.dl-error {
    animation: none;
    background: rgba(239, 68, 68, 0.15);
    border-color: rgba(239, 68, 68, 0.3);
    color: #ef4444;
  }
  .dl-pill-pct {
    font-variant-numeric: tabular-nums;
  }
  .dl-pill-bar {
    position: absolute;
    bottom: 0;
    left: 0;
    right: 0;
    height: 2px;
    background: rgba(255, 255, 255, 0.08);
  }
  .dl-pill-fill {
    height: 100%;
    background: var(--accent);
    transition: width 0.4s ease;
    border-radius: 0 0 2px 2px;
  }
  .dl-pill.dl-error .dl-pill-fill {
    background: #ef4444;
  }
  @keyframes pillPulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.7;
    }
  }

  .more-menu-wrapper {
    display: none; /* Hidden on large screens */
  }

  .btn-more {
    display: flex;
  }

  .more-menu {
    position: absolute;
    bottom: calc(100% + 12px);
    right: 0;
    min-width: 176px;
    border-radius: 10px;
    padding: 6px;
    background: rgba(20, 22, 28, 0.96);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    display: flex;
    flex-direction: column;
    gap: 2px;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.5);
    z-index: 100;
  }

  .more-menu-item {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 10px 12px;
    background: transparent;
    border: none;
    color: var(--text-h);
    font-size: 13px;
    font-weight: 500;
    border-radius: 6px;
    cursor: pointer;
    transition:
      background 0.2s ease,
      color 0.2s ease;
    text-align: left;
  }

  .more-menu-item:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .error-toast,
  .upgrade-toast {
    position: absolute;
    top: auto;
    bottom: calc(100% + 16px);
    left: 50%;
    transform: translateX(-50%);
    background: rgba(239, 68, 68, 0.92);
    color: white;
    padding: 8px 16px;
    border-radius: 8px;
    font-size: 13px;
    font-weight: 600;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.4);
    z-index: 1000;
    display: flex;
    align-items: center;
    white-space: nowrap;
    max-width: 600px;
    overflow: hidden;
    text-overflow: ellipsis;
    pointer-events: none;
    animation: toastPopFade 6s cubic-bezier(0.175, 0.885, 0.32, 1.275) forwards;
  }

  .upgrade-toast {
    border-radius: 20px;
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.92);
    animation: toastPopFade 5s cubic-bezier(0.175, 0.885, 0.32, 1.275) forwards;
  }

  @keyframes toastPopFade {
    0% {
      opacity: 0;
      transform: translate(-50%, 10px) scale(0.95);
    }
    8% {
      opacity: 1;
      transform: translate(-50%, 0) scale(1);
    }
    82% {
      opacity: 1;
      transform: translate(-50%, 0) scale(1);
    }
    100% {
      opacity: 0;
      transform: translate(-50%, -8px) scale(0.95);
    }
  }

  /* --- Responsive Layout --- */
  @media (max-width: 1560px) {
    .player-bar.in-room .btn-sleep,
    .player-bar.in-room .btn-miniplayer,
    .player-bar.in-room .volume-value {
      display: none !important;
    }

    .player-bar.in-room .extra-controls .volume-slider {
      width: 64px;
      max-width: 64px;
      flex: 0 0 64px;
    }

    .player-bar.in-room .more-menu-wrapper {
      display: block !important;
    }

    .player-bar {
      padding: 12px 20px;
      gap: 12px;
    }
  }

  @media (max-width: 1380px) {
    .player-bar.in-room .volume-slider {
      display: none !important;
    }
  }

  @media (max-width: 1180px) {
    .btn-sleep,
    .btn-queue,
    .btn-miniplayer {
      display: none !important;
    }

    .volume-slider,
    .volume-value {
      display: none !important;
    }

    .more-menu-wrapper {
      display: block !important;
    }

    .player-bar {
      padding: 12px 16px;
      gap: 12px;
    }
  }

  @media (max-width: 960px) {
    .dl-pill,
    .player-bar.in-room .btn-mute-desktop {
      display: none !important;
    }

    .player-bar {
      padding: 10px 14px;
      gap: 10px;
    }

    .now-playing {
      gap: 10px;
    }

    .cover {
      width: 46px;
      height: 46px;
    }

    .buttons {
      gap: 10px;
    }

    .player-bar.in-room .source-pill {
      padding: 3px 7px;
      font-size: 11px;
    }

    .extra-controls {
      gap: 4px;
    }

    .extra-controls .icon-btn {
      width: 34px;
      height: 34px;
    }
  }

  @media (max-width: 768px) {
    .buttons > .hide-mobile-transport {
      display: none !important;
    }
  }

  @media (max-width: 720px) {
    .player-bar {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
      grid-template-rows: auto auto;
      height: auto;
      min-height: 84px;
      padding: 8px 14px;
      gap: 6px 10px;
      align-items: center;
    }

    .player-bar.in-room {
      grid-template-rows: auto auto auto;
    }

    .desktop-source-switcher {
      display: none !important;
    }

    .mobile-room-source-strip {
      grid-column: 1 / -1;
      grid-row: 1;
      display: flex;
      align-items: center;
      gap: 4px;
      padding-bottom: 4px;
      border-bottom: 1px solid rgba(255, 255, 255, 0.06);
      min-width: 0;
    }

    .mobile-room-source-strip .source-pill {
      padding: 3px 9px;
      font-size: 11px;
    }

    .mobile-open-room-btn {
      margin-left: auto;
      padding: 2px 8px;
      border: 1px solid rgba(29, 185, 84, 0.3);
      border-radius: 999px;
      background: rgba(29, 185, 84, 0.12);
      color: var(--accent);
      font-size: 11px;
      font-weight: 600;
      cursor: pointer;
      max-width: 42%;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .now-playing {
      grid-column: 1;
      grid-row: 1;
      justify-self: stretch;
      max-inline-size: none;
      gap: 8px;
    }

    .now-playing .cover {
      width: 40px;
      height: 40px;
      border-radius: 6px;
    }

    .now-playing .cover-placeholder :global(svg) {
      width: 18px;
      height: 18px;
    }

    .player-bar.in-room .now-playing {
      grid-row: 2;
    }

    .controls {
      display: contents;
    }

    .buttons {
      grid-column: 2;
      grid-row: 1;
      justify-self: center;
      gap: 6px;
    }

    .player-bar.in-room .buttons {
      grid-row: 2;
    }

    .buttons .icon-btn {
      width: 34px;
      height: 34px;
    }

    .buttons .play-btn {
      width: 40px;
      height: 40px;
    }

    .extra-controls {
      grid-column: 3;
      grid-row: 1;
      justify-self: end;
      max-inline-size: none;
      gap: 2px;
    }

    .player-bar.in-room .extra-controls {
      grid-row: 2;
    }

    .extra-controls > * {
      margin: 0 !important;
    }

    .extra-controls .icon-btn {
      width: 34px;
      height: 34px;
    }

    .btn-mute-desktop,
    .dl-pill {
      display: none !important;
    }

    .scrubber {
      grid-column: 1 / -1;
      grid-row: 2;
      max-width: none;
      width: 100%;
      gap: 8px;
    }

    .player-bar.in-room .scrubber {
      grid-row: 3;
    }

    .scrubber .time {
      font-size: 10px;
      min-width: 28px;
    }
  }

  /* Compact portrait phones (<= 520px): switch to 2-side mobile mini-bar so song titles retain readable width */
  @media (max-width: 520px) {
    .player-bar {
      grid-template-columns: minmax(0, 1fr) auto auto;
      min-height: 82px;
      padding: 8px 12px;
      gap: 4px 8px;
    }

    .now-playing .cover {
      display: none !important;
    }

    /* Row 1 .mobile-room-source-strip already displays the active room pill */
    .player-bar.in-room .now-playing .room-badge {
      display: none !important;
    }

    .buttons {
      gap: 4px;
    }

    .buttons .icon-btn {
      width: 32px;
      height: 32px;
    }

    .buttons .play-btn {
      width: 38px;
      height: 38px;
    }
  }

  /* Minimum smartphone viewport floor (<= 420px, down to 320px): fold inline Heart into More menu so track titles stay readable */
  @media (max-width: 420px) {
    .player-bar {
      padding: 6px 10px;
      gap: 4px 6px;
    }

    .now-playing .btn-fav-inline {
      display: none !important;
    }

    .extra-controls .icon-btn {
      width: 32px;
      height: 32px;
    }
  }
</style>
