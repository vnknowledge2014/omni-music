<script lang="ts">
  import { onMount } from 'svelte'
  import { portalToBody } from '../actions/portal'
  import {
    Radio,
    Plus,
    Search,
    Lock,
    Users,
    Crown,
    ArrowRight,
    X,
    RefreshCw,
    AlertTriangle,
    KeyRound,
    Pin,
    Bookmark,
    Trash2,
    Play,
    Volume2,
    Flag,
    ShieldAlert,
  } from '@lucide/svelte'
  import {
    subscribe,
    isTauri,
    peekPendingRoomId,
    consumePendingRoomId,
    parseRoomIdFromInput,
  } from '../backend'
  import { roomSync, type RoomMeta, type RoomRequestPolicy } from '../roomSync.svelte'
  import { resolveCoverUrl } from '../audio.svelte'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { isGuestMode } from '../deviceSync'
  import { authState } from '../authState.svelte'
  import { i18n } from '../i18n/index.svelte'
  import { toasts } from '../toastState.svelte'
  import OmniSelect from './OmniSelect.svelte'

  const requestPolicyOptions = $derived<Array<{ value: RoomRequestPolicy; label: string }>>([
    { value: 'approval', label: i18n.t('rooms.request_policy_approval') },
    { value: 'auto', label: i18n.t('rooms.request_policy_auto') },
    { value: 'off', label: i18n.t('rooms.request_policy_off') },
  ])

  interface Props {
    onJoinRoom?: (roomId: string) => void
    inviteConnecting?: boolean
    inviteError?: string
    onRetryInvite?: () => void
  }

  const { onJoinRoom, inviteConnecting = false, inviteError = '', onRetryInvite }: Props = $props()

  let rooms = $state<RoomMeta[]>([])
  let loading = $state(true)
  let error = $state('')
  const covers = createBrokenImageTracker()

  // Filters
  let searchQuery = $state('')
  let modeFilter = $state<'all' | 'sync' | 'jukebox'>('all')
  let visibilityFilter = $state<'all' | 'public' | 'private'>('all')

  const modeFilterOptions = $derived<Array<{ value: 'all' | 'sync' | 'jukebox'; label: string }>>([
    { value: 'all', label: i18n.t('rooms.filter_all_modes') },
    { value: 'sync', label: i18n.t('rooms.sync_mode') },
    { value: 'jukebox', label: i18n.t('rooms.jukebox_mode') },
  ])

  const visibilityFilterOptions = $derived<Array<{ value: 'all' | 'public' | 'private'; label: string }>>([
    { value: 'all', label: i18n.t('rooms.filter_all_visibility') },
    { value: 'public', label: i18n.t('rooms.public') },
    { value: 'private', label: i18n.t('rooms.private') },
  ])

  const hasActiveFilters = $derived(
    Boolean(searchQuery.trim()) || modeFilter !== 'all' || visibilityFilter !== 'all'
  )

  function resetFilters() {
    searchQuery = ''
    modeFilter = 'all'
    visibilityFilter = 'all'
  }

  // Create Modal
  let showCreateModal = $state(false)
  let createName = $state('')
  let createDesc = $state('')
  let createVisibility = $state<'public' | 'private'>('public')
  let createPassword = $state('')
  let createPlaybackMode = $state<'sync' | 'jukebox'>('sync')
  let createMaxMembers = $state(0)
  let createCoverUrl = $state('')
  let createRequestPolicy = $state<RoomRequestPolicy>('approval')
  let createIsPinned = $state(false)
  let createSyncVolume = $state(false)
  let createAutoPlayQueue = $state(false)
  let createSubmitting = $state(false)
  let createError = $state('')

  // Join Password Modal
  let joiningRoom = $state<RoomMeta | null>(null)
  let joinPassword = $state('')
  let joinSubmitting = $state(false)
  let joinError = $state('')

  const isAdmin = $derived(isTauri() || (authState.loaded && authState.canWrite && !isGuestMode()))

  async function loadRooms() {
    loading = true
    error = ''
    covers.reset()
    try {
      const result = await roomSync.listRooms()
      rooms = result || []
      const pendingId = peekPendingRoomId()
      if (pendingId && !roomSync.isInRoom) {
        const target = rooms.find((r) => r.id === pendingId)
        if (target && target.visibility === 'private' && !isAdmin) {
          consumePendingRoomId()
          startJoin(target)
        }
      }
    } catch (err: any) {
      error = String(err?.message || err)
      console.error('Failed to load rooms:', err)
    } finally {
      loading = false
    }
  }

  const parsedLinkRoomId = $derived(parseRoomIdFromInput(searchQuery))

  const filteredRooms = $derived(
    rooms
      .filter((r) => {
        const rawQ = searchQuery.trim()
        const q = (parsedLinkRoomId || rawQ).toLowerCase()
        const matchesQuery =
          !q ||
          r.id.toLowerCase() === q ||
          r.id.toLowerCase().includes(q) ||
          r.name.toLowerCase().includes(q) ||
          (r.description && r.description.toLowerCase().includes(q)) ||
          (r.owner_name && r.owner_name.toLowerCase().includes(q))
        const matchesMode = modeFilter === 'all' || r.playback_mode === modeFilter
        const matchesVis = visibilityFilter === 'all' || r.visibility === visibilityFilter
        return matchesQuery && matchesMode && matchesVis
      })
      .sort((a, b) => {
        const aPinned = a.is_pinned ? 1 : 0
        const bPinned = b.is_pinned ? 1 : 0
        if (aPinned !== bPinned) return bPinned - aPinned
        return a.name.localeCompare(b.name)
      })
  )

  function startJoin(room: RoomMeta) {
    if (room.visibility === 'private' && !isAdmin) {
      joiningRoom = room
      joinPassword = ''
      joinError = ''
    } else {
      performJoin(room.id)
    }
  }

  async function performJoin(roomId: string, password?: string) {
    joinSubmitting = true
    joinError = ''
    try {
      await roomSync.joinRoom(roomId, password)
      joiningRoom = null
      onJoinRoom?.(roomId)
      toasts.success(i18n.t('rooms.syncing') || 'Đã vào phòng')
    } catch (err: any) {
      const msg = String(err?.message || err)
      if (msg.includes('403') || msg.toLowerCase().includes('password')) {
        joinError = i18n.t('rooms.wrong_password')
      } else if (msg.includes('429')) {
        joinError = i18n.t('rooms.rate_limit_exceeded')
      } else if (msg.toLowerCase().includes('capacity') || msg.toLowerCase().includes('full')) {
        joinError = i18n.t('rooms.room_full')
      } else {
        joinError = msg
      }
    } finally {
      joinSubmitting = false
    }
  }

  async function handleCreateRoom(e: Event) {
    e.preventDefault()
    if (!createName.trim()) return
    if (createVisibility === 'private' && !createPassword.trim()) {
      createError = i18n.t('rooms.enter_password')
      return
    }

    createSubmitting = true
    createError = ''
    try {
      const created = await roomSync.createRoom({
        name: createName.trim(),
        description: createDesc.trim() || undefined,
        visibility: createVisibility,
        password: createVisibility === 'private' ? createPassword.trim() : undefined,
        playbackMode: createPlaybackMode,
        maxMembers: createMaxMembers > 0 ? createMaxMembers : 0,
        coverUrl: createCoverUrl.trim() || undefined,
        requestPolicy: createRequestPolicy,
        isPinned: isAdmin ? createIsPinned : false,
        syncVolume: createSyncVolume,
        autoPlayQueue: createAutoPlayQueue,
      })

      showCreateModal = false
      createName = ''
      createDesc = ''
      createVisibility = 'public'
      createPassword = ''
      createPlaybackMode = 'sync'
      createMaxMembers = 0
      createCoverUrl = ''
      createRequestPolicy = 'approval'
      createIsPinned = false
      createSyncVolume = false
      createAutoPlayQueue = false

      toasts.success(i18n.t('rooms.room_created'))
      // Hydrate newly created room directly (room_create already registered us as owner)
      if (created?.meta?.id) {
        await roomSync.enterCreatedRoom(created)
        onJoinRoom?.(created.meta.id)
      } else {
        await loadRooms()
      }
    } catch (err: any) {
      createError = String(err?.message || err)
    } finally {
      createSubmitting = false
    }
  }

  onMount(() => {
    let mounted = true
    let reloadTimer: ReturnType<typeof setTimeout> | null = null
    const scheduleLoadRooms = (delay = 120) => {
      if (reloadTimer) return
      reloadTimer = setTimeout(() => {
        reloadTimer = null
        if (mounted) void loadRooms()
      }, delay)
    }
    const track = <T,>(ev: string, fn: (e: { payload: T }) => void) =>
      subscribe<T>(ev, fn).then((u) => {
        if (!mounted) {
          try { u?.() } catch {}
          return undefined
        }
        return u
      })

    loadRooms()
    const unlisteners = [
      track('room-created', () => {
        loadRooms()
      }),
      track<{ room_id: string; meta: RoomMeta }>('room-meta-changed', (e) => {
        if (e.payload?.room_id && e.payload?.meta) {
          rooms = rooms.map((r) => (r.id === e.payload.room_id ? { ...r, ...e.payload.meta } : r))
        }
      }),
      track('room-deleted', () => {
        loadRooms()
      }),
      track('room-reported', () => {
        loadRooms()
      }),
      track('room-reports-changed', () => {
        loadRooms()
      }),
      track('room-member-joined', () => {
        scheduleLoadRooms(120)
      }),
      track('room-member-left', () => {
        scheduleLoadRooms(120)
      }),
      track('room-owner-changed', () => {
        scheduleLoadRooms(120)
      }),
      track('sse-resync', () => {
        if (!roomSync.isInRoom && !loading) {
          scheduleLoadRooms(120)
        }
      }),
    ]
    return () => {
      mounted = false
      if (reloadTimer) {
        clearTimeout(reloadTimer)
        reloadTimer = null
      }
      for (const p of unlisteners) {
        p.then((u) => u?.()).catch(() => {})
      }
    }
  })
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      if (joiningRoom) joiningRoom = null
      else if (showCreateModal) showCreateModal = false
    }
  }}
/>

<div class="rooms-view">
  <!-- Lobby Header -->
  <header class="header">
    <div class="title-col">
      <h1>{i18n.t('rooms.title')}</h1>
      <p class="subtitle">{i18n.t('rooms.subtitle')}</p>
    </div>
    <div class="actions">
      <button
        type="button"
        class="icon-btn hover-lift press"
        onclick={loadRooms}
        title={i18n.t('common.retry') || 'Làm mới'}
        aria-label={i18n.t('common.retry')}
      >
        <RefreshCw size={18} aria-hidden="true" />
      </button>
      <button type="button" class="btn-primary hover-lift press" onclick={() => (showCreateModal = true)}>
        <Plus size={18} aria-hidden="true" />
        {i18n.t('rooms.create')}
      </button>
    </div>
  </header>

  <!-- Filter & Search Toolbar -->
  <div class="toolbar filter-bar" data-testid="rooms-filter-toolbar">
    <div class="search-box">
      <Search size={16} class="search-icon" aria-hidden="true" />
      <label class="visually-hidden" for="rooms-search-input">{i18n.t('rooms.search_placeholder')}</label>
      <input
        id="rooms-search-input"
        type="text"
        autocorrect="off"
        autocapitalize="off"
        spellcheck="false"
        placeholder={i18n.t('rooms.search_placeholder')}
        bind:value={searchQuery}
        onkeydown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault()
            if (e.isComposing || e.keyCode === 229) return
            if (filteredRooms.length === 1) {
              startJoin(filteredRooms[0])
            }
          }
        }}
      />
      {#if searchQuery}
        <button
          type="button"
          class="clear-search"
          aria-label={i18n.t('common.clear')}
          onclick={() => (searchQuery = '')}
        >
          <X size={15} aria-hidden="true" />
        </button>
      {/if}
    </div>

    <div class="filter-controls">
      <OmniSelect
        size="sm"
        minMenuWidth={148}
        active={modeFilter !== 'all'}
        bind:value={modeFilter}
        options={modeFilterOptions}
        ariaLabel={i18n.t('rooms.playback_mode')}
        testId="rooms-mode-filter"
      />
      <OmniSelect
        size="sm"
        minMenuWidth={152}
        active={visibilityFilter !== 'all'}
        bind:value={visibilityFilter}
        options={visibilityFilterOptions}
        ariaLabel={i18n.t('rooms.visibility_label')}
        testId="rooms-visibility-filter"
      />
      {#if modeFilter !== 'all' || visibilityFilter !== 'all'}
        <button
          type="button"
          class="reset-filters-btn press"
          title={i18n.t('rooms.reset_filters')}
          aria-label={i18n.t('rooms.reset_filters')}
          data-testid="rooms-reset-filters"
          onclick={resetFilters}
        >
          <X size={15} aria-hidden="true" />
        </button>
      {/if}
    </div>
  </div>

  <!-- Saved Presets Section ("Phòng đã lưu của bạn") -->
  {#if roomSync.savedPresets.length > 0}
    <div class="saved-presets-section glass-card">
      <div class="presets-header">
        <div class="presets-title-wrap">
          <Bookmark size={18} class="accent-icon" />
          <h3>{i18n.t('rooms.saved_presets_title')}</h3>
          <span class="preset-count">({roomSync.savedPresets.length})</span>
        </div>
      </div>
      <div class="presets-grid">
        {#each roomSync.savedPresets as preset (preset.id)}
          <div class="preset-card glass">
            <div class="preset-info">
              <div class="preset-name">{preset.name}</div>
              <div class="preset-badges">
                <span class="badge mode-badge {preset.playback_mode}">
                  {preset.playback_mode === 'sync' ? i18n.t('rooms.sync_mode') : i18n.t('rooms.jukebox_mode')}
                </span>
                {#if preset.repeat_mode}
                  <span class="badge repeat-badge">{preset.repeat_mode}</span>
                {/if}
              </div>
            </div>
            <div class="preset-actions">
              <button
                class="btn-primary btn-sm press"
                onclick={async () => {
                  try {
                    const res = await roomSync.reopenSavedPreset(preset)
                    if (res?.meta?.id) {
                      onJoinRoom?.(res.meta.id)
                      toasts.success(i18n.t('rooms.reopened_preset_success') || 'Đã mở lại phòng')
                    }
                  } catch (err: any) {
                    toasts.error(String(err?.message || err))
                  }
                }}
              >
                <Play size={13} aria-hidden="true" />
                {i18n.t('rooms.reopen_preset')}
              </button>
              <button
                type="button"
                class="btn-icon-danger press"
                title={i18n.t('rooms.delete_preset')}
                aria-label={i18n.t('rooms.delete_preset')}
                onclick={() => {
                  roomSync.deleteSavedPreset(preset.id)
                  toasts.info(i18n.t('rooms.preset_deleted') || 'Đã xóa preset')
                }}
              >
                <Trash2 size={15} aria-hidden="true" />
              </button>
            </div>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  <!-- Content Section -->
  {#if inviteError}
    <div class="error-banner fade-in" role="alert">
      <AlertTriangle size={20} />
      <span>{inviteError}</span>
      {#if onRetryInvite}
        <button
          type="button"
          class="btn-secondary"
          onclick={() => {
            onRetryInvite()
            void loadRooms()
          }}
        >
          {i18n.t('common.retry') || 'Thử lại'}
        </button>
      {/if}
    </div>
  {/if}

  {#if inviteConnecting || (loading && rooms.length === 0)}
    <div class="loading fade-in">{i18n.t('rooms.connecting') || 'Đang tải...'}</div>
  {:else if error}
    {#if !inviteError}
      <div class="error-banner fade-in">
        <AlertTriangle size={20} />
        <span>{error}</span>
        <button
          type="button"
          class="btn-secondary"
          onclick={() => {
            onRetryInvite?.()
            void loadRooms()
          }}
        >
          {i18n.t('common.retry') || 'Thử lại'}
        </button>
      </div>
    {/if}
  {:else if filteredRooms.length === 0}
    <div class="empty-state fade-in">
      <Radio size={56} />
      <h2>{i18n.t('rooms.no_rooms')}</h2>
      {#if hasActiveFilters && rooms.length > 0}
        <button type="button" class="btn-secondary hover-lift press" onclick={resetFilters}>
          <X size={16} aria-hidden="true" />
          {i18n.t('rooms.reset_filters')}
        </button>
      {:else}
        <p>{i18n.t('rooms.create_first_room')}</p>
        {#if !searchQuery}
          <button type="button" class="btn-primary hover-lift press" onclick={() => (showCreateModal = true)}>
            <Plus size={18} aria-hidden="true" />
            {i18n.t('rooms.create')}
          </button>
        {/if}
      {/if}
    </div>
  {:else}
    <div class="rooms-grid">
      {#each filteredRooms as room (room.id)}
        <div class="room-card glass-card hover-lift" role="article">
          <!-- Cover & Badges -->
          <div class="card-cover">
            {#if covers.usable(resolveCoverUrl(room.cover_url))}
              <img
                src={covers.usable(resolveCoverUrl(room.cover_url))}
                alt=""
                loading="lazy"
                decoding="async"
                onerror={covers.handleError}
              />
            {:else}
              <div class="cover-placeholder">
                <Radio size={40} aria-hidden="true" />
              </div>
            {/if}

            <div class="badges-top">
              <div class="badges-left">
                {#if room.is_pinned}
                  <span class="badge pinned-badge">
                    <Pin size={11} aria-hidden="true" />
                    {i18n.t('rooms.pinned_badge')}
                  </span>
                {/if}
                {#if isAdmin && (room.report_count ?? 0) > 0}
                  <span class="badge report-badge" data-testid="room-card-report-badge">
                    <Flag size={11} aria-hidden="true" />
                    {i18n.t('rooms.reports_badge', { count: room.report_count ?? 0 })}
                  </span>
                {/if}
                <span class="badge mode-badge {room.playback_mode}">
                  {room.playback_mode === 'sync' ? i18n.t('rooms.sync_mode') : i18n.t('rooms.jukebox_mode')}
                </span>
              </div>
              {#if room.visibility === 'private'}
                <span class="badge vis-badge private">
                  <Lock size={12} aria-hidden="true" />
                  {i18n.t('rooms.private')}
                </span>
              {:else}
                <span class="badge vis-badge public">
                  {i18n.t('rooms.public')}
                </span>
              {/if}
            </div>
          </div>

          <!-- Card Body -->
          <div class="card-body">
            <h3 class="room-name" title={room.name}>{room.name}</h3>
            {#if room.description}
              <p class="room-desc">{room.description}</p>
            {/if}

            <div class="meta-row">
              <span class="meta-item owner">
                <Crown size={14} aria-hidden="true" />
                {room.owner_name}
              </span>
              <span class="meta-item members">
                <Users size={14} aria-hidden="true" />
                {#if room.member_count !== undefined}
                  {room.max_members > 0
                    ? `${room.member_count}/${room.max_members}`
                    : i18n.t('rooms.member_count', { count: room.member_count })}
                {:else}
                  {room.max_members > 0 ? i18n.t('rooms.max_members_badge', { count: room.max_members }) : i18n.t('rooms.unlimited')}
                {/if}
              </span>
            </div>
          </div>

          <!-- Card Footer -->
          <div class="card-footer">
            <button
              type="button"
              class="btn-primary join-btn press"
              onclick={() => startJoin(room)}
            >
              {#if room.visibility === 'private'}
                {#if isAdmin}
                  <ShieldAlert size={16} aria-hidden="true" />
                {:else}
                  <Lock size={16} aria-hidden="true" />
                {/if}
              {/if}
              {room.visibility === 'private' && isAdmin ? i18n.t('rooms.admin_bypass_join') : i18n.t('rooms.join')}
              <ArrowRight size={16} aria-hidden="true" />
            </button>
          </div>
        </div>
      {/each}
    </div>
  {/if}

  <!-- Modal: Create Room -->
  {#if showCreateModal}
    <div
      use:portalToBody
      class="modal-backdrop fade-in"
      role="dialog"
      aria-modal="true"
      aria-labelledby="create-room-modal-title"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) showCreateModal = false }}
      onkeydown={(e) => { if (e.key === 'Escape') showCreateModal = false }}
    >
      <div class="modal-content pop-in">
        <div class="modal-head">
          <h2 id="create-room-modal-title">{i18n.t('rooms.create_room_title')}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label={i18n.t('common.close')}
            onclick={() => (showCreateModal = false)}
          >
            <X size={20} aria-hidden="true" />
          </button>
        </div>

        {#if createError}
          <div class="error-banner">
            <AlertTriangle size={18} />
            <span>{createError}</span>
          </div>
        {/if}

        <form onsubmit={handleCreateRoom}>
          <div class="form-group">
            <label for="room-name">{i18n.t('rooms.room_name')} *</label>
            <input
              id="room-name"
              type="text"
              bind:value={createName}
              placeholder={i18n.t('rooms.room_name_placeholder')}
              required
            />
          </div>

          <div class="form-group">
            <label for="room-desc">{i18n.t('rooms.room_desc')}</label>
            <textarea
              id="room-desc"
              bind:value={createDesc}
              placeholder={i18n.t('rooms.room_desc_placeholder')}
              rows={2}
            ></textarea>
          </div>

          <div class="form-row">
            <div class="form-group">
              <span class="form-label">{i18n.t('rooms.public')} / {i18n.t('rooms.private')}</span>
              <div class="segmented-control">
                <button
                  type="button"
                  class:active={createVisibility === 'public'}
                  onclick={() => (createVisibility = 'public')}
                >
                  {i18n.t('rooms.public')}
                </button>
                <button
                  type="button"
                  class:active={createVisibility === 'private'}
                  onclick={() => (createVisibility = 'private')}
                >
                  <Lock size={14} />
                  {i18n.t('rooms.private')}
                </button>
              </div>
            </div>

            <div class="form-group">
              <span class="form-label">{i18n.t('rooms.playback_mode')}</span>
              <div class="segmented-control">
                <button
                  type="button"
                  class:active={createPlaybackMode === 'sync'}
                  onclick={() => (createPlaybackMode = 'sync')}
                >
                  {i18n.t('rooms.sync_mode')}
                </button>
                <button
                  type="button"
                  class:active={createPlaybackMode === 'jukebox'}
                  onclick={() => (createPlaybackMode = 'jukebox')}
                >
                  {i18n.t('rooms.jukebox_mode')}
                </button>
              </div>
            </div>
          </div>

          {#if createVisibility === 'private'}
            <div class="form-group fade-in">
              <label for="room-pwd">{i18n.t('rooms.password')} *</label>
              <input
                id="room-pwd"
                type="password"
                bind:value={createPassword}
                placeholder={i18n.t('rooms.password_placeholder')}
                required
              />
            </div>
          {/if}

          <div class="form-row">
            <div class="form-group">
              <label for="room-max">{i18n.t('rooms.max_members')}</label>
              <input
                id="room-max"
                type="number"
                min="0"
                max="100"
                bind:value={createMaxMembers}
                placeholder={i18n.t('rooms.max_members_desc')}
              />
            </div>

            <div class="form-group">
              <label for="room-cover">{i18n.t('rooms.cover_url')}</label>
              <input
                id="room-cover"
                type="text"
                bind:value={createCoverUrl}
                placeholder="https://..."
              />
            </div>
          </div>

          <div class="form-row">
            <div class="form-group">
              <label for="create-policy">{i18n.t('rooms.request_policy')}</label>
              <OmniSelect
                id="create-policy"
                fullWidth
                bind:value={createRequestPolicy}
                options={requestPolicyOptions}
                ariaLabel={i18n.t('rooms.request_policy')}
                testId="create-room-policy-select"
              />
            </div>

            <div class="form-group options-group">
              <span class="form-label">{i18n.t('rooms.options')}</span>
              <div class="checkbox-row">
                {#if isAdmin}
                  <label class="checkbox-label" title={i18n.t('rooms.pin_room_desc')}>
                    <span class="toggle-switch">
                      <input type="checkbox" role="switch" bind:checked={createIsPinned} />
                      <span class="toggle-slider"></span>
                    </span>
                    <span><Pin size={14} aria-hidden="true" /> {i18n.t('rooms.pin_room')}</span>
                  </label>
                {/if}
                <label class="checkbox-label" title={i18n.t('rooms.sync_volume_desc')}>
                  <span class="toggle-switch">
                    <input type="checkbox" role="switch" bind:checked={createSyncVolume} />
                    <span class="toggle-slider"></span>
                  </span>
                  <span><Volume2 size={14} aria-hidden="true" /> {i18n.t('rooms.sync_volume')}</span>
                </label>
                <label class="checkbox-label" title={i18n.t('rooms.auto_play_queue_desc')}>
                  <span class="toggle-switch">
                    <input type="checkbox" role="switch" data-testid="create-room-autoplay-queue-toggle" bind:checked={createAutoPlayQueue} />
                    <span class="toggle-slider"></span>
                  </span>
                  <span><Play size={14} aria-hidden="true" /> {i18n.t('rooms.auto_play_queue')}</span>
                </label>
              </div>
            </div>
          </div>

          <div class="modal-actions">
            <button
              type="button"
              class="btn-secondary press"
              onclick={() => (showCreateModal = false)}
            >
              {i18n.t('rooms.cancel')}
            </button>
            <button
              type="submit"
              class="btn-primary press"
              disabled={createSubmitting || !createName.trim()}
            >
              {createSubmitting ? i18n.t('rooms.connecting') : i18n.t('rooms.create')}
            </button>
          </div>
        </form>
      </div>
    </div>
  {/if}

  <!-- Modal: Password Prompt for Private Room -->
  {#if joiningRoom}
    <div
      use:portalToBody
      class="modal-backdrop fade-in"
      role="dialog"
      aria-modal="true"
      aria-labelledby="join-room-modal-title"
      tabindex="-1"
      onclick={(e) => { if (e.target === e.currentTarget) joiningRoom = null }}
      onkeydown={(e) => { if (e.key === 'Escape') joiningRoom = null }}
    >
      <div class="modal-content pop-in pwd-modal">
        <div class="modal-head">
          <div class="lock-icon-wrap">
            <KeyRound size={24} aria-hidden="true" />
          </div>
          <h2 id="join-room-modal-title">{joiningRoom.name}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label={i18n.t('common.close')}
            onclick={() => (joiningRoom = null)}
          >
            <X size={20} aria-hidden="true" />
          </button>
        </div>

        <p class="pwd-desc">{i18n.t('rooms.enter_password')}</p>

        {#if joinError}
          <div class="error-banner">
            <AlertTriangle size={18} />
            <span>{joinError}</span>
          </div>
        {/if}

        <form onsubmit={(e) => { e.preventDefault(); performJoin(joiningRoom!.id, joinPassword); }}>
          <div class="form-group">
            <input
              type="password"
              bind:value={joinPassword}
              placeholder={i18n.t('rooms.password')}
              required
            />
          </div>

          <div class="modal-actions">
            <button type="button" class="btn-secondary press" onclick={() => (joiningRoom = null)}>
              {i18n.t('rooms.cancel')}
            </button>
            <button type="submit" class="btn-primary press" disabled={joinSubmitting || !joinPassword.trim()}>
              {joinSubmitting ? i18n.t('rooms.connecting') : i18n.t('rooms.join')}
            </button>
          </div>
        </form>
      </div>
    </div>
  {/if}
</div>

<style>
  .rooms-view {
    container: rooms-main / inline-size;
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    overscroll-behavior: contain;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .header {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 16px;
  }

  .header h1 {
    font-size: 30px;
    font-weight: 800;
    color: var(--text-h);
    letter-spacing: -0.03em;
    line-height: 1.15;
    margin: 0;
  }

  .subtitle {
    color: var(--text-secondary);
    font-size: 13.5px;
    margin-top: 4px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  /* Toolbar */
  .toolbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0;
    background: none;
    border: none;
    flex-wrap: nowrap;
    min-width: 0;
  }

  .search-box {
    display: flex;
    align-items: center;
    gap: 8px;
    background: var(--surface-input);
    border: 1px solid var(--glass-border-strong);
    border-radius: 10px;
    padding: 0 12px;
    min-height: 36px;
    flex: 1 1 180px;
    max-width: 380px;
    min-width: 0;
    transition:
      border-color 0.18s ease,
      box-shadow 0.18s ease,
      background 0.18s ease;
  }

  .search-box :global(.search-icon) {
    flex-shrink: 0;
    color: var(--text-muted);
  }

  .search-box:focus-within {
    border-color: var(--accent);
    background: rgba(255, 255, 255, 0.07);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }

  .search-box input {
    background: transparent;
    border: none;
    outline: none;
    color: var(--text-h);
    font-size: 13.5px;
    width: 100%;
    min-width: 0;
  }

  .clear-search {
    background: var(--glass-hover);
    border: none;
    border-radius: 50%;
    color: var(--text-secondary);
    cursor: pointer;
    width: 22px;
    height: 22px;
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    transition:
      background 0.18s ease,
      color 0.18s ease;
  }

  .clear-search:hover {
    background: var(--accent-soft);
    color: var(--text-h);
  }

  .filter-controls {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 0 0 auto;
    min-width: 0;
  }

  .reset-filters-btn {
    width: 36px;
    height: 36px;
    flex-shrink: 0;
    padding: 0;
    border-radius: 10px;
    border: 1px solid var(--glass-border-strong);
    background: var(--surface-input);
    color: var(--text-secondary);
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition:
      background 0.18s ease,
      border-color 0.18s ease,
      color 0.18s ease;
  }

  .reset-filters-btn:hover {
    background: rgba(255, 255, 255, 0.08);
    border-color: rgba(255, 255, 255, 0.22);
    color: var(--text-h);
  }

  /* Grid */
  .rooms-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
    gap: 20px;
  }

  .room-card {
    display: flex;
    flex-direction: column;
    border-radius: 14px;
    overflow: hidden;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    transition: transform 0.2s ease, box-shadow 0.2s ease, background 0.2s ease;
  }

  .room-card:hover {
    background: var(--glass-hover);
    box-shadow: var(--shadow-glass);
  }

  .card-cover {
    position: relative;
    width: 100%;
    aspect-ratio: 16 / 9;
    background: linear-gradient(135deg, rgba(30, 215, 96, 0.15) 0%, rgba(20, 20, 26, 0.8) 100%);
    overflow: hidden;
  }

  .card-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .cover-placeholder {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .badges-top {
    position: absolute;
    top: 10px;
    left: 10px;
    right: 10px;
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 6px;
    pointer-events: none;
  }

  .badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    font-weight: 700;
    padding: 4px 8px;
    border-radius: 6px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    white-space: nowrap;
    flex-shrink: 0;
    backdrop-filter: blur(8px);
  }

  .mode-badge.sync {
    background: rgba(0, 150, 255, 0.25);
    color: #4da6ff;
    border: 1px solid rgba(0, 150, 255, 0.4);
  }

  .mode-badge.jukebox {
    background: rgba(180, 100, 255, 0.25);
    color: #c285ff;
    border: 1px solid rgba(180, 100, 255, 0.4);
  }

  .vis-badge.public {
    background: rgba(30, 215, 96, 0.25);
    color: #2bf07a;
    border: 1px solid rgba(30, 215, 96, 0.4);
  }

  .vis-badge.private {
    background: rgba(255, 170, 0, 0.25);
    color: #ffaa00;
    border: 1px solid rgba(255, 170, 0, 0.4);
  }

  .report-badge {
    background: rgba(255, 69, 58, 0.28);
    color: #ff6b6b;
    border: 1px solid rgba(255, 69, 58, 0.55);
  }

  .card-body {
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    flex: 1;
  }

  .room-name {
    font-size: 18px;
    font-weight: 700;
    color: var(--text-h);
    margin: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .room-desc {
    font-size: 13px;
    color: var(--text-secondary);
    margin: 0;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    line-height: 1.4;
  }

  .meta-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 12px;
    color: var(--text-muted);
    margin-top: auto;
    padding-top: 8px;
    border-top: 1px solid rgba(255, 255, 255, 0.05);
  }

  .meta-item {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .meta-item.owner {
    color: #ffd700;
  }

  .card-footer {
    padding: 12px 16px;
    border-top: 1px solid var(--glass-border);
  }

  .join-btn {
    width: 100%;
    justify-content: center;
    display: flex;
    align-items: center;
    gap: 8px;
  }

  /* Modals */
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.7);
    backdrop-filter: blur(8px);
    z-index: 9999;
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: center;
    padding: 24px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .modal-content {
    border-radius: 16px;
    padding: 28px;
    width: 100%;
    max-width: 520px;
    max-inline-size: min(520px, 100%);
    display: flex;
    flex-direction: column;
    gap: 20px;
    background: rgba(20, 22, 28, 0.96);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    max-height: min(90vh, 100%);
    max-block-size: min(90dvh, 100%);
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .modal-content.pwd-modal {
    max-width: 400px;
  }

  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .modal-head h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 700;
    color: var(--text-h);
  }

  .lock-icon-wrap {
    width: 44px;
    height: 44px;
    border-radius: 12px;
    background: rgba(255, 170, 0, 0.15);
    color: #ffaa00;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .pwd-desc {
    font-size: 14px;
    color: var(--text-secondary);
    margin: 0;
  }

  .form-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 14px;
  }

  .form-group label,
  .form-group .form-label {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-secondary);
  }

  .form-group input,
  .form-group textarea {
    background: var(--surface-input);
    border: 1px solid var(--glass-border-strong);
    border-radius: 10px;
    padding: 10px 14px;
    color: var(--text-h);
    font-family: inherit;
    font-size: 14px;
    outline: none;
    transition: border-color 0.2s ease, box-shadow 0.2s ease;
  }

  .form-group input:focus,
  .form-group textarea:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }

  .form-row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 16px;
  }

  .segmented-control {
    display: flex;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--glass-border);
    border-radius: 10px;
    padding: 3px;
    gap: 4px;
  }

  .segmented-control button {
    flex: 1;
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 600;
    padding: 8px;
    border-radius: 8px;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    transition: background 0.18s ease, color 0.18s ease, border-color 0.18s ease;
  }

  .segmented-control button.active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 12px;
    margin-top: 10px;
  }

  .error-banner {
    display: flex;
    align-items: center;
    gap: 10px;
    background: rgba(255, 85, 85, 0.14);
    border: 1px solid rgba(255, 85, 85, 0.3);
    color: var(--text-error);
    padding: 10px 14px;
    border-radius: 10px;
    font-size: 13px;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 56px 24px;
    border-radius: 16px;
    border: 1px dashed var(--glass-border-strong);
    background: rgba(255, 255, 255, 0.02);
    color: var(--text-secondary);
    text-align: center;
  }

  .empty-state h2 {
    color: var(--text-h);
    font-size: 18px;
    margin-top: 4px;
  }

  .loading {
    padding: 40px;
    text-align: center;
    color: var(--text-secondary);
  }

  /* Saved Presets Section */
  .saved-presets-section {
    padding: 16px 20px;
    border-radius: 14px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    background: rgba(255, 255, 255, 0.03);
    border: 1px solid var(--glass-border);
  }

  .presets-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .presets-title-wrap {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .presets-title-wrap h3 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
    color: var(--text-h);
  }

  .preset-count {
    font-size: 13px;
    color: var(--text-muted);
  }

  .presets-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 12px;
  }

  .preset-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 14px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.06);
    gap: 12px;
  }

  .preset-info {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .preset-name {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preset-badges {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }

  .badge.repeat-badge {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-secondary);
    font-size: 10px;
  }

  .preset-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .btn-icon-danger {
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-muted);
    width: 30px;
    height: 30px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    border-radius: 8px;
    cursor: pointer;
    transition: all 0.2s;
  }

  .btn-icon-danger:hover {
    color: #ff6b6b;
    background: rgba(255, 70, 70, 0.12);
    border-color: rgba(255, 107, 107, 0.3);
  }

  .badges-left {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }

  .badge.pinned-badge {
    background: rgba(255, 140, 0, 0.35);
    color: #ffa733;
    border: 1px solid rgba(255, 140, 0, 0.5);
    font-weight: 800;
  }

  .options-group {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .checkbox-row {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding-top: 2px;
  }

  .checkbox-label {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    font-weight: 500;
    color: var(--text-h);
    cursor: pointer;
    user-select: none;
  }

  .checkbox-label span:not(.toggle-switch):not(.toggle-slider) {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    line-height: 1.4;
  }

  @media (max-width: 720px) {
    .rooms-view {
      padding: 16px;
      gap: 14px;
    }

    .header {
      flex-wrap: wrap;
      gap: 10px;
    }

    .header h1 {
      font-size: 24px;
    }

    .rooms-grid,
    .presets-grid {
      grid-template-columns: minmax(0, 1fr);
      gap: 14px;
    }

    .form-row {
      grid-template-columns: 1fr;
      gap: 0;
    }

    .modal-backdrop {
      padding: 12px;
    }

    .modal-content {
      padding: 18px;
      gap: 14px;
    }
  }

  @media (max-width: 400px) {
    .rooms-view {
      padding: 12px;
      gap: 10px;
    }
  }

  @container rooms-main (inline-size < 760px) {
    .search-box {
      max-width: none;
      flex: 1 1 140px;
    }

    .card-cover {
      max-height: 156px;
    }
  }

  @container rooms-main (inline-size < 450px) {
    .subtitle {
      display: none;
    }

    .header {
      flex-wrap: wrap;
      gap: 6px;
    }

    .title-col {
      min-width: 0;
      flex: 1 1 auto;
    }

    .header h1 {
      font-size: clamp(18px, 5.2cqi, 21px) !important;
    }

    .actions {
      gap: 6px;
      flex-shrink: 0;
    }

    .actions .icon-btn {
      width: 34px;
      height: 34px;
    }

    .actions .btn-primary {
      padding: 6px 10px;
      min-height: 34px;
      font-size: 12.5px;
      gap: 5px;
    }

    .toolbar {
      flex-direction: column;
      align-items: stretch;
      gap: 6px;
    }

    .search-box {
      width: 100%;
      flex: 0 0 auto;
      min-height: 34px;
      padding: 0 10px;
    }

    .search-box input {
      font-size: 13px;
    }

    .filter-controls {
      display: grid;
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      gap: 6px;
      width: 100%;
      --omni-select-height: 34px;
      --omni-select-padding: 5px 10px;
      --omni-select-font-size: 12.5px;
    }

    .filter-controls:has(.reset-filters-btn) {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto;
    }

    .filter-controls :global(.omni-select) {
      display: flex;
      width: 100%;
    }

    .reset-filters-btn {
      width: 34px;
      height: 34px;
    }

    .card-cover {
      max-height: 116px;
    }
  }

  @container rooms-main (inline-size < 400px) {
    .card-cover {
      max-height: 102px;
    }

    .badges-top {
      top: 8px;
      left: 8px;
      right: 8px;
      gap: 4px;
    }

    .badge {
      font-size: 10px;
      padding: 3px 6px;
    }

    .card-body {
      padding: 12px;
      gap: 6px;
    }

    .card-footer {
      padding: 10px 12px;
    }
  }
</style>
