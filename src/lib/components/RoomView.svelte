<script lang="ts">
  import { onDestroy, onMount } from 'svelte'
  import {
    ArrowLeft,
    Crown,
    Headphones,
    Users,
    Lock,
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Volume2,
    VolumeX,
    Plus,
    PlusCircle,
    Minus,
    Trash2,
    GripVertical,
    ArrowUp,
    ArrowDown,
    LogOut,
    Share2,
    QrCode,
    Tv,
    Maximize2,
    Minimize2,
    EyeOff,
    Smartphone,
    Copy,
    Download,
    Check,
    X,
    Search,
    Music,
    Disc,
    UserX,
    User,
    Heart,
    Pin,
    Bookmark,
    Save,
    Flag,
    ShieldAlert,
    Layers,
    HardDrive,
    Cloud,
    Loader2,
    MessageSquareQuote,
    Pencil,
    AlertTriangle,
  } from '@lucide/svelte'
  import { call, isTauri, subscribe } from '../backend'
  import QRCode from 'qrcode'
  import { sanitizeQrSvg } from '../security'
  import {
    roomSync,
    type QueueEntry,
    type RoomMember,
    type RoomRequestEntry,
    type RoomRepeatMode,
    type RoomRequestPolicy,
  } from '../roomSync.svelte'
  import { deviceId, isGuestMode } from '../deviceSync'
  import { authState } from '../authState.svelte'
  import { formatDuration, resolveCoverUrl, mapRustTrack, type Track } from '../audio.svelte'
  import { createBrokenImageTracker } from '../brokenImages.svelte.ts'
  import { parseDurationSeconds } from '../trackNormalize'
  import { askHuman } from '../dialogs.svelte'
  import { i18n } from '../i18n/index.svelte'
  import OmniSelect from './OmniSelect.svelte'
  import { portalToBody } from '../actions/portal'

  const requestPolicyOptions = $derived([
    { value: 'approval', label: i18n.t('rooms.request_policy_approval') },
    { value: 'auto', label: i18n.t('rooms.request_policy_auto') },
    { value: 'off', label: i18n.t('rooms.request_policy_off') },
  ])
  import { toasts } from '../toastState.svelte'

  interface Props {
    onLeave?: () => void
  }

  const { onLeave }: Props = $props()

  onMount(() => {
    let mounted = true
    const refreshOpenPlaylists = async () => {
      if (!showAddPlaylistModal) return
      try {
        libraryPlaylists = ((await call('get_playlists')) as any[]) || []
      } catch (e) {
        console.error(e)
      }
    }
    const onFullscreenChange = () => {
      tvIsFullscreen = Boolean(
        typeof document !== 'undefined' && document.fullscreenElement === tvDialogEl,
      )
    }
    if (typeof document !== 'undefined') {
      document.addEventListener('fullscreenchange', onFullscreenChange)
    }
    const track = (ev: string, fn: () => void) =>
      subscribe(ev, fn).then((u) => {
        if (!mounted) {
          try { u?.() } catch {}
          return undefined
        }
        return u
      })
    const unlisteners = [
      track('playlists_changed', () => { void refreshOpenPlaylists() }),
      track('playlist-updated', () => { void refreshOpenPlaylists() }),
      track('system-settings-changed', () => {
        void refreshInlineQr()
        if (tvDialogEl?.open) {
          void refreshTvQr()
        }
      }),
    ]
    return () => {
      mounted = false
      if (typeof document !== 'undefined') {
        document.removeEventListener('fullscreenchange', onFullscreenChange)
      }
      for (const p of unlisteners) {
        p.then((u) => u?.()).catch(() => {})
      }
    }
  })

  // Navigation tab
  let activeTab = $state<'queue' | 'requests' | 'members'>('queue')

  // Modals & form state
  let showAddTrackModal = $state(false)
  let showAddPlaylistModal = $state(false)
  let showRequestSongModal = $state(false)
  let showSavePlaylistModal = $state(false)
  let showApproveAndSaveModal = $state(false)
  let targetRequestIdForPlaylist = $state<string | null>(null)
  let savePlaylistName = $state('')
  let requestSongNote = $state('')
  let trackSearchQuery = $state('')
  const covers = createBrokenImageTracker()
  let pickerSource = $state<'both' | 'library' | 'youtube'>('both')
  let remoteSearchTracks = $state<Track[]>([])
  let searchingRemote = $state(false)
  let remoteSearchError = $state('')
  let isComposingSearch = $state(false)
  let submittingTrackId = $state<string | null>(null)
  let remoteSearchSeq = 0
  let libraryTracks = $state<Track[]>([])
  let libraryPlaylists = $state<any[]>([])
  let loadingLibrary = $state(false)
  let copied = $state(false)
  let draggedIndex = $state<number | null>(null)
  let dragOverIndex = $state<number | null>(null)
  let queuePointerActive = false
  let reportDialogEl = $state<HTMLDialogElement | null>(null)
  let reportPressedOutside = false
  let reportReason = $state('')
  let reportSubmitting = $state(false)

  let editRoomDialogEl = $state<HTMLDialogElement | null>(null)
  let editRoomPressedOutside = false
  let editRoomName = $state('')
  let editRoomDesc = $state('')
  let editRoomVisibility = $state<'public' | 'private'>('public')
  let editRoomPlaybackMode = $state<'sync' | 'jukebox'>('sync')
  let editRoomPassword = $state('')
  let editRoomMaxMembers = $state(0)
  let editRoomCoverUrl = $state('')
  let editRoomError = $state('')
  let editRoomSubmitting = $state(false)

  let qrDialogEl = $state<HTMLDialogElement | null>(null)
  let qrPressedOutside = false
  let qrShareUrl = $state('')
  let qrSvg = $state('')
  let qrLoading = $state(false)
  let qrError = $state('')
  let qrCopied = $state(false)
  let qrDownloading = $state(false)
  let qrGenSeq = 0
  let qrCopyTimer: ReturnType<typeof setTimeout> | null = null
  let lastQrRoomId: string | null = null

  const INLINE_QR_COLLAPSED_KEY = 'omni_room_inline_qr_collapsed'

  function readInlineQrCollapsed(): boolean {
    try {
      return typeof localStorage !== 'undefined' && localStorage.getItem(INLINE_QR_COLLAPSED_KEY) === '1'
    } catch {
      return false
    }
  }

  let inlineQrShareUrl = $state('')
  let inlineQrSvg = $state('')
  let inlineQrLoading = $state(false)
  let inlineQrCollapsed = $state(readInlineQrCollapsed())
  let inlineQrSeq = 0

  let tvDialogEl = $state<HTMLDialogElement | null>(null)
  let tvQrShareUrl = $state('')
  let tvQrSvg = $state('')
  let tvQrLoading = $state(false)
  let tvQrError = $state('')
  let tvCopied = $state(false)
  let tvIsFullscreen = $state(false)
  let tvQrSeq = 0
  let tvCopyTimer: ReturnType<typeof setTimeout> | null = null

  function isLoopbackUrl(raw: string): boolean {
    if (!raw) return false
    try {
      const host = new URL(raw).hostname
      return host === '127.0.0.1' || host === 'localhost' || host === '::1'
    } catch {
      return false
    }
  }

  const qrIsLoopback = $derived(isLoopbackUrl(qrShareUrl))
  const inlineQrIsLoopback = $derived(isLoopbackUrl(inlineQrShareUrl))
  const tvQrIsLoopback = $derived(isLoopbackUrl(tvQrShareUrl))

  function isStreamTrack(t: Track): boolean {
    return t.source_type === 'stream' || Boolean(t.video_id) || Boolean(t.file_path?.startsWith('yt:'))
  }

  function mergeUniqueTracks(primary: Track[], secondary: Track[]): Track[] {
    const seenIds = new Set<string>()
    const seenVideoIds = new Set<string>()
    const merged: Track[] = []

    const pushUnique = (t: Track) => {
      const vid = t.video_id || (t.file_path?.startsWith('yt:') ? t.file_path.slice(3) : '')
      if (seenIds.has(t.id) || (vid && seenVideoIds.has(vid))) return
      seenIds.add(t.id)
      if (vid) seenVideoIds.add(vid)
      merged.push(t)
    }

    for (const t of primary) pushUnique(t)
    for (const t of secondary) pushUnique(t)
    return merged
  }

  async function executeRemoteSearch(q: string, source: 'both' | 'youtube', seq: number) {
    try {
      const res = (await call('global_search', {
        query: q,
        source: source === 'youtube' ? 'youtube' : 'both',
        ytLimit: 20,
      })) as {
        library_tracks?: any[]
        youtube_tracks?: any[]
        library?: any[]
        youtube?: any[]
      }
      if (seq !== remoteSearchSeq) return
      const yt = (res?.youtube_tracks ?? res?.youtube ?? []).map(mapRustTrack)
      const lib = (res?.library_tracks ?? res?.library ?? []).map(mapRustTrack)
      remoteSearchTracks = source === 'youtube' ? yt : [...lib, ...yt]
      remoteSearchError = ''
    } catch (e) {
      if (seq === remoteSearchSeq) {
        console.warn('[RoomView] global_search error:', e)
        remoteSearchTracks = []
        const msg = e instanceof Error ? e.message : String(e || '')
        remoteSearchError = msg || i18n.t('rooms.youtube_search_failed')
      }
    } finally {
      if (seq === remoteSearchSeq) {
        searchingRemote = false
      }
    }
  }

  function retryRemoteSearch() {
    const isModalOpen = showAddTrackModal || showRequestSongModal
    const q = trackSearchQuery.trim()
    if (!isModalOpen || pickerSource === 'library' || q.length < 2) return
    const seq = ++remoteSearchSeq
    remoteSearchError = ''
    searchingRemote = true
    void executeRemoteSearch(q, pickerSource, seq)
  }

  $effect(() => {
    const isModalOpen = showAddTrackModal || showRequestSongModal
    const q = trackSearchQuery.trim()
    const source = pickerSource
    const composing = isComposingSearch
    if (!isModalOpen || source === 'library' || q.length < 2) {
      remoteSearchSeq++
      remoteSearchTracks = []
      remoteSearchError = ''
      searchingRemote = false
      return
    }
    if (composing) {
      return
    }

    const seq = ++remoteSearchSeq
    remoteSearchError = ''
    searchingRemote = true
    const timer = setTimeout(() => {
      void executeRemoteSearch(q, source, seq)
    }, 320)

    return () => {
      clearTimeout(timer)
    }
  })

  const pickerTracks = $derived.by(() => {
    const q = trackSearchQuery.trim().toLowerCase()
    const matchesQuery = (t: Track) =>
      !q ||
      t.title.toLowerCase().includes(q) ||
      t.artist.toLowerCase().includes(q) ||
      (t.album && t.album.toLowerCase().includes(q))

    if (pickerSource === 'library') {
      return libraryTracks.filter((t) => !isStreamTrack(t) && matchesQuery(t)).slice(0, 150)
    }
    if (pickerSource === 'youtube') {
      const cachedYoutubeMatches = libraryTracks.filter((t) => isStreamTrack(t) && matchesQuery(t))
      if (q.length < 2) {
        return cachedYoutubeMatches.slice(0, 150)
      }
      return mergeUniqueTracks(
        remoteSearchTracks.filter((t) => isStreamTrack(t)),
        cachedYoutubeMatches,
      ).slice(0, 150)
    }

    // 'both': instant local/cached matches first + deduplicated remote matches
    const localMatches = libraryTracks.filter(matchesQuery)
    return mergeUniqueTracks(localMatches, remoteSearchTracks).slice(0, 150)
  })

  const selfDeviceId = deviceId()
  const requests = $derived(roomSync.requests)
  const pendingRequestsCount = $derived(roomSync.pendingRequestsCount)

  // Role permissions & Moderation governance
  const currentRoom = $derived(roomSync.currentRoom)
  const myRole = $derived(roomSync.myRole)
  const isAdmin = $derived(isTauri() || (authState.loaded && authState.canWrite && !isGuestMode()))
  const isCafePinnedAdmin = $derived(isAdmin && Boolean(currentRoom?.meta.is_pinned))
  const isOwner = $derived(myRole === 'owner' || isCafePinnedAdmin)
  const isDJ = $derived(myRole === 'dj' || isOwner)
  const canControlPlayback = $derived(isDJ)
  const canAddToQueue = $derived(isDJ || currentRoom?.meta.playback_mode === 'jukebox')
  const canDissolveAsModerator = $derived(
    isAdmin && Boolean(currentRoom && !currentRoom.meta.is_pinned && myRole !== 'owner')
  )
  const canReportRoom = $derived(
    Boolean(currentRoom && !currentRoom.meta.is_pinned && !isOwner && !isAdmin)
  )
  const activeReports = $derived(currentRoom?.reports ?? currentRoom?.meta.reports ?? [])

  // Playback state
  const playback = $derived(currentRoom?.playback)
  const track = $derived(playback?.track)
  const currentTrackNote = $derived(
    (track?.note || playback?.current_track_note || '').trim(),
  )
  const currentTrackRequester = $derived(
    (track?.requester_name || playback?.current_track_requester_name || '').trim(),
  )
  const isPlaying = $derived(playback?.is_playing ?? false)
  const queue = $derived(playback?.queue ?? [])
  const members = $derived(Object.values(currentRoom?.members ?? {}))
  const canGuestRequestSongs = $derived(
    currentRoom?.meta.playback_mode === 'jukebox' || currentRoom?.meta.request_policy !== 'off',
  )
  const qrInviteHeadline = $derived(
    canGuestRequestSongs ? i18n.t('rooms.qr_hero_cta_request') : i18n.t('rooms.qr_hero_cta_listen'),
  )
  const tvUpNext = $derived(queue.slice(0, 3))

  // Local Scrubbing
  let isScrubbing = $state(false)
  let scrubPosition = $state(0)
  const displayPosition = $derived(
    isScrubbing
      ? scrubPosition
      : roomSync.activePlaybackSource === 'room'
        ? roomSync.localCurrentTime
        : (playback?.position_seconds ?? 0)
  )
  const duration = $derived(Number(track?.duration) || 0)
  const progressPct = $derived(
    duration > 0 ? Math.min(100, (displayPosition / duration) * 100) : 0
  )

  let roomScrubReleaseTimer: ReturnType<typeof setTimeout> | null = null
  function clearRoomScrubReleaseTimer() {
    if (roomScrubReleaseTimer) {
      clearTimeout(roomScrubReleaseTimer)
      roomScrubReleaseTimer = null
    }
  }

  function beginRoomScrub() {
    if (!canControlPlayback) return
    clearRoomScrubReleaseTimer()
    scrubPosition = displayPosition
    isScrubbing = true
  }

  function updateRoomScrub(target: HTMLInputElement) {
    if (!canControlPlayback) return
    const pct = Number(target.value)
    if (!Number.isFinite(pct) || !Number.isFinite(duration)) return
    scrubPosition = Math.max(0, Math.min(duration, (pct / 100) * duration))
  }

  function commitRoomScrub(target: HTMLInputElement) {
    clearRoomScrubReleaseTimer()
    if (!canControlPlayback) {
      isScrubbing = false
      return
    }
    const pct = Number(target.value)
    const targetSec =
      Number.isFinite(pct) && Number.isFinite(duration)
        ? Math.max(0, Math.min(duration, (pct / 100) * duration))
        : scrubPosition
    scrubPosition = targetSec
    void roomSync.seek(targetSec)
    isScrubbing = false
  }

  $effect(() => {
    // Reset stale scrub state when track, active source, or control permission changes
    void track?.id
    void roomSync.activePlaybackSource
    void canControlPlayback
    isScrubbing = false
  })

  $effect(() => {
    if (!isScrubbing || typeof window === 'undefined') return
    const scheduleRelease = () => {
      clearRoomScrubReleaseTimer()
      roomScrubReleaseTimer = setTimeout(() => {
        roomScrubReleaseTimer = null
        isScrubbing = false
      }, 50)
    }
    const immediateRelease = () => {
      clearRoomScrubReleaseTimer()
      isScrubbing = false
    }
    window.addEventListener('pointerup', scheduleRelease, true)
    window.addEventListener('mouseup', scheduleRelease, true)
    window.addEventListener('touchend', scheduleRelease, true)
    window.addEventListener('pointercancel', immediateRelease, true)
    window.addEventListener('blur', immediateRelease)
    return () => {
      clearRoomScrubReleaseTimer()
      window.removeEventListener('pointerup', scheduleRelease, true)
      window.removeEventListener('mouseup', scheduleRelease, true)
      window.removeEventListener('touchend', scheduleRelease, true)
      window.removeEventListener('pointercancel', immediateRelease, true)
      window.removeEventListener('blur', immediateRelease)
    }
  })

  async function handleLeave() {
    if (
      !(await askHuman(i18n.t('rooms.leave') + '?', {
        title: i18n.t('rooms.leave'),
        okLabel: i18n.t('rooms.leave'),
      }))
    ) {
      return
    }
    await roomSync.leaveRoom()
    onLeave?.()
  }

  async function handleDelete() {
    if (!currentRoom) return
    if (
      !(await askHuman(i18n.t('rooms.delete_confirm'), {
        title: i18n.t('rooms.delete'),
        okLabel: i18n.t('rooms.delete'),
        danger: true,
      }))
    ) {
      return
    }
    await roomSync.deleteRoom(currentRoom.meta.id)
    onLeave?.()
  }

  function openReportModal() {
    reportReason = ''
    reportDialogEl?.showModal()
  }

  function closeReportModal() {
    reportDialogEl?.close()
  }

  function openEditRoomModal() {
    if (!currentRoom) return
    editRoomName = currentRoom.meta.name || ''
    editRoomDesc = currentRoom.meta.description || ''
    editRoomVisibility = currentRoom.meta.visibility === 'private' ? 'private' : 'public'
    editRoomPlaybackMode = currentRoom.meta.playback_mode === 'jukebox' ? 'jukebox' : 'sync'
    editRoomPassword = ''
    editRoomMaxMembers = Number(currentRoom.meta.max_members) || 0
    editRoomCoverUrl = currentRoom.meta.cover_url || ''
    editRoomError = ''
    editRoomDialogEl?.showModal()
  }

  function closeEditRoomModal() {
    editRoomDialogEl?.close()
  }

  function handleReportDialogPointerDown(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      reportDialogEl
    ) {
      reportPressedOutside = isPointerOutsideDialog(e, reportDialogEl)
    }
  }

  function handleReportDialogPointerUp(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      reportDialogEl
    ) {
      if (reportPressedOutside && isPointerOutsideDialog(e, reportDialogEl)) {
        closeReportModal()
      }
      reportPressedOutside = false
    }
  }

  onDestroy(() => {
    clearRoomScrubReleaseTimer()
    if (qrCopyTimer) {
      clearTimeout(qrCopyTimer)
      qrCopyTimer = null
    }
    if (tvCopyTimer) {
      clearTimeout(tvCopyTimer)
      tvCopyTimer = null
    }
    qrGenSeq++
    inlineQrSeq++
    tvQrSeq++
    queuePointerActive = false
    draggedIndex = null
    dragOverIndex = null
    delete document.documentElement.dataset.internalDrag
  })

  $effect(() => {
    const activeRoomId = currentRoom?.meta.id ?? null
    if (lastQrRoomId !== activeRoomId) {
      lastQrRoomId = activeRoomId
      if (qrDialogEl?.open) {
        closeQrModal()
      } else {
        qrGenSeq++
        qrShareUrl = ''
        qrSvg = ''
        qrError = ''
        qrLoading = false
        qrCopied = false
      }
      if (tvDialogEl?.open) {
        closeTvMode()
      } else {
        tvQrSeq++
        tvQrShareUrl = ''
        tvQrSvg = ''
        tvQrError = ''
        tvQrLoading = false
        tvCopied = false
      }
      if (activeRoomId) {
        void refreshInlineQr()
      } else {
        inlineQrSeq++
        inlineQrShareUrl = ''
        inlineQrSvg = ''
        inlineQrLoading = false
      }
    }
  })

  function handleQrDialogPointerDown(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      qrDialogEl
    ) {
      qrPressedOutside = isPointerOutsideDialog(e, qrDialogEl)
    }
  }

  function handleQrDialogPointerUp(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      qrDialogEl
    ) {
      if (qrPressedOutside && isPointerOutsideDialog(e, qrDialogEl)) {
        closeQrModal()
      }
      qrPressedOutside = false
    }
  }

  function isPointerOutsideDialog(e: PointerEvent, dialog: HTMLDialogElement): boolean {
    const r = dialog.getBoundingClientRect()
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom
  }

  function handleEditDialogPointerDown(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      editRoomDialogEl
    ) {
      editRoomPressedOutside = isPointerOutsideDialog(e, editRoomDialogEl)
    }
  }

  function handleEditDialogPointerUp(e: PointerEvent) {
    if (
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype) &&
      editRoomDialogEl
    ) {
      if (editRoomPressedOutside && isPointerOutsideDialog(e, editRoomDialogEl)) {
        closeEditRoomModal()
      }
      editRoomPressedOutside = false
    }
  }

  function validateEditRoomNameOnBlur() {
    if (!editRoomName.trim()) {
      editRoomError = i18n.t('rooms.room_name_required')
    }
  }

  async function handleEditRoomSubmit(e: SubmitEvent) {
    e.preventDefault()
    if (!currentRoom || editRoomSubmitting) return
    const trimmedName = editRoomName.trim()
    if (!trimmedName) {
      editRoomError = i18n.t('rooms.room_name_required')
      return
    }
    const needsNewPassword =
      editRoomVisibility === 'private' && !currentRoom.meta.has_password && !editRoomPassword.trim()
    if (needsNewPassword) {
      editRoomError = i18n.t('rooms.enter_password')
      return
    }

    editRoomSubmitting = true
    editRoomError = ''
    try {
      await roomSync.updateRoom(currentRoom.meta.id, {
        name: trimmedName,
        description: editRoomDesc.trim(),
        visibility: editRoomVisibility,
        password: editRoomPassword.trim() || undefined,
        maxMembers: Math.max(0, Math.min(100, Number(editRoomMaxMembers) || 0)),
        playbackMode: editRoomPlaybackMode,
        coverUrl: editRoomCoverUrl.trim(),
      })
      closeEditRoomModal()
      toasts.success(i18n.t('rooms.room_updated'))
    } catch (err: any) {
      editRoomError = String(err?.message || err)
    } finally {
      editRoomSubmitting = false
    }
  }

  async function handleSubmitReport(e: SubmitEvent) {
    e.preventDefault()
    if (!currentRoom || !reportReason.trim() || reportSubmitting) return
    reportSubmitting = true
    try {
      await roomSync.reportRoom(currentRoom.meta.id, reportReason.trim())
      closeReportModal()
      reportReason = ''
      toasts.success(i18n.t('rooms.report_submitted'))
    } catch (err: any) {
      toasts.error(String(err?.message || err))
    } finally {
      reportSubmitting = false
    }
  }

  async function handleAdminDissolve() {
    if (!currentRoom) return
    const confirmed = await askHuman(
      i18n.t('rooms.dissolve_confirm', { name: currentRoom.meta.name }),
      {
        title: i18n.t('rooms.dissolve_room'),
        okLabel: i18n.t('rooms.dissolve_room'),
        danger: true,
      },
    )
    if (!confirmed) return
    try {
      const reason = activeReports[0]?.reason || i18n.t('rooms.inappropriate_content')
      await roomSync.deleteRoom(currentRoom.meta.id, reason)
      onLeave?.()
    } catch (err: any) {
      toasts.error(String(err?.message || err))
    }
  }

  async function handleKick(member: RoomMember) {
    if (!currentRoom) return
    const confirmMsg = i18n.t('rooms.kick_confirm', { name: member.device_name })
    if (
      !(await askHuman(confirmMsg, {
        title: i18n.t('rooms.kick'),
        okLabel: i18n.t('rooms.kick'),
        danger: true,
      }))
    ) {
      return
    }
    try {
      await roomSync.kickMember(member.device_id)
      toasts.success(i18n.t('rooms.member_kicked', { name: member.device_name }))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function toggleDJRole(member: RoomMember) {
    const nextRole = member.role === 'dj' ? 'listener' : 'dj'
    try {
      await roomSync.setRole(member.device_id, nextRole)
      toasts.success(i18n.t('rooms.role_updated'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function resolveRoomShareText(): Promise<string> {
    if (!currentRoom) return ''
    return (await roomSync.buildShareUrl(currentRoom.meta.id)) || currentRoom.meta.id
  }

  async function writeClipboardText(text: string): Promise<boolean> {
    let ok = false
    if (navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(text)
        ok = true
      } catch {
        ok = false
      }
    }
    if (!ok) {
      try {
        const ta = document.createElement('textarea')
        ta.value = text
        ta.setAttribute('readonly', '')
        ta.style.position = 'fixed'
        ta.style.opacity = '0'
        ta.style.pointerEvents = 'none'
        document.body.appendChild(ta)
        ta.select()
        ok = document.execCommand('copy')
        document.body.removeChild(ta)
      } catch {
        ok = false
      }
    }
    return ok
  }

  async function copyInvite() {
    if (!currentRoom) return
    const text = await resolveRoomShareText()
    const ok = await writeClipboardText(text)
    if (ok) {
      copied = true
      toasts.success(i18n.t('rooms.link_copied'))
      setTimeout(() => {
        copied = false
      }, 2000)
    } else {
      toasts.info(text)
    }
  }

  async function refreshInlineQr() {
    if (!currentRoom) {
      inlineQrSeq++
      inlineQrShareUrl = ''
      inlineQrSvg = ''
      inlineQrLoading = false
      return
    }
    const seq = ++inlineQrSeq
    inlineQrLoading = true
    try {
      const shareText = await resolveRoomShareText()
      if (seq !== inlineQrSeq || !currentRoom || !shareText) return
      inlineQrShareUrl = shareText
      const svg = await QRCode.toString(shareText, {
        type: 'svg',
        width: 152,
        margin: 2,
        errorCorrectionLevel: 'M',
      })
      if (seq !== inlineQrSeq) return
      inlineQrSvg = sanitizeQrSvg(svg)
    } catch (e) {
      if (seq === inlineQrSeq) {
        console.warn('[RoomView] Inline QR generation failed:', e)
        inlineQrSvg = ''
      }
    } finally {
      if (seq === inlineQrSeq) {
        inlineQrLoading = false
      }
    }
  }

  function toggleInlineQrCollapsed() {
    inlineQrCollapsed = !inlineQrCollapsed
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(INLINE_QR_COLLAPSED_KEY, inlineQrCollapsed ? '1' : '0')
      }
    } catch {}
  }

  async function renderTvQr(shareText: string, seq: number) {
    try {
      tvQrShareUrl = shareText
      const svg = await QRCode.toString(shareText, {
        type: 'svg',
        width: 360,
        margin: 2,
        errorCorrectionLevel: 'M',
      })
      if (seq !== tvQrSeq) return
      tvQrSvg = sanitizeQrSvg(svg)
      tvQrError = ''
    } catch (e) {
      if (seq === tvQrSeq) {
        console.warn('[RoomView] TV QR generation failed:', e)
        tvQrSvg = ''
        tvQrError = i18n.t('rooms.qr_generate_failed')
      }
    } finally {
      if (seq === tvQrSeq) {
        tvQrLoading = false
      }
    }
  }

  async function refreshTvQr() {
    if (!currentRoom || !tvDialogEl?.open) return
    const seq = ++tvQrSeq
    tvQrLoading = true
    try {
      const shareText = await resolveRoomShareText()
      if (seq !== tvQrSeq || !currentRoom || !shareText) return
      await renderTvQr(shareText, seq)
    } catch {
      if (seq === tvQrSeq) {
        tvQrError = i18n.t('rooms.qr_generate_failed')
        tvQrLoading = false
      }
    }
  }

  async function openTvMode() {
    if (!currentRoom) return
    if (qrDialogEl?.open) {
      closeQrModal()
    }
    const seq = ++tvQrSeq
    tvQrError = ''
    tvQrSvg = ''
    tvQrShareUrl = ''
    tvCopied = false
    tvQrLoading = true
    tvDialogEl?.showModal()
    try {
      const shareText = await resolveRoomShareText()
      if (seq !== tvQrSeq || !currentRoom || !shareText) return
      await renderTvQr(shareText, seq)
    } catch {
      if (seq === tvQrSeq) {
        tvQrError = i18n.t('rooms.qr_generate_failed')
        tvQrLoading = false
      }
    }
  }

  function closeTvMode() {
    tvQrSeq++
    if (tvCopyTimer) {
      clearTimeout(tvCopyTimer)
      tvCopyTimer = null
    }
    tvCopied = false
    if (typeof document !== 'undefined' && document.fullscreenElement === tvDialogEl) {
      document.exitFullscreen?.().catch(() => {})
    }
    tvDialogEl?.close()
  }

  function handleTvDialogClose() {
    tvQrSeq++
    tvCopied = false
    if (tvCopyTimer) {
      clearTimeout(tvCopyTimer)
      tvCopyTimer = null
    }
    if (typeof document !== 'undefined' && document.fullscreenElement === tvDialogEl) {
      document.exitFullscreen?.().catch(() => {})
    }
  }

  async function toggleTvFullscreen() {
    try {
      if (typeof document === 'undefined') return
      if (document.fullscreenElement) {
        await document.exitFullscreen()
      } else {
        await tvDialogEl?.requestFullscreen?.()
      }
    } catch (e) {
      console.warn('[RoomView] Fullscreen toggle failed:', e)
    }
  }

  async function copyTvLink() {
    const text = tvQrShareUrl || (await resolveRoomShareText())
    if (!text) return
    const ok = await writeClipboardText(text)
    if (ok) {
      tvCopied = true
      toasts.success(i18n.t('rooms.link_copied'))
      if (tvCopyTimer) clearTimeout(tvCopyTimer)
      tvCopyTimer = setTimeout(() => {
        tvCopied = false
        tvCopyTimer = null
      }, 2000)
    } else {
      toasts.info(text)
    }
  }

  async function openQrModal() {
    if (!currentRoom) return
    const seq = ++qrGenSeq
    qrError = ''
    qrSvg = ''
    qrShareUrl = ''
    qrCopied = false
    qrLoading = true
    qrDialogEl?.showModal()
    try {
      const shareText = await resolveRoomShareText()
      if (seq !== qrGenSeq || !currentRoom || !shareText) return
      qrShareUrl = shareText
      const svg = await QRCode.toString(shareText, {
        type: 'svg',
        width: 220,
        margin: 2,
        errorCorrectionLevel: 'M',
      })
      if (seq !== qrGenSeq) return
      qrSvg = sanitizeQrSvg(svg)
    } catch (e) {
      if (seq === qrGenSeq) {
        console.warn('[RoomView] QR generation failed:', e)
        qrSvg = ''
        qrError = i18n.t('rooms.qr_generate_failed')
      }
    } finally {
      if (seq === qrGenSeq) {
        qrLoading = false
      }
    }
  }

  function closeQrModal() {
    qrGenSeq++
    if (qrCopyTimer) {
      clearTimeout(qrCopyTimer)
      qrCopyTimer = null
    }
    qrCopied = false
    qrDialogEl?.close()
  }

  async function copyQrLink() {
    const text = qrShareUrl || (await resolveRoomShareText())
    if (!text) return
    const ok = await writeClipboardText(text)
    if (ok) {
      qrCopied = true
      toasts.success(i18n.t('rooms.link_copied'))
      if (qrCopyTimer) clearTimeout(qrCopyTimer)
      qrCopyTimer = setTimeout(() => {
        qrCopied = false
        qrCopyTimer = null
      }, 2000)
    } else {
      toasts.info(text)
    }
  }

  async function downloadQrPng() {
    if (!qrShareUrl || !currentRoom || qrDownloading) return
    qrDownloading = true
    try {
      const dataUrl = await QRCode.toDataURL(qrShareUrl, {
        width: 640,
        margin: 2,
        errorCorrectionLevel: 'M',
      })
      const rawSlug = (currentRoom.meta.name || currentRoom.meta.id || 'room')
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, '-')
        .replace(/^-+|-+$/g, '')
      const slug = rawSlug || currentRoom.meta.id.replace(/[^a-zA-Z0-9_-]+/g, '') || 'room'
      const a = document.createElement('a')
      a.href = dataUrl
      a.download = `omni-room-${slug}.png`
      document.body.appendChild(a)
      a.click()
      document.body.removeChild(a)
    } catch (e) {
      console.warn('[RoomView] QR PNG download failed:', e)
      toasts.error(i18n.t('rooms.qr_generate_failed'))
    } finally {
      qrDownloading = false
    }
  }

  async function ensureTrackPersisted(t: Track): Promise<string> {
    const vid = t.video_id || (t.file_path?.startsWith('yt:') ? t.file_path.slice(3) : '')
    if (vid) {
      try {
        const insertedId = (await call('insert_stream_track', {
          track: {
            video_id: vid,
            title: t.title,
            artist: t.artist,
            duration: Math.round(parseDurationSeconds(t.duration) || 0),
            thumbnail_url: t.rawCoverUrl || t.cover || '',
          },
        })) as string | null
        if (insertedId) return insertedId
      } catch {
        // global_search already inserted the stream track into SQLite; read-only guests safely continue with t.id
      }
    }
    return t.id
  }

  // Add tracks
  async function openAddTrackModal() {
    trackSearchQuery = ''
    remoteSearchTracks = []
    remoteSearchError = ''
    isComposingSearch = false
    searchingRemote = false
    covers.reset()
    showAddTrackModal = true
    loadingLibrary = true
    try {
      const raw = (await call('get_tracks')) as any[]
      libraryTracks = (raw || []).map(mapRustTrack)
    } catch (e) {
      console.error(e)
    } finally {
      loadingLibrary = false
    }
  }

  async function addTrackToQueue(t: Track) {
    if (submittingTrackId === t.id) return
    submittingTrackId = t.id
    try {
      const trackId = await ensureTrackPersisted(t)
      await roomSync.addToQueue(trackId)
      if (!libraryTracks.some((lt) => lt.id === trackId)) {
        libraryTracks = [{ ...t, id: trackId }, ...libraryTracks]
      }
      toasts.success(`+ ${t.title}`)
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    } finally {
      submittingTrackId = null
    }
  }

  async function openAddPlaylistModal() {
    showAddPlaylistModal = true
    try {
      libraryPlaylists = ((await call('get_playlists')) as any[]) || []
    } catch (e) {
      console.error(e)
    }
  }

  async function addPlaylistToQueue(playlistId: string) {
    try {
      await roomSync.addPlaylistToQueue(playlistId)
      showAddPlaylistModal = false
      toasts.success(i18n.t('rooms.add_playlist'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  // Pointer-capture queue reordering (works smoothly in Tauri macOS WKWebView, web & touch without triggering OS file-drop sessions)
  function onQueuePointerDown(e: PointerEvent, index: number) {
    if (!canControlPlayback) return
    if (e.pointerType === 'mouse' && e.button !== 0) return
    const targetEl = e.target as HTMLElement | null
    if (targetEl?.closest('button, input, a, [role="listbox"]')) return
    const rowEl = e.currentTarget as HTMLElement
    try {
      rowEl.setPointerCapture(e.pointerId)
    } catch {
      /* synthetic pointer event */
    }
    draggedIndex = index
    dragOverIndex = index
    queuePointerActive = true
    document.documentElement.dataset.internalDrag = 'true'
  }

  function onQueuePointerMove(e: PointerEvent) {
    if (!queuePointerActive || draggedIndex === null) return
    const rowEl = e.currentTarget as HTMLElement
    const listEl = rowEl.parentElement
    if (!listEl) return
    const children = Array.from(listEl.children) as HTMLElement[]
    for (let i = 0; i < children.length; i++) {
      const rect = children[i].getBoundingClientRect()
      if (e.clientY >= rect.top && e.clientY <= rect.bottom) {
        dragOverIndex = i
        break
      }
    }
  }

  function finishQueuePointerDrag(e: PointerEvent, commit: boolean) {
    if (!queuePointerActive) return
    const rowEl = e.currentTarget as HTMLElement
    try {
      rowEl.releasePointerCapture(e.pointerId)
    } catch {
      /* ignore if not captured */
    }
    const from = draggedIndex
    const to = dragOverIndex
    queuePointerActive = false
    draggedIndex = null
    dragOverIndex = null
    delete document.documentElement.dataset.internalDrag
    if (commit && canControlPlayback && from !== null && to !== null && from !== to) {
      void roomSync.reorderQueue(from, to)
    }
  }

  async function handleTogglePinned(checked: boolean) {
    if (!currentRoom || !authState.loaded || !authState.canWrite || isGuestMode()) return
    try {
      await roomSync.setPinned(checked)
      toasts.success(checked ? i18n.t('rooms.pin_room') : i18n.t('rooms.unpinned'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleToggleSyncVolume(checked: boolean) {
    if (!currentRoom) return
    try {
      await roomSync.setSyncVolume(checked)
      toasts.success(i18n.t('rooms.sync_volume'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleToggleAutoPlayQueue(checked: boolean) {
    if (!currentRoom) return
    try {
      await roomSync.setAutoPlayQueue(checked)
      toasts.success(i18n.t('rooms.auto_play_queue'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleRepeatMode(mode: RoomRepeatMode) {
    if (!currentRoom) return
    try {
      await roomSync.setRepeatMode(mode)
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handlePolicyChange(policy: RoomRequestPolicy) {
    if (!currentRoom) return
    try {
      await roomSync.updateRoom(currentRoom.meta.id, { request_policy: policy, requestPolicy: policy })
      toasts.success(i18n.t('rooms.request_policy'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleSavePreset() {
    if (!currentRoom) return
    try {
      roomSync.saveCurrentRoomPreset()
      toasts.success(i18n.t('rooms.preset_saved'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleSavePlaylistSubmit() {
    if (!currentRoom || !savePlaylistName.trim()) return
    try {
      await roomSync.saveAsPlaylist(savePlaylistName.trim())
      showSavePlaylistModal = false
      savePlaylistName = ''
      toasts.success(i18n.t('rooms.playlist_saved'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleTransferHost(member: RoomMember) {
    if (!currentRoom) return
    const confirmed = await askHuman(i18n.t('rooms.transfer_host_confirm', { name: member.device_name }), {
      title: i18n.t('rooms.transfer_host'),
      okLabel: i18n.t('rooms.transfer_host'),
      danger: true,
    })
    if (!confirmed) return
    try {
      await roomSync.transferOwnership(member.device_id)
      toasts.success(i18n.t('rooms.host_transferred'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function openRequestSongModal() {
    trackSearchQuery = ''
    remoteSearchTracks = []
    remoteSearchError = ''
    isComposingSearch = false
    searchingRemote = false
    covers.reset()
    showRequestSongModal = true
    loadingLibrary = true
    try {
      const raw = (await call('get_tracks')) as any[]
      libraryTracks = (raw || []).map(mapRustTrack)
    } catch (e) {
      console.error(e)
    } finally {
      loadingLibrary = false
    }
  }

  async function handleRequestSong(t: Track) {
    if (submittingTrackId === t.id) return
    submittingTrackId = t.id
    try {
      const trackId = await ensureTrackPersisted(t)
      await roomSync.requestSong(trackId, requestSongNote.trim())
      if (!libraryTracks.some((lt) => lt.id === trackId)) {
        libraryTracks = [{ ...t, id: trackId }, ...libraryTracks]
      }
      showRequestSongModal = false
      requestSongNote = ''
      toasts.success(i18n.t('rooms.request_submitted'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    } finally {
      submittingTrackId = null
    }
  }

  async function handleVote(requestId: string) {
    try {
      await roomSync.voteRequest(requestId)
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleApproveRequest(requestId: string, mode: 'play_next' | 'add_last') {
    try {
      await roomSync.approveRequest(requestId, mode)
      toasts.success(i18n.t('rooms.request_approved'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function openApproveAndSaveModal(requestId: string) {
    targetRequestIdForPlaylist = requestId
    showApproveAndSaveModal = true
    if (libraryPlaylists.length === 0) {
      try {
        libraryPlaylists = ((await call('get_playlists')) as any[]) || []
      } catch (e) {
        console.error(e)
      }
    }
  }

  async function handleApproveWithPlaylist(playlistId: string) {
    if (!targetRequestIdForPlaylist) return
    try {
      await roomSync.approveRequest(targetRequestIdForPlaylist, 'add_last', playlistId)
      showApproveAndSaveModal = false
      targetRequestIdForPlaylist = null
      toasts.success(i18n.t('rooms.request_approved'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleRejectRequest(requestId: string) {
    try {
      await roomSync.rejectRequest(requestId)
      toasts.success(i18n.t('rooms.request_rejected'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }

  async function handleRemoveOwnRequest(requestId: string) {
    try {
      await roomSync.removeRequest(requestId)
      toasts.success(i18n.t('rooms.cancel_request'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    }
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      if (showApproveAndSaveModal) showApproveAndSaveModal = false
      else if (showSavePlaylistModal) showSavePlaylistModal = false
      else if (showRequestSongModal) showRequestSongModal = false
      else if (showAddPlaylistModal) showAddPlaylistModal = false
      else if (showAddTrackModal) showAddTrackModal = false
    }
  }}
/>

{#if currentRoom}
  <div class="room-view">
    <!-- Header -->
    <header class="room-header glass">
      <div class="header-left">
        <button
          type="button"
          class="icon-btn hover-scale press"
          data-no-room-unlock
          onclick={handleLeave}
          title={i18n.t('rooms.leave')}
          aria-label={i18n.t('rooms.leave')}
        >
          <ArrowLeft size={22} aria-hidden="true" />
        </button>
        <div class="header-titles">
          <div class="title-row">
            <h1>{currentRoom.meta.name}</h1>
            {#if isOwner}
              <button
                type="button"
                class="inline-edit-btn hover-scale press"
                data-testid="room-inline-edit-btn"
                onclick={openEditRoomModal}
                title={i18n.t('rooms.edit_room')}
                aria-label={i18n.t('rooms.edit_room')}
              >
                <Pencil size={14} aria-hidden="true" />
              </button>
            {/if}
            <div class="badges">
              {#if currentRoom.meta.is_pinned}
                <span class="badge pinned-badge pin-badge" title={i18n.t('rooms.pinned_tooltip')}>
                  <Pin size={12} aria-hidden="true" /> {i18n.t('rooms.pinned_badge')}
                </span>
              {/if}
              <span class="badge {currentRoom.meta.playback_mode}">
                {currentRoom.meta.playback_mode === 'sync' ? i18n.t('rooms.sync_mode') : i18n.t('rooms.jukebox_mode')}
              </span>
              {#if currentRoom.meta.visibility === 'private'}
                <span class="badge private"><Lock size={12} aria-hidden="true" /> {i18n.t('rooms.private')}</span>
              {:else}
                <span class="badge public">{i18n.t('rooms.public')}</span>
              {/if}
              <span class="badge role-badge {myRole}">
                {#if myRole === 'owner'}
                  <Crown size={12} aria-hidden="true" /> {i18n.t('rooms.owner')}
                {:else if myRole === 'dj'}
                  <Disc size={12} aria-hidden="true" /> {i18n.t('rooms.dj')}
                {:else}
                  <Headphones size={12} aria-hidden="true" /> {i18n.t('rooms.listener')}
                {/if}
              </span>
              <span class="badge count-badge">
                <Users size={12} aria-hidden="true" />
                {i18n.t('rooms.member_count', { count: members.length })}
              </span>
            </div>
          </div>
          {#if currentRoom.meta.description}
            <p class="description">{currentRoom.meta.description}</p>
          {:else if isOwner}
            <button
              type="button"
              class="add-desc-btn"
              data-testid="room-add-desc-btn"
              onclick={openEditRoomModal}
            >
              <Pencil size={12} aria-hidden="true" />
              <span>{i18n.t('rooms.add_desc_hint')}</span>
            </button>
          {/if}
        </div>
      </div>

      <div class="header-right">
        <button
          type="button"
          class="icon-btn hover-scale press"
          data-testid="room-share-btn"
          onclick={copyInvite}
          title={i18n.t('rooms.share_link')}
          aria-label={i18n.t('rooms.share_link')}
        >
          {#if copied}<Check size={18} color="var(--accent)" aria-hidden="true" />{:else}<Share2 size={18} aria-hidden="true" />{/if}
        </button>
        <button
          type="button"
          class="icon-btn hover-scale press"
          data-testid="room-qr-btn"
          onclick={openQrModal}
          title={i18n.t('rooms.share_qr')}
          aria-label={i18n.t('rooms.share_qr')}
        >
          <QrCode size={18} aria-hidden="true" />
        </button>
        <button
          type="button"
          class="icon-btn hover-scale press"
          data-testid="room-tv-header-btn"
          onclick={openTvMode}
          title={i18n.t('rooms.tv_mode')}
          aria-label={i18n.t('rooms.tv_mode')}
        >
          <Tv size={18} aria-hidden="true" />
        </button>
        {#if isOwner}
          <button
            type="button"
            class="icon-btn hover-scale press"
            data-testid="room-edit-btn"
            onclick={openEditRoomModal}
            title={i18n.t('rooms.edit_room')}
            aria-label={i18n.t('rooms.edit_room')}
          >
            <Pencil size={18} aria-hidden="true" />
          </button>
        {/if}
        {#if canReportRoom}
          <button
            type="button"
            class="icon-btn danger hover-scale press"
            data-testid="report-room-btn"
            onclick={openReportModal}
            title={i18n.t('rooms.report_room')}
            aria-label={i18n.t('rooms.report_room')}
          >
            <Flag size={18} aria-hidden="true" />
          </button>
        {/if}
        {#if isOwner}
          <button
            type="button"
            class="icon-btn danger hover-scale press"
            onclick={handleDelete}
            title={i18n.t('rooms.delete')}
            aria-label={i18n.t('rooms.delete')}
          >
            <Trash2 size={18} aria-hidden="true" />
          </button>
        {/if}
        <button type="button" class="btn-secondary hover-lift press" data-no-room-unlock onclick={handleLeave}>
          <LogOut size={16} aria-hidden="true" />
          {i18n.t('rooms.leave')}
        </button>
      </div>
    </header>

    {#if canDissolveAsModerator || (isAdmin && !currentRoom.meta.is_pinned && activeReports.length > 0)}
      <section class="moderation-banner glass" data-testid="admin-moderation-banner">
        <div class="moderation-info">
          <div class="moderation-title-row">
            <ShieldAlert size={18} aria-hidden="true" />
            <strong>{i18n.t('rooms.moderation_banner_title')}</strong>
            {#if activeReports.length > 0}
              <span class="badge report-count-pill">
                {i18n.t('rooms.reports_badge', { count: activeReports.length })}
              </span>
            {/if}
          </div>
          <p class="moderation-desc">{i18n.t('rooms.moderation_banner_desc')}</p>
          {#if activeReports.length > 0}
            <ul class="moderation-report-list">
              {#each activeReports.slice(0, 5) as rep (rep.id)}
                <li>
                  <strong>{rep.reporter_name}:</strong> {rep.reason}
                </li>
              {/each}
            </ul>
          {/if}
        </div>
        {#if canDissolveAsModerator}
          <button
            type="button"
            class="btn-danger hover-lift press"
            data-testid="admin-dissolve-room-btn"
            onclick={handleAdminDissolve}
          >
            <ShieldAlert size={16} aria-hidden="true" />
            {i18n.t('rooms.dissolve_room')}
          </button>
        {/if}
      </section>
    {/if}

    <!-- Now Playing Hero Widget -->
    <div class="now-playing-hero glass-card">
      <div class="hero-cover-container" class:playing={isPlaying}>
        {#if covers.usable(resolveCoverUrl(track?.cover_url))}
          <img
            src={covers.usable(resolveCoverUrl(track?.cover_url))}
            alt=""
            class="hero-cover"
            loading="lazy"
            decoding="async"
            onerror={covers.handleError}
          />
        {:else}
          <div class="hero-cover placeholder">
            <Music size={54} aria-hidden="true" />
          </div>
        {/if}
      </div>

      <div class="hero-content">
        <div
          class="sync-status"
          class:personal-detached={
            roomSync.playbackSource === 'personal' ||
            (roomSync.autoplayBlocked && !roomSync.localRoomAudioMuted) ||
            Boolean(roomSync.lastAudioError && !roomSync.localRoomAudioMuted)
          }
        >
          <span
            class="pulse-dot"
            class:paused={
              !isPlaying ||
              roomSync.playbackSource === 'personal' ||
              (roomSync.autoplayBlocked && !roomSync.localRoomAudioMuted) ||
              Boolean(roomSync.lastAudioError && !roomSync.localRoomAudioMuted)
            }
          ></span>
          {#if roomSync.playbackSource === 'personal'}
            <span>{i18n.t('player.listening_personal_banner')}</span>
            <button
              type="button"
              class="resume-room-pill"
              onclick={() => roomSync.selectPlaybackSource('room')}
            >
              {i18n.t('player.switch_to_room')}
            </button>
          {:else if roomSync.autoplayBlocked && !roomSync.localRoomAudioMuted}
            <span>{i18n.t('rooms.autoplay_blocked_banner')}</span>
            <button
              type="button"
              class="resume-room-pill unlock-audio-pill"
              data-testid="room-unlock-audio-btn"
              onclick={() => roomSync.unlockRoomAudio()}
            >
              <Volume2 size={13} aria-hidden="true" />
              <span>{i18n.t('rooms.tap_to_enable_audio')}</span>
            </button>
          {:else if roomSync.lastAudioError && !roomSync.localRoomAudioMuted}
            <span title={roomSync.lastAudioError}>{roomSync.lastAudioError}</span>
          {:else}
            <span>{i18n.t('rooms.syncing')}</span>
          {/if}
        </div>

        <div class="track-info">
          <h2 class="track-title">{track?.title || i18n.t('rooms.not_playing')}</h2>
          <p class="track-artist">{track?.artist || ''}</p>
          {#if currentTrackNote}
            <div class="room-dedication-pill" data-testid="room-now-playing-note">
              <MessageSquareQuote size={14} aria-hidden="true" />
              <div class="room-dedication-copy">
                {#if currentTrackRequester}
                  <span class="room-dedication-from">
                    {i18n.t('rooms.dedication_from', { name: currentTrackRequester })}
                  </span>
                {/if}
                <span class="room-dedication-text">“{currentTrackNote}”</span>
              </div>
            </div>
          {/if}
        </div>

        <!-- Scrubber -->
        <div class="scrubber-row">
          <span class="time">{formatDuration(displayPosition)}</span>
          <input
            type="range"
            min="0"
            max="100"
            step="0.1"
            aria-label={i18n.t('player.playback_progress')}
            value={progressPct}
            disabled={!canControlPlayback || !track || duration <= 0}
            onpointerdown={beginRoomScrub}
            ontouchstart={beginRoomScrub}
            ontouchmove={(e) => updateRoomScrub(e.currentTarget)}
            ontouchend={(e) => commitRoomScrub(e.currentTarget)}
            oninput={(e) => updateRoomScrub(e.currentTarget)}
            onchange={(e) => commitRoomScrub(e.currentTarget)}
            onblur={() => {
              clearRoomScrubReleaseTimer()
              isScrubbing = false
            }}
          />
          <span class="time">{formatDuration(duration)}</span>
        </div>

        <!-- Controls -->
        <div class="controls-row">
          <button
            type="button"
            class="control-btn"
            disabled={!canControlPlayback}
            onclick={() => roomSync.previous()}
            title={canControlPlayback ? i18n.t('player.previous') : i18n.t('rooms.listener_disabled')}
            aria-label={i18n.t('player.previous')}
          >
            <SkipBack size={22} aria-hidden="true" />
          </button>

          <button
            type="button"
            class="play-btn hover-scale press"
            disabled={!canControlPlayback && !(roomSync.autoplayBlocked && isPlaying)}
            onclick={() => {
              if (roomSync.autoplayBlocked && isPlaying) {
                void roomSync.unlockRoomAudio()
                return
              }
              isPlaying ? roomSync.pause() : roomSync.play()
            }}
            title={
              roomSync.autoplayBlocked && isPlaying
                ? i18n.t('rooms.tap_to_enable_audio')
                : canControlPlayback
                  ? isPlaying
                    ? i18n.t('player.pause')
                    : i18n.t('player.play')
                  : i18n.t('rooms.listener_disabled')
            }
            aria-label={
              roomSync.autoplayBlocked && isPlaying
                ? i18n.t('rooms.tap_to_enable_audio')
                : isPlaying
                  ? i18n.t('player.pause')
                  : i18n.t('player.play')
            }
          >
            {#if isPlaying && !roomSync.autoplayBlocked}
              <Pause size={24} fill="currentColor" aria-hidden="true" />
            {:else}
              <Play size={24} fill="currentColor" style="margin-left: 2px;" aria-hidden="true" />
            {/if}
          </button>

          <button
            type="button"
            class="control-btn"
            disabled={!canControlPlayback}
            onclick={() => roomSync.skip()}
            title={canControlPlayback ? i18n.t('player.next') : i18n.t('rooms.listener_disabled')}
            aria-label={i18n.t('player.next')}
          >
            <SkipForward size={22} aria-hidden="true" />
          </button>

          {#if currentRoom.meta.sync_volume}
            <div class="volume-control" title={i18n.t('rooms.sync_volume')}>
              <button
                type="button"
                class="icon-btn small"
                aria-label={i18n.t('player.volume')}
                onclick={() => roomSync.toggleLocalMute()}
              >
                {#if roomSync.localRoomAudioMuted}
                  <VolumeX size={18} aria-hidden="true" />
                {:else}
                  <Volume2 size={18} aria-hidden="true" />
                {/if}
              </button>
              <input
                type="range"
                min="0"
                max="100"
                aria-label={i18n.t('player.volume')}
                disabled={!canControlPlayback}
                value={playback?.volume ?? 80}
                oninput={(e) => roomSync.setVolume(Number((e.target as HTMLInputElement).value))}
              />
            </div>
          {:else}
            <div class="volume-control" title={i18n.t('rooms.sync_volume_desc')}>
              <button
                type="button"
                class="icon-btn small"
                aria-label={i18n.t('player.volume')}
                onclick={() => roomSync.toggleLocalMute()}
              >
                {#if roomSync.localRoomAudioMuted}
                  <VolumeX size={18} aria-hidden="true" />
                {:else}
                  <Headphones size={18} aria-hidden="true" />
                {/if}
              </button>
              <input
                type="range"
                min="0"
                max="100"
                aria-label={i18n.t('player.volume')}
                value={roomSync.localHeadphoneVolume}
                oninput={(e) => roomSync.setLocalVolume(Number((e.target as HTMLInputElement).value))}
              />
            </div>
          {/if}
        </div>
      </div>

      {#if !inlineQrCollapsed}
        <aside class="hero-qr-dock" data-testid="room-hero-qr-dock" aria-label={qrInviteHeadline}>
          <button
            type="button"
            class="hero-qr-pad hover-scale press"
            data-testid="room-hero-qr-pad"
            onclick={openQrModal}
            title={i18n.t('rooms.share_qr')}
            aria-label={i18n.t('rooms.share_qr')}
          >
            {#if inlineQrLoading && !inlineQrSvg}
              <Loader2 size={24} class="room-qr-spinner" aria-hidden="true" />
            {:else if inlineQrSvg}
              {@html sanitizeQrSvg(inlineQrSvg)}
            {:else}
              <QrCode size={40} aria-hidden="true" />
            {/if}
          </button>

          <div class="hero-qr-copy">
            <div class="hero-qr-headline">{qrInviteHeadline}</div>
            <div class="hero-qr-sub">{i18n.t('rooms.qr_hero_subhint')}</div>
            <div class="hero-qr-meta-row">
              <span class="hero-qr-live-pill">
                <span class="hero-qr-live-dot" aria-hidden="true"></span>
                {i18n.t('rooms.member_count', { count: members.length })}
              </span>
              {#if inlineQrIsLoopback}
                <span class="hero-qr-lan-pill" title={i18n.t('rooms.qr_lan_hint')}>
                  <AlertTriangle size={11} aria-hidden="true" />
                  {i18n.t('rooms.qr_localhost_badge')}
                </span>
              {/if}
            </div>
            <div class="hero-qr-actions">
              <button
                type="button"
                class="hero-qr-tv-btn hover-lift press"
                data-testid="room-tv-mode-btn"
                onclick={openTvMode}
              >
                <Tv size={13} aria-hidden="true" />
                <span>{i18n.t('rooms.tv_mode')}</span>
              </button>
              <button
                type="button"
                class="hero-qr-collapse-btn press"
                data-testid="room-hero-qr-collapse-btn"
                onclick={toggleInlineQrCollapsed}
                title={i18n.t('rooms.qr_hide_dock')}
                aria-label={i18n.t('rooms.qr_hide_dock')}
              >
                <EyeOff size={13} aria-hidden="true" />
              </button>
            </div>
          </div>
        </aside>
      {:else}
        <button
          type="button"
          class="hero-qr-collapsed-chip hover-lift press"
          data-testid="room-hero-qr-expand-btn"
          onclick={toggleInlineQrCollapsed}
          title={i18n.t('rooms.qr_show_dock')}
        >
          <QrCode size={16} aria-hidden="true" />
          <span>{i18n.t('rooms.qr_show_dock')}</span>
        </button>
      {/if}
    </div>

    <!-- Owner Controls Bar -->
    {#if isOwner}
      <div class="owner-controls-bar glass">
        {#if authState.loaded && authState.canWrite && !isGuestMode()}
          <label class="control-toggle" title={i18n.t('rooms.pin_room_desc')}>
            <Pin size={15} aria-hidden="true" />
            <span>{i18n.t('rooms.pin_room')}</span>
            <span class="toggle-switch">
              <input
                type="checkbox"
                role="switch"
                checked={!!currentRoom.meta.is_pinned}
                onchange={(e) => handleTogglePinned((e.target as HTMLInputElement).checked)}
              />
              <span class="toggle-slider"></span>
            </span>
          </label>
        {/if}

        <div class="control-group">
          <span class="control-label">{i18n.t('rooms.repeat_mode')}:</span>
          <div class="segmented-control compact" role="group" aria-label={i18n.t('rooms.repeat_mode')}>
            <button
              type="button"
              class:active={(currentRoom.meta.repeat_mode || 'off') === 'off'}
              onclick={() => handleRepeatMode('off')}
            >
              {i18n.t('rooms.repeat_off')}
            </button>
            <button
              type="button"
              class:active={currentRoom.meta.repeat_mode === 'all'}
              onclick={() => handleRepeatMode('all')}
            >
              {i18n.t('rooms.repeat_all')}
            </button>
            <button
              type="button"
              class:active={currentRoom.meta.repeat_mode === 'one'}
              onclick={() => handleRepeatMode('one')}
            >
              {i18n.t('rooms.repeat_one')}
            </button>
          </div>
        </div>

        <label class="control-toggle" title={i18n.t('rooms.sync_volume_desc')}>
          <Volume2 size={15} aria-hidden="true" />
          <span>{i18n.t('rooms.sync_volume')}</span>
          <span class="toggle-switch">
            <input
              type="checkbox"
              role="switch"
              checked={!!currentRoom.meta.sync_volume}
              onchange={(e) => handleToggleSyncVolume((e.target as HTMLInputElement).checked)}
            />
            <span class="toggle-slider"></span>
          </span>
        </label>

        <label class="control-toggle" title={i18n.t('rooms.auto_play_queue_desc')}>
          <Play size={15} aria-hidden="true" />
          <span>{i18n.t('rooms.auto_play_queue')}</span>
          <span class="toggle-switch">
            <input
              type="checkbox"
              role="switch"
              data-testid="room-autoplay-queue-toggle"
              checked={!!currentRoom.meta.auto_play_queue}
              onchange={(e) => handleToggleAutoPlayQueue((e.target as HTMLInputElement).checked)}
            />
            <span class="toggle-slider"></span>
          </span>
        </label>

        <div class="owner-actions-row">
          {#if authState.loaded && authState.canWrite && !isGuestMode()}
            <button type="button" class="btn-secondary small hover-lift press" onclick={() => (showSavePlaylistModal = true)}>
              <Bookmark size={14} />
              {i18n.t('rooms.save_as_playlist')}
            </button>
          {/if}
          <button type="button" class="btn-secondary small hover-lift press" onclick={handleSavePreset}>
            <Save size={14} />
            {i18n.t('rooms.save_as_preset')}
          </button>
        </div>
      </div>
    {/if}

    <!-- Tabs Header -->
    <div class="tabs-bar glass">
      <button
        class="tab-btn"
        class:active={activeTab === 'queue'}
        onclick={() => (activeTab = 'queue')}
      >
        {i18n.t('rooms.queue')} ({queue.length})
      </button>
      <button
        class="tab-btn"
        class:active={activeTab === 'requests'}
        onclick={() => (activeTab = 'requests')}
      >
        {i18n.t('rooms.requests')}
        {#if pendingRequestsCount > 0}
          <span class="tab-badge">{pendingRequestsCount}</span>
        {/if}
      </button>
      <button
        class="tab-btn"
        class:active={activeTab === 'members'}
        onclick={() => (activeTab = 'members')}
      >
        {i18n.t('rooms.members')} ({members.length})
      </button>
    </div>

    <!-- Tab 1: Queue -->
    {#if activeTab === 'queue'}
      <div class="queue-section fade-in">
        <div class="section-actions">
          {#if canAddToQueue}
            <button class="btn-primary hover-lift press" onclick={openAddTrackModal}>
              <Plus size={16} />
              {i18n.t('rooms.add_to_queue')}
            </button>
          {/if}
          {#if isDJ}
            <button class="btn-secondary hover-lift press" onclick={openAddPlaylistModal}>
              <PlusCircle size={16} />
              {i18n.t('rooms.add_playlist')}
            </button>
            {#if queue.length > 0}
              <button class="btn-secondary hover-lift press" onclick={() => roomSync.clearQueue()}>
                <Trash2 size={16} />
                {i18n.t('rooms.clear_queue')}
              </button>
            {/if}
          {/if}
        </div>

        {#if queue.length === 0}
          <div class="empty-state">
            <Music size={44} />
            <p>{i18n.t('rooms.empty_queue')}</p>
          </div>
        {:else}
          <div class="queue-list">
            {#each queue as entry, index (entry.id + '-' + index)}
              <div
                class="queue-item hover-lift"
                class:draggable={canControlPlayback}
                class:dragging={draggedIndex === index}
                class:drag-over={dragOverIndex === index && draggedIndex !== null && draggedIndex !== index}
                onpointerdown={(e) => onQueuePointerDown(e, index)}
                onpointermove={onQueuePointerMove}
                onpointerup={(e) => finishQueuePointerDrag(e, true)}
                onpointercancel={(e) => finishQueuePointerDrag(e, false)}
                role="listitem"
              >
                {#if canControlPlayback}
                  <div class="drag-handle" aria-hidden="true"><GripVertical size={16} aria-hidden="true" /></div>
                {/if}
                <span class="index">{index + 1}</span>

                <div class="track-cover">
                  {#if covers.usable(resolveCoverUrl(entry.cover_url))}
                    <img
                      src={covers.usable(resolveCoverUrl(entry.cover_url))}
                      alt=""
                      loading="lazy"
                      decoding="async"
                      onerror={covers.handleError}
                    />
                  {:else}
                    <div class="placeholder"><Music size={16} aria-hidden="true" /></div>
                  {/if}
                </div>

                <div class="track-details">
                  <span class="title">{entry.title}</span>
                  <span class="artist">{entry.artist}</span>
                  {#if entry.note?.trim()}
                    <span class="queue-item-note" data-testid="room-queue-item-note">
                      <MessageSquareQuote size={12} aria-hidden="true" />
                      <span>“{entry.note.trim()}”</span>
                    </span>
                  {/if}
                </div>

                {#if entry.requester_name || entry.added_by}
                  <span class="added-by">{i18n.t('rooms.added_by', { name: entry.requester_name || entry.added_by })}</span>
                {/if}

                <span class="duration">{formatDuration(entry.duration)}</span>

                {#if canControlPlayback}
                  <div class="item-actions">
                    <button
                      type="button"
                      class="icon-btn small btn-icon-sm"
                      disabled={index === 0}
                      aria-label={i18n.t('settings.move_up')}
                      onclick={() => roomSync.reorderQueue(index, index - 1)}
                    >
                      <ArrowUp size={14} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      class="icon-btn small btn-icon-sm"
                      disabled={index === queue.length - 1}
                      aria-label={i18n.t('settings.move_down')}
                      onclick={() => roomSync.reorderQueue(index, index + 1)}
                    >
                      <ArrowDown size={14} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      class="icon-btn small btn-icon-sm danger"
                      aria-label={i18n.t('common.delete')}
                      onclick={() => roomSync.removeFromQueue(index)}
                    >
                      <Minus size={14} aria-hidden="true" />
                    </button>
                  </div>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>

    <!-- Tab 2: Requests -->
    {:else if activeTab === 'requests'}
      <div class="requests-section fade-in">
        <div class="section-actions">
          <button
            class="btn-primary hover-lift press"
            disabled={currentRoom.meta.request_policy === 'off' && !isDJ}
            onclick={openRequestSongModal}
          >
            <Plus size={16} />
            {i18n.t('rooms.request_song')}
          </button>
          {#if isDJ}
            <div class="policy-wrapper">
              <span class="policy-label">{i18n.t('rooms.request_policy')}:</span>
              <OmniSelect
                size="sm"
                minMenuWidth={190}
                ariaLabel={i18n.t('rooms.request_policy')}
                value={currentRoom.meta.request_policy || 'approval'}
                options={requestPolicyOptions}
                onchange={(v) => handlePolicyChange(v as RoomRequestPolicy)}
                testId="room-policy-select"
              />
            </div>
          {/if}
        </div>

        {#if requests.length === 0}
          <div class="empty-state">
            <Music size={44} />
            <p>{i18n.t('rooms.no_requests')}</p>
          </div>
        {:else}
          <div class="requests-list">
            {#each requests as req (req.id)}
              {@const isPending = !req.status || req.status === 'pending'}
              <div
                class="request-item glass hover-lift"
                class:approved={req.status === 'approved'}
                class:rejected={req.status === 'rejected'}
              >
                <div class="track-cover">
                  {#if covers.usable(resolveCoverUrl(req.cover_url))}
                    <img
                      src={covers.usable(resolveCoverUrl(req.cover_url))}
                      alt=""
                      loading="lazy"
                      decoding="async"
                      onerror={covers.handleError}
                    />
                  {:else}
                    <div class="placeholder"><Music size={16} aria-hidden="true" /></div>
                  {/if}
                </div>

                <div class="track-details">
                  <span class="title">{req.title || req.track_id}</span>
                  <span class="artist">{req.artist || ''}</span>
                  <div class="request-sub">
                    <span class="requester">{i18n.t('rooms.requested_by', { name: req.requester_name || req.requested_by })}</span>
                    {#if req.note}
                      <span class="request-note">"{req.note}"</span>
                    {/if}
                  </div>
                </div>

                <div class="request-actions">
                  {#if isPending}
                    <button
                      type="button"
                      class="upvote-btn hover-scale press"
                      class:upvoted={req.upvotes?.includes(selfDeviceId)}
                      onclick={() => handleVote(req.id)}
                      title={i18n.t('rooms.upvote')}
                      aria-label={i18n.t('rooms.upvote')}
                    >
                      <Heart size={16} fill={req.upvotes?.includes(selfDeviceId) ? 'currentColor' : 'none'} aria-hidden="true" />
                      <span>{req.upvotes?.length || 0}</span>
                    </button>

                    {#if req.requested_by === selfDeviceId}
                      <button
                        type="button"
                        class="icon-btn small btn-icon-sm danger hover-scale press"
                        onclick={() => handleRemoveOwnRequest(req.id)}
                        title={i18n.t('rooms.cancel_request')}
                        aria-label={i18n.t('rooms.cancel_request')}
                      >
                        <X size={16} aria-hidden="true" />
                      </button>
                    {/if}

                    {#if isDJ}
                      <button
                        type="button"
                        class="btn-secondary small hover-lift press"
                        onclick={() => handleApproveRequest(req.id, 'play_next')}
                        title={i18n.t('rooms.approve_play_next')}
                      >
                        {i18n.t('rooms.approve_play_next')}
                      </button>
                      <button
                        type="button"
                        class="btn-secondary small hover-lift press"
                        onclick={() => handleApproveRequest(req.id, 'add_last')}
                        title={i18n.t('rooms.approve_add_last')}
                      >
                        {i18n.t('rooms.approve_add_last')}
                      </button>
                      {#if authState.loaded && authState.canWrite && !isGuestMode()}
                        <button
                          type="button"
                          class="btn-secondary small btn-icon-sm hover-lift press"
                          onclick={() => openApproveAndSaveModal(req.id)}
                          title={i18n.t('rooms.approve_and_save_playlist')}
                          aria-label={i18n.t('rooms.approve_and_save_playlist')}
                        >
                          <Bookmark size={14} aria-hidden="true" />
                        </button>
                      {/if}
                      <button
                        type="button"
                        class="icon-btn small btn-icon-sm danger hover-scale press"
                        onclick={() => handleRejectRequest(req.id)}
                        title={i18n.t('rooms.reject_request')}
                        aria-label={i18n.t('rooms.reject_request')}
                      >
                        <X size={16} aria-hidden="true" />
                      </button>
                    {/if}
                  {:else}
                    <span
                      class="request-status-tag"
                      class:approved={req.status === 'approved'}
                      class:rejected={req.status === 'rejected'}
                    >
                      {req.status === 'approved' ? i18n.t('rooms.request_approved') : i18n.t('rooms.request_rejected')}
                    </span>
                  {/if}
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </div>

    <!-- Tab 3: Members -->
    {:else if activeTab === 'members'}
      <div class="members-section fade-in">
        <div class="members-grid">
          {#each members as member (member.device_id)}
            <div class="member-card glass">
              <div class="member-avatar">
                <User size={24} aria-hidden="true" />
              </div>
              <div class="member-info">
                <span class="device-name">{member.device_name}</span>
                <span class="role-badge role-{member.role} {member.role}">
                  {#if member.role === 'owner'}
                    <Crown size={12} aria-hidden="true" /> {i18n.t('rooms.owner')}
                  {:else if member.role === 'dj'}
                    <Headphones size={12} aria-hidden="true" /> {i18n.t('rooms.dj')}
                  {:else}
                    <Users size={12} aria-hidden="true" /> {i18n.t('rooms.listener')}
                  {/if}
                </span>
              </div>

              {#if isOwner && member.device_id !== selfDeviceId}
                <div class="member-actions">
                  {#if member.role !== 'owner'}
                    <button
                      type="button"
                      class="btn-secondary small"
                      onclick={() => toggleDJRole(member)}
                    >
                      {member.role === 'dj' ? i18n.t('rooms.remove_dj') : i18n.t('rooms.set_dj')}
                    </button>
                    <button
                      type="button"
                      class="btn-secondary small transfer-btn hover-lift press"
                      onclick={() => handleTransferHost(member)}
                      title={i18n.t('rooms.transfer_host')}
                    >
                      <Crown size={13} aria-hidden="true" /> {i18n.t('rooms.transfer_host')}
                    </button>
                    <button
                      type="button"
                      class="icon-btn small btn-icon-sm danger"
                      title={i18n.t('rooms.kick')}
                      aria-label={i18n.t('rooms.kick')}
                      onclick={() => handleKick(member)}
                    >
                      <UserX size={16} aria-hidden="true" />
                    </button>
                  {/if}
                </div>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    {/if}

    <!-- Modal: Add Track to Queue -->
    {#if showAddTrackModal}
      <div
        use:portalToBody
        class="modal-backdrop fade-in"
        role="dialog"
        aria-modal="true"
        aria-labelledby="room-add-track-modal-title"
        tabindex="-1"
        onclick={(e) => { if (e.target === e.currentTarget) showAddTrackModal = false }}
        onkeydown={(e) => { if (e.key === 'Escape') showAddTrackModal = false }}
      >
        <div class="modal-content pop-in track-picker-modal">
          <div class="modal-head">
            <h2 id="room-add-track-modal-title">{i18n.t('rooms.add_to_queue')}</h2>
            <button
              type="button"
              class="icon-btn"
              aria-label={i18n.t('common.close')}
              onclick={() => (showAddTrackModal = false)}
            >
              <X size={20} aria-hidden="true" />
            </button>
          </div>

          <div class="picker-source-pills" role="group" aria-label={i18n.t('search.source_label')}>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'both'}
              aria-pressed={pickerSource === 'both'}
              data-testid="room-picker-source-both"
              onclick={() => (pickerSource = 'both')}
            >
              <Layers size={14} aria-hidden="true" />
              {i18n.t('search.source_both')}
            </button>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'library'}
              aria-pressed={pickerSource === 'library'}
              data-testid="room-picker-source-library"
              onclick={() => (pickerSource = 'library')}
            >
              <HardDrive size={14} aria-hidden="true" />
              {i18n.t('search.source_library')}
            </button>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'youtube'}
              aria-pressed={pickerSource === 'youtube'}
              data-testid="room-picker-source-youtube"
              onclick={() => (pickerSource = 'youtube')}
            >
              <Cloud size={14} aria-hidden="true" />
              {i18n.t('search.source_youtube')}
            </button>
          </div>

          <div class="search-box">
            <label class="visually-hidden" for="room-add-track-search-input">
              {i18n.t('rooms.search_tracks_both_placeholder')}
            </label>
            <Search size={18} aria-hidden="true" />
            <input
              id="room-add-track-search-input"
              data-testid="room-add-track-search-input"
              type="text"
              autocorrect="off"
              autocapitalize="off"
              spellcheck="false"
              placeholder={i18n.t('rooms.search_tracks_both_placeholder')}
              bind:value={trackSearchQuery}
              oncompositionstart={() => (isComposingSearch = true)}
              oncompositionend={() => (isComposingSearch = false)}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return
                if (e.key === 'Enter') {
                  e.preventDefault()
                  isComposingSearch = false
                  retryRemoteSearch()
                }
              }}
            />
            {#if trackSearchQuery}
              <button
                type="button"
                class="picker-clear-btn"
                aria-label={i18n.t('common.close')}
                onclick={() => {
                  isComposingSearch = false
                  remoteSearchError = ''
                  trackSearchQuery = ''
                }}
              >
                <X size={15} aria-hidden="true" />
              </button>
            {/if}
          </div>

          {#if searchingRemote}
            <div class="picker-searching-banner" data-testid="room-picker-searching">
              <span class="spin-icon"><Loader2 size={14} aria-hidden="true" /></span>
              <span>{i18n.t('rooms.searching_youtube')}</span>
            </div>
          {:else if remoteSearchError}
            <div class="picker-error-banner" role="alert" data-testid="room-picker-error">
              <AlertTriangle size={14} aria-hidden="true" />
              <span>{i18n.t('rooms.youtube_search_failed')}</span>
              <button
                type="button"
                class="btn-secondary picker-retry-btn"
                data-testid="room-picker-retry"
                onclick={retryRemoteSearch}
              >
                {i18n.t('common.retry')}
              </button>
            </div>
          {/if}

          <div class="picker-list">
            {#if loadingLibrary && pickerTracks.length === 0}
              <div class="loading">{i18n.t('rooms.connecting')}</div>
            {:else if pickerTracks.length === 0 && !searchingRemote && !remoteSearchError}
              <div class="empty-state picker-empty">{i18n.t('rooms.no_matching_tracks')}</div>
            {:else}
              {#each pickerTracks as trk (trk.id)}
                <div class="picker-row">
                  <div class="picker-track-main">
                    {#if covers.usable(trk.cover)}
                      <img
                        src={covers.usable(trk.cover)}
                        alt=""
                        class="picker-cover"
                        loading="lazy"
                        decoding="async"
                        onerror={covers.handleError}
                      />
                    {:else}
                      <div class="picker-cover picker-cover-placeholder">
                        <Music size={16} aria-hidden="true" />
                      </div>
                    {/if}
                    <div class="track-details">
                      <span class="title">{trk.title}</span>
                      <span class="picker-meta-row">
                        <span class="picker-source-badge" class:youtube={isStreamTrack(trk)}>
                          {#if isStreamTrack(trk)}
                            <Cloud size={11} aria-hidden="true" /> YouTube
                          {:else}
                            <HardDrive size={11} aria-hidden="true" /> {i18n.t('search.source_library')}
                          {/if}
                        </span>
                        <span class="artist">{trk.artist}</span>
                        {#if trk.duration && trk.duration !== '0:00'}
                          <span class="picker-duration">· {trk.duration}</span>
                        {/if}
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn-primary small"
                    disabled={submittingTrackId === trk.id}
                    onclick={() => addTrackToQueue(trk)}
                  >
                    <Plus size={14} aria-hidden="true" />
                    {i18n.t('rooms.add_to_queue')}
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </div>
      </div>
    {/if}

    <!-- Modal: Add Playlist to Queue -->
    {#if showAddPlaylistModal}
      <div
        use:portalToBody
        class="modal-backdrop fade-in"
        role="dialog"
        aria-modal="true"
        aria-labelledby="room-add-playlist-modal-title"
        tabindex="-1"
        onclick={(e) => { if (e.target === e.currentTarget) showAddPlaylistModal = false }}
        onkeydown={(e) => { if (e.key === 'Escape') showAddPlaylistModal = false }}
      >
        <div class="modal-content pop-in playlist-picker-modal">
          <div class="modal-head">
            <h2 id="room-add-playlist-modal-title">{i18n.t('rooms.add_playlist')}</h2>
            <button
              type="button"
              class="icon-btn"
              aria-label={i18n.t('common.close')}
              onclick={() => (showAddPlaylistModal = false)}
            >
              <X size={20} aria-hidden="true" />
            </button>
          </div>

          <div class="picker-list">
            {#each libraryPlaylists as pl}
              <div class="picker-row">
                <span class="title">{pl.name}</span>
                <button type="button" class="btn-primary small" onclick={() => addPlaylistToQueue(pl.id)}>
                  <Plus size={14} aria-hidden="true" />
                  {i18n.t('rooms.add_playlist')}
                </button>
              </div>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    <!-- Modal: Request Song -->
    {#if showRequestSongModal}
      <div
        use:portalToBody
        class="modal-backdrop fade-in"
        role="dialog"
        aria-modal="true"
        aria-labelledby="room-request-song-modal-title"
        tabindex="-1"
        onclick={(e) => { if (e.target === e.currentTarget) showRequestSongModal = false }}
        onkeydown={(e) => { if (e.key === 'Escape') showRequestSongModal = false }}
      >
        <div class="modal-content pop-in track-picker-modal">
          <div class="modal-head">
            <h2 id="room-request-song-modal-title">{i18n.t('rooms.request_song')}</h2>
            <button
              type="button"
              class="icon-btn"
              aria-label={i18n.t('common.close')}
              onclick={() => (showRequestSongModal = false)}
            >
              <X size={20} aria-hidden="true" />
            </button>
          </div>

          <div class="picker-source-pills" role="group" aria-label={i18n.t('search.source_label')}>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'both'}
              aria-pressed={pickerSource === 'both'}
              data-testid="room-request-source-both"
              onclick={() => (pickerSource = 'both')}
            >
              <Layers size={14} aria-hidden="true" />
              {i18n.t('search.source_both')}
            </button>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'library'}
              aria-pressed={pickerSource === 'library'}
              data-testid="room-request-source-library"
              onclick={() => (pickerSource = 'library')}
            >
              <HardDrive size={14} aria-hidden="true" />
              {i18n.t('search.source_library')}
            </button>
            <button
              type="button"
              class="filter-pill"
              class:active={pickerSource === 'youtube'}
              aria-pressed={pickerSource === 'youtube'}
              data-testid="room-request-source-youtube"
              onclick={() => (pickerSource = 'youtube')}
            >
              <Cloud size={14} aria-hidden="true" />
              {i18n.t('search.source_youtube')}
            </button>
          </div>

          <div class="search-box">
            <label class="visually-hidden" for="room-request-song-search-input">
              {i18n.t('rooms.search_tracks_both_placeholder')}
            </label>
            <Search size={18} aria-hidden="true" />
            <input
              id="room-request-song-search-input"
              data-testid="room-request-song-search-input"
              type="text"
              autocorrect="off"
              autocapitalize="off"
              spellcheck="false"
              placeholder={i18n.t('rooms.search_tracks_both_placeholder')}
              bind:value={trackSearchQuery}
              oncompositionstart={() => (isComposingSearch = true)}
              oncompositionend={() => (isComposingSearch = false)}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return
                if (e.key === 'Enter') {
                  e.preventDefault()
                  isComposingSearch = false
                  retryRemoteSearch()
                }
              }}
            />
            {#if trackSearchQuery}
              <button
                type="button"
                class="picker-clear-btn"
                aria-label={i18n.t('common.close')}
                onclick={() => {
                  isComposingSearch = false
                  remoteSearchError = ''
                  trackSearchQuery = ''
                }}
              >
                <X size={15} aria-hidden="true" />
              </button>
            {/if}
          </div>

          <div class="form-group">
            <label for="request-note-input" class="form-label">{i18n.t('rooms.request_note')}</label>
            <input
              id="request-note-input"
              type="text"
              class="form-input"
              placeholder={i18n.t('rooms.request_note_placeholder')}
              bind:value={requestSongNote}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return
                if (e.key === 'Enter') {
                  e.preventDefault()
                }
              }}
            />
          </div>

          {#if searchingRemote}
            <div class="picker-searching-banner" data-testid="room-request-searching">
              <span class="spin-icon"><Loader2 size={14} aria-hidden="true" /></span>
              <span>{i18n.t('rooms.searching_youtube')}</span>
            </div>
          {:else if remoteSearchError}
            <div class="picker-error-banner" role="alert" data-testid="room-request-error">
              <AlertTriangle size={14} aria-hidden="true" />
              <span>{i18n.t('rooms.youtube_search_failed')}</span>
              <button
                type="button"
                class="btn-secondary picker-retry-btn"
                data-testid="room-request-retry"
                onclick={retryRemoteSearch}
              >
                {i18n.t('common.retry')}
              </button>
            </div>
          {/if}

          <div class="picker-list">
            {#if loadingLibrary && pickerTracks.length === 0}
              <div class="loading">{i18n.t('rooms.connecting')}</div>
            {:else if pickerTracks.length === 0 && !searchingRemote && !remoteSearchError}
              <div class="empty-state picker-empty">{i18n.t('rooms.no_matching_tracks')}</div>
            {:else}
              {#each pickerTracks as trk (trk.id)}
                <div class="picker-row">
                  <div class="picker-track-main">
                    {#if covers.usable(trk.cover)}
                      <img
                        src={covers.usable(trk.cover)}
                        alt=""
                        class="picker-cover"
                        loading="lazy"
                        decoding="async"
                        onerror={covers.handleError}
                      />
                    {:else}
                      <div class="picker-cover picker-cover-placeholder">
                        <Music size={16} aria-hidden="true" />
                      </div>
                    {/if}
                    <div class="track-details">
                      <span class="title">{trk.title}</span>
                      <span class="picker-meta-row">
                        <span class="picker-source-badge" class:youtube={isStreamTrack(trk)}>
                          {#if isStreamTrack(trk)}
                            <Cloud size={11} aria-hidden="true" /> YouTube
                          {:else}
                            <HardDrive size={11} aria-hidden="true" /> {i18n.t('search.source_library')}
                          {/if}
                        </span>
                        <span class="artist">{trk.artist}</span>
                        {#if trk.duration && trk.duration !== '0:00'}
                          <span class="picker-duration">· {trk.duration}</span>
                        {/if}
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn-primary small"
                    disabled={submittingTrackId === trk.id}
                    onclick={() => handleRequestSong(trk)}
                  >
                    <Plus size={14} aria-hidden="true" />
                    {i18n.t('rooms.request_song')}
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </div>
      </div>
    {/if}

    <!-- Modal: Save Room as Playlist -->
    {#if showSavePlaylistModal}
      <div
        use:portalToBody
        class="modal-backdrop fade-in"
        role="dialog"
        aria-modal="true"
        aria-labelledby="room-save-playlist-modal-title"
        tabindex="-1"
        onclick={(e) => { if (e.target === e.currentTarget) showSavePlaylistModal = false }}
        onkeydown={(e) => { if (e.key === 'Escape') showSavePlaylistModal = false }}
      >
        <div class="modal-content pop-in small-modal">
          <div class="modal-head">
            <h2 id="room-save-playlist-modal-title">{i18n.t('rooms.save_as_playlist')}</h2>
            <button
              type="button"
              class="icon-btn"
              aria-label={i18n.t('common.close')}
              onclick={() => (showSavePlaylistModal = false)}
            >
              <X size={20} aria-hidden="true" />
            </button>
          </div>

          <div class="form-group">
            <label for="playlist-name-input" class="form-label">{i18n.t('rooms.playlist_name')}</label>
            <input
              id="playlist-name-input"
              type="text"
              class="form-input"
              placeholder={currentRoom?.meta.name || ''}
              bind:value={savePlaylistName}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return
                if (e.key === 'Enter') {
                  e.preventDefault()
                  handleSavePlaylistSubmit()
                } else if (e.key === 'Escape') {
                  e.preventDefault()
                  showSavePlaylistModal = false
                }
              }}
            />
          </div>

          <div class="modal-actions">
            <button type="button" class="btn-secondary" onclick={() => (showSavePlaylistModal = false)}>
              {i18n.t('common.cancel')}
            </button>
            <button
              type="button"
              class="btn-primary hover-lift press"
              disabled={!savePlaylistName.trim()}
              onclick={handleSavePlaylistSubmit}
            >
              {i18n.t('common.save')}
            </button>
          </div>
        </div>
      </div>
    {/if}

    <!-- Modal: Approve & Save to Playlist -->
    {#if showApproveAndSaveModal}
      <div
        use:portalToBody
        class="modal-backdrop fade-in"
        role="dialog"
        aria-modal="true"
        aria-labelledby="room-approve-playlist-modal-title"
        tabindex="-1"
        onclick={(e) => { if (e.target === e.currentTarget) showApproveAndSaveModal = false }}
        onkeydown={(e) => { if (e.key === 'Escape') showApproveAndSaveModal = false }}
      >
        <div class="modal-content pop-in playlist-picker-modal">
          <div class="modal-head">
            <h2 id="room-approve-playlist-modal-title">{i18n.t('rooms.approve_and_save_playlist')}</h2>
            <button
              type="button"
              class="icon-btn"
              aria-label={i18n.t('common.close')}
              onclick={() => (showApproveAndSaveModal = false)}
            >
              <X size={20} aria-hidden="true" />
            </button>
          </div>

          <div class="picker-list">
            {#if libraryPlaylists.length === 0}
              <div class="empty-state">
                <p>{i18n.t('main.no_playlists')}</p>
              </div>
            {:else}
              {#each libraryPlaylists as pl}
                <div class="picker-row">
                  <span class="title">{pl.name}</span>
                  <button type="button" class="btn-primary small" onclick={() => handleApproveWithPlaylist(pl.id)}>
                    <Check size={14} aria-hidden="true" />
                    {i18n.t('views.select')}
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </div>
      </div>
    {/if}

    <!-- Native Modal Dialog: Report Room -->
    <dialog
      bind:this={reportDialogEl}
      {...({ closedby: 'any' } as any)}
      aria-labelledby="report-room-dialog-title"
      class="report-room-dialog"
      data-testid="report-room-dialog"
      onpointerdown={handleReportDialogPointerDown}
      onpointerup={handleReportDialogPointerUp}
    >
      <div class="report-dialog-inner">
        <div class="modal-head">
          <h2 id="report-room-dialog-title">{i18n.t('rooms.report_room_title')}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label={i18n.t('common.close')}
            onclick={closeReportModal}
          >
            <X size={20} aria-hidden="true" />
          </button>
        </div>

        <form onsubmit={handleSubmitReport}>
          <div class="form-group">
            <label for="report-room-reason" class="form-label">{i18n.t('rooms.report_reason_label')}</label>
            <textarea
              id="report-room-reason"
              class="form-textarea report-textarea"
              rows={3}
              maxlength={300}
              required
              placeholder={i18n.t('rooms.report_reason_placeholder')}
              bind:value={reportReason}
            ></textarea>
          </div>

          <div class="modal-actions">
            <button type="button" class="btn-secondary" onclick={closeReportModal}>
              {i18n.t('common.cancel')}
            </button>
            <button
              type="submit"
              class="btn-danger hover-lift press"
              data-testid="submit-room-report-btn"
              disabled={reportSubmitting || !reportReason.trim()}
            >
              <Flag size={15} aria-hidden="true" />
              {i18n.t('rooms.report_submit')}
            </button>
          </div>
        </form>
      </div>
    </dialog>

    <!-- Native Modal Dialog: Edit Room Details (Owner / Café Admin) -->
    <dialog
      bind:this={editRoomDialogEl}
      {...({ closedby: 'any' } as any)}
      aria-labelledby="edit-room-dialog-title"
      class="edit-room-dialog"
      data-testid="edit-room-dialog"
      onpointerdown={handleEditDialogPointerDown}
      onpointerup={handleEditDialogPointerUp}
    >
      <div class="edit-dialog-inner">
        <div class="modal-head">
          <h2 id="edit-room-dialog-title">{i18n.t('rooms.edit_room_title')}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label={i18n.t('common.close')}
            onclick={closeEditRoomModal}
          >
            <X size={20} aria-hidden="true" />
          </button>
        </div>

        {#if editRoomError}
          <div class="edit-room-error" role="alert" aria-live="polite" data-testid="edit-room-error">
            <AlertTriangle size={16} aria-hidden="true" />
            <span>{editRoomError}</span>
          </div>
        {/if}

        <form onsubmit={handleEditRoomSubmit} novalidate>
          <div class="form-group">
            <label for="edit-room-name" class="form-label">{i18n.t('rooms.room_name')} *</label>
            <input
              id="edit-room-name"
              name="name"
              data-testid="edit-room-name-input"
              type="text"
              class="form-input"
              maxlength={80}
              required
              placeholder={i18n.t('rooms.room_name_placeholder')}
              bind:value={editRoomName}
              oninput={() => {
                if (editRoomError) editRoomError = ''
              }}
              onblur={validateEditRoomNameOnBlur}
            />
          </div>

          <div class="form-group">
            <label for="edit-room-desc" class="form-label">{i18n.t('rooms.room_desc')}</label>
            <textarea
              id="edit-room-desc"
              name="description"
              data-testid="edit-room-desc-input"
              class="form-textarea"
              rows={3}
              maxlength={300}
              placeholder={i18n.t('rooms.room_desc_placeholder')}
              bind:value={editRoomDesc}
            ></textarea>
          </div>

          <div class="edit-form-row">
            <div class="form-group">
              <span class="form-label">{i18n.t('rooms.public')} / {i18n.t('rooms.private')}</span>
              <div class="segmented-control">
                <button
                  type="button"
                  class:active={editRoomVisibility === 'public'}
                  onclick={() => {
                    editRoomVisibility = 'public'
                    if (editRoomError) editRoomError = ''
                  }}
                >
                  {i18n.t('rooms.public')}
                </button>
                <button
                  type="button"
                  class:active={editRoomVisibility === 'private'}
                  onclick={() => {
                    editRoomVisibility = 'private'
                    if (editRoomError) editRoomError = ''
                  }}
                >
                  <Lock size={14} aria-hidden="true" />
                  {i18n.t('rooms.private')}
                </button>
              </div>
            </div>

            <div class="form-group">
              <span class="form-label">{i18n.t('rooms.playback_mode')}</span>
              <div class="segmented-control">
                <button
                  type="button"
                  class:active={editRoomPlaybackMode === 'sync'}
                  onclick={() => (editRoomPlaybackMode = 'sync')}
                >
                  {i18n.t('rooms.sync_mode')}
                </button>
                <button
                  type="button"
                  class:active={editRoomPlaybackMode === 'jukebox'}
                  onclick={() => (editRoomPlaybackMode = 'jukebox')}
                >
                  {i18n.t('rooms.jukebox_mode')}
                </button>
              </div>
            </div>
          </div>

          {#if editRoomVisibility === 'private'}
            <div class="form-group">
              <label for="edit-room-pwd" class="form-label">
                {i18n.t('rooms.password')}
                {#if !currentRoom.meta.has_password}*{/if}
              </label>
              <input
                id="edit-room-pwd"
                name="password"
                data-testid="edit-room-password-input"
                type="password"
                autocomplete="new-password"
                class="form-input"
                placeholder={
                  currentRoom.meta.has_password
                    ? i18n.t('rooms.password_keep_placeholder')
                    : i18n.t('rooms.password_placeholder')
                }
                bind:value={editRoomPassword}
                oninput={() => {
                  if (editRoomError) editRoomError = ''
                }}
              />
            </div>
          {/if}

          <div class="edit-form-row">
            <div class="form-group">
              <label for="edit-room-max" class="form-label">{i18n.t('rooms.max_members')}</label>
              <input
                id="edit-room-max"
                name="max_members"
                type="number"
                min="0"
                max="100"
                class="form-input"
                placeholder={i18n.t('rooms.max_members_desc')}
                bind:value={editRoomMaxMembers}
              />
            </div>

            <div class="form-group">
              <label for="edit-room-cover" class="form-label">{i18n.t('rooms.cover_url')}</label>
              <input
                id="edit-room-cover"
                name="cover_url"
                type="url"
                autocorrect="off"
                autocapitalize="off"
                spellcheck="false"
                class="form-input"
                placeholder="https://..."
                bind:value={editRoomCoverUrl}
              />
            </div>
          </div>

          <div class="modal-actions">
            <button type="button" class="btn-secondary" onclick={closeEditRoomModal}>
              {i18n.t('common.cancel')}
            </button>
            <button
              type="submit"
              class="btn-primary hover-lift press"
              data-testid="edit-room-save-btn"
              disabled={editRoomSubmitting}
            >
              <Save size={15} aria-hidden="true" />
              {i18n.t('common.save')}
            </button>
          </div>
        </form>
      </div>
    </dialog>

    <!-- Native Modal Dialog: Room QR Code -->
    <dialog
      bind:this={qrDialogEl}
      {...({ closedby: 'any' } as any)}
      aria-labelledby="room-qr-dialog-title"
      class="room-qr-dialog"
      data-testid="room-qr-dialog"
      onpointerdown={handleQrDialogPointerDown}
      onpointerup={handleQrDialogPointerUp}
    >
      <div class="room-qr-dialog-inner">
        <div class="modal-head">
          <h2 id="room-qr-dialog-title">{i18n.t('rooms.qr_modal_title')}</h2>
          <button
            type="button"
            class="icon-btn"
            aria-label={i18n.t('common.close')}
            onclick={closeQrModal}
          >
            <X size={20} aria-hidden="true" />
          </button>
        </div>

        <div class="room-qr-meta">
          <strong class="room-qr-name">{currentRoom.meta.name}</strong>
          <div class="room-qr-badges">
            <span class="badge {currentRoom.meta.playback_mode}">
              {currentRoom.meta.playback_mode === 'sync' ? i18n.t('rooms.sync_mode') : i18n.t('rooms.jukebox_mode')}
            </span>
            {#if currentRoom.meta.visibility === 'private'}
              <span class="badge private"><Lock size={12} aria-hidden="true" /> {i18n.t('rooms.private')}</span>
            {:else}
              <span class="badge public">{i18n.t('rooms.public')}</span>
            {/if}
          </div>
        </div>

        <div class="room-qr-stage" data-testid="room-qr-svg">
          {#if qrLoading}
            <Loader2 size={28} class="room-qr-spinner" aria-hidden="true" />
          {:else if qrError}
            <div class="room-qr-error" role="alert">
              <AlertTriangle size={20} aria-hidden="true" />
              <span>{qrError}</span>
            </div>
          {:else if qrSvg}
            {@html sanitizeQrSvg(qrSvg)}
          {/if}
        </div>

        <p class="room-qr-hint">{i18n.t('rooms.qr_scan_hint')}</p>

        {#if qrIsLoopback}
          <div class="room-qr-notice warning" role="status">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>{i18n.t('rooms.qr_lan_hint')}</span>
          </div>
        {/if}

        {#if currentRoom.meta.visibility === 'private'}
          <div class="room-qr-notice info">
            <Lock size={15} aria-hidden="true" />
            <span>{i18n.t('rooms.qr_private_hint')}</span>
          </div>
        {/if}

        {#if qrShareUrl}
          <code class="room-qr-url" data-testid="room-qr-url">{qrShareUrl}</code>
        {/if}

        <div class="modal-actions room-qr-actions">
          <button
            type="button"
            class="btn-secondary hover-lift press"
            data-testid="room-qr-tv-btn"
            onclick={openTvMode}
          >
            <Tv size={15} aria-hidden="true" />
            {i18n.t('rooms.tv_mode')}
          </button>
          <button
            type="button"
            class="btn-secondary hover-lift press"
            data-testid="room-qr-download-btn"
            disabled={!qrShareUrl || qrDownloading}
            onclick={downloadQrPng}
          >
            <Download size={15} aria-hidden="true" />
            {i18n.t('rooms.qr_download_png')}
          </button>
          <button
            type="button"
            class="btn-primary hover-lift press"
            data-testid="room-qr-copy-btn"
            disabled={!qrShareUrl}
            onclick={copyQrLink}
          >
            {#if qrCopied}
              <Check size={15} aria-hidden="true" />
              {i18n.t('rooms.link_copied')}
            {:else}
              <Copy size={15} aria-hidden="true" />
              {i18n.t('rooms.qr_copy_link')}
            {/if}
          </button>
        </div>
      </div>
    </dialog>

    <!-- Native Full-Screen Modal Dialog: Café / TV Display Mode -->
    <dialog
      bind:this={tvDialogEl}
      {...({ closedby: 'any' } as any)}
      aria-labelledby="room-tv-dialog-title"
      class="room-tv-dialog"
      data-testid="room-tv-dialog"
      onclose={handleTvDialogClose}
    >
      <div class="tv-shell">
        {#if covers.usable(resolveCoverUrl(track?.cover_url))}
          <div
            class="tv-backdrop-art"
            aria-hidden="true"
            style={`background-image: url("${covers.usable(resolveCoverUrl(track?.cover_url))}")`}
          ></div>
        {/if}

        <header class="tv-topbar">
          <div class="tv-room-heading">
            <h1 id="room-tv-dialog-title">{currentRoom.meta.name}</h1>
            <div class="badges">
              {#if currentRoom.meta.is_pinned}
                <span class="badge pinned-badge pin-badge">
                  <Pin size={12} aria-hidden="true" /> {i18n.t('rooms.pinned_badge')}
                </span>
              {/if}
              <span class="badge {currentRoom.meta.playback_mode}">
                {currentRoom.meta.playback_mode === 'sync' ? i18n.t('rooms.sync_mode') : i18n.t('rooms.jukebox_mode')}
              </span>
              {#if currentRoom.meta.visibility === 'private'}
                <span class="badge private"><Lock size={12} aria-hidden="true" /> {i18n.t('rooms.private')}</span>
              {:else}
                <span class="badge public">{i18n.t('rooms.public')}</span>
              {/if}
              <span class="badge count-badge">
                <span class="hero-qr-live-dot" aria-hidden="true"></span>
                {i18n.t('rooms.member_count', { count: members.length })}
              </span>
            </div>
          </div>

          <div class="tv-topbar-actions">
            <button
              type="button"
              class="btn-secondary hover-lift press"
              data-testid="room-tv-copy-btn"
              disabled={!tvQrShareUrl}
              onclick={copyTvLink}
            >
              {#if tvCopied}
                <Check size={16} aria-hidden="true" />
                {i18n.t('rooms.link_copied')}
              {:else}
                <Copy size={16} aria-hidden="true" />
                {i18n.t('rooms.qr_copy_link')}
              {/if}
            </button>
            <button
              type="button"
              class="icon-btn hover-scale press"
              onclick={toggleTvFullscreen}
              title={i18n.t('rooms.tv_mode')}
              aria-label={i18n.t('rooms.tv_mode')}
            >
              {#if tvIsFullscreen}
                <Minimize2 size={18} aria-hidden="true" />
              {:else}
                <Maximize2 size={18} aria-hidden="true" />
              {/if}
            </button>
            <button
              type="button"
              class="btn-secondary hover-lift press"
              data-testid="room-tv-close-btn"
              onclick={closeTvMode}
            >
              <X size={18} aria-hidden="true" />
              {i18n.t('rooms.tv_exit')}
            </button>
          </div>
        </header>

        <div class="tv-stage">
          <section class="tv-now-playing">
            <div class="tv-track-hero">
              <div class="tv-cover-frame" class:playing={isPlaying}>
                {#if covers.usable(resolveCoverUrl(track?.cover_url))}
                  <img
                    src={covers.usable(resolveCoverUrl(track?.cover_url))}
                    alt=""
                    class="tv-cover-img"
                    decoding="async"
                    onerror={covers.handleError}
                  />
                {:else}
                  <div class="tv-cover-img placeholder">
                    <Music size={72} aria-hidden="true" />
                  </div>
                {/if}
              </div>

              <div class="tv-track-meta">
                <div class="tv-status-pill">
                  <span class="pulse-dot" class:paused={!isPlaying}></span>
                  <span>
                    {isPlaying
                      ? i18n.t('rooms.syncing')
                      : track
                        ? i18n.t('player.pause')
                        : i18n.t('rooms.not_playing')}
                  </span>
                </div>
                <h2 class="tv-track-title">{track?.title || i18n.t('rooms.not_playing')}</h2>
                {#if track?.artist}
                  <p class="tv-track-artist">{track.artist}</p>
                {/if}
                {#if currentTrackNote}
                  <div class="tv-dedication-banner" data-testid="room-tv-now-playing-note">
                    <MessageSquareQuote size={20} aria-hidden="true" />
                    <div class="tv-dedication-copy">
                      {#if currentTrackRequester}
                        <span class="tv-dedication-from">
                          {i18n.t('rooms.dedication_from', { name: currentTrackRequester })}
                        </span>
                      {/if}
                      <p class="tv-dedication-text">“{currentTrackNote}”</p>
                    </div>
                  </div>
                {/if}
              </div>
            </div>

            <div class="tv-progress-wrap">
              <div class="tv-progress-track">
                <div class="tv-progress-fill" style={`width: ${progressPct}%`}></div>
              </div>
              <div class="tv-progress-times">
                <span>{formatDuration(displayPosition)}</span>
                <span>{formatDuration(duration)}</span>
              </div>
            </div>

            <div class="tv-up-next">
              <h3>{i18n.t('rooms.tv_up_next')}</h3>
              {#if tvUpNext.length > 0}
                <ol class="tv-next-list">
                  {#each tvUpNext as entry, idx (entry.id + '-' + idx)}
                    <li class="tv-next-item">
                      <span class="tv-next-index">{idx + 1}</span>
                      <div class="tv-next-info">
                        <strong>{entry.title}</strong>
                        <span>{entry.artist}</span>
                        {#if entry.note?.trim()}
                          <span class="tv-next-note" data-testid="room-tv-next-note">
                            <MessageSquareQuote size={13} aria-hidden="true" />
                            <span>
                              {entry.requester_name ? `${entry.requester_name}: ` : ''}“{entry.note.trim()}”
                            </span>
                          </span>
                        {/if}
                      </div>
                      <span class="tv-next-dur">{formatDuration(Number(entry.duration) || 0)}</span>
                    </li>
                  {/each}
                </ol>
              {:else}
                <p class="tv-empty-cta">{i18n.t('rooms.tv_empty_queue_cta')}</p>
              {/if}
            </div>
          </section>

          <aside class="tv-qr-poster" aria-label={qrInviteHeadline}>
            <div class="tv-qr-cta">
              <h2>{qrInviteHeadline}</h2>
              <p>
                <Smartphone size={16} aria-hidden="true" />
                <span>{i18n.t('rooms.qr_hero_subhint')}</span>
              </p>
            </div>

            <div class="tv-qr-stage" data-testid="room-tv-qr-svg">
              {#if tvQrLoading}
                <Loader2 size={36} class="room-qr-spinner" aria-hidden="true" />
              {:else if tvQrError}
                <div class="room-qr-error" role="alert">
                  <AlertTriangle size={24} aria-hidden="true" />
                  <span>{tvQrError}</span>
                </div>
              {:else if tvQrSvg}
                {@html sanitizeQrSvg(tvQrSvg)}
              {/if}
            </div>

            {#if tvQrIsLoopback}
              <div class="room-qr-notice warning" role="status">
                <AlertTriangle size={15} aria-hidden="true" />
                <span>{i18n.t('rooms.qr_lan_hint')}</span>
              </div>
            {/if}

            {#if currentRoom.meta.visibility === 'private'}
              <div class="room-qr-notice info">
                <Lock size={15} aria-hidden="true" />
                <span>{i18n.t('rooms.qr_private_hint')}</span>
              </div>
            {/if}

            {#if tvQrShareUrl}
              <code class="tv-qr-url" data-testid="room-tv-qr-url">{tvQrShareUrl}</code>
            {/if}
          </aside>
        </div>
      </div>
    </dialog>
  </div>
{/if}

<style>
  dialog:modal {
    overscroll-behavior: contain;
  }

  dialog::backdrop {
    overflow: hidden;
    overscroll-behavior: contain;
    background: rgba(0, 0, 0, 0.65);
    backdrop-filter: blur(8px);
  }

  .report-room-dialog,
  .edit-room-dialog,
  .room-qr-dialog {
    margin: auto;
    border: 1px solid var(--glass-border-strong);
    border-radius: 18px;
    padding: 0;
    inline-size: min(440px, calc(100% - 32px));
    max-inline-size: none;
    max-height: calc(100vh - 32px);
    max-block-size: calc(100dvh - 32px);
    overflow-y: auto;
    overscroll-behavior: contain;
    color: var(--text-h);
    background: rgba(20, 22, 28, 0.97);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.6);
  }

  .edit-room-dialog {
    inline-size: min(520px, calc(100% - 32px));
  }

  .room-qr-dialog {
    inline-size: min(420px, calc(100% - 32px));
  }

  .report-dialog-inner,
  .edit-dialog-inner,
  .room-qr-dialog-inner {
    padding: 22px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .room-qr-meta {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    text-align: center;
  }

  .room-qr-name {
    font-size: 16px;
    font-weight: 700;
    color: var(--text-h);
    overflow-wrap: anywhere;
  }

  .room-qr-badges {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 6px;
  }

  .room-qr-stage {
    align-self: center;
    display: grid;
    place-items: center;
    width: min(252px, 100%);
    min-height: 252px;
    padding: 16px;
    border-radius: 16px;
    background: #ffffff;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.35);
    color: #111827;
  }

  .room-qr-stage :global(svg) {
    display: block;
    width: 240px;
    max-width: 100%;
    height: auto;
  }

  @keyframes room-qr-spin {
    to {
      transform: rotate(360deg);
    }
  }

  .room-qr-stage :global(.room-qr-spinner) {
    animation: room-qr-spin 0.9s linear infinite;
    color: #374151;
  }

  .room-qr-error {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    text-align: center;
    font-size: 13px;
    color: #b91c1c;
    padding: 8px;
  }

  .room-qr-hint {
    margin: 0;
    text-align: center;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-m);
  }

  .room-qr-notice {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 10px 12px;
    border-radius: 10px;
    font-size: 12.5px;
    line-height: 1.4;
  }

  .room-qr-notice :global(svg) {
    flex-shrink: 0;
    margin-top: 1px;
  }

  .room-qr-notice.warning {
    color: #fcd34d;
    background: rgba(245, 158, 11, 0.14);
    border: 1px solid rgba(245, 158, 11, 0.32);
  }

  .room-qr-notice.info {
    color: #c4b5fd;
    background: rgba(139, 92, 246, 0.14);
    border: 1px solid rgba(139, 92, 246, 0.32);
  }

  .room-qr-url {
    display: block;
    padding: 10px 12px;
    border-radius: 10px;
    font-size: 12px;
    line-height: 1.4;
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid var(--glass-border);
    overflow-wrap: anywhere;
    user-select: all;
    max-height: 72px;
    overflow-y: auto;
  }

  .room-qr-actions {
    flex-wrap: wrap;
    justify-content: flex-end;
  }

  @media (max-width: 460px) {
    .room-qr-actions {
      flex-direction: column-reverse;
      align-items: stretch;
    }

    .room-qr-actions button {
      justify-content: center;
    }
  }

  .report-dialog-inner form,
  .edit-dialog-inner form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .edit-form-row {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 12px;
  }

  .edit-room-error {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-radius: 10px;
    font-size: 13px;
    color: #ff8787;
    background: rgba(255, 69, 58, 0.14);
    border: 1px solid rgba(255, 69, 58, 0.35);
  }

  .report-textarea {
    width: 100%;
    box-sizing: border-box;
    resize: vertical;
    min-height: 76px;
    font-family: inherit;
  }

  .moderation-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 14px 18px;
    border-radius: 14px;
    border: 1px solid rgba(255, 69, 58, 0.45);
    background: rgba(255, 69, 58, 0.1);
    flex-wrap: wrap;
  }

  .moderation-info {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex: 1;
    min-inline-size: min(220px, 100%);
  }

  .moderation-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    color: #ff6b6b;
  }

  .report-count-pill {
    background: rgba(255, 69, 58, 0.25);
    color: #ff8787;
    border: 1px solid rgba(255, 69, 58, 0.45);
  }

  .moderation-desc {
    margin: 0;
    font-size: 13px;
    color: var(--text-secondary);
  }

  .moderation-report-list {
    margin: 4px 0 0;
    padding-left: 18px;
    font-size: 13px;
    color: var(--text-h);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .btn-danger {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 9px 16px;
    border-radius: 999px;
    border: 1px solid rgba(255, 69, 58, 0.6);
    background: rgba(255, 69, 58, 0.85);
    color: #fff;
    font-weight: 700;
    font-size: 13px;
    cursor: pointer;
    transition: transform 0.15s ease, opacity 0.15s ease;
  }

  .btn-danger:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .room-view {
    container: room-main / inline-size;
    padding: 28px 32px;
    height: 100%;
    overflow-y: auto;
    overscroll-behavior: contain;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 24px;
  }

  .room-header {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    flex-wrap: wrap;
    padding: 16px 20px;
    border-radius: 16px;
    gap: 12px 16px;
  }

  .header-left {
    display: flex;
    align-items: center;
    gap: 16px;
    flex: 1 1 280px;
    min-inline-size: 0;
  }

  .header-titles {
    flex: 1 1 auto;
    min-inline-size: 0;
  }

  .header-titles h1 {
    font-size: 24px;
    font-weight: 800;
    margin: 0;
    color: var(--text-h);
    overflow-wrap: anywhere;
  }

  .title-row {
    display: flex;
    align-items: center;
    gap: 8px 12px;
    flex-wrap: wrap;
  }

  .badges {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }

  .badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    font-weight: 700;
    padding: 3px 8px;
    border-radius: 6px;
    text-transform: uppercase;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .badge.sync { background: rgba(0, 150, 255, 0.2); color: #4da6ff; }
  .badge.jukebox { background: rgba(180, 100, 255, 0.2); color: #c285ff; }
  .badge.public { background: rgba(30, 215, 96, 0.2); color: #2bf07a; }
  .badge.private { background: rgba(255, 170, 0, 0.2); color: #ffaa00; }
  .badge.count-badge { background: rgba(255, 255, 255, 0.08); color: var(--text-secondary); }
  .badge.role-badge.owner { background: rgba(255, 215, 0, 0.25); color: #ffd700; }
  .badge.role-badge.dj { background: rgba(0, 210, 255, 0.25); color: #00d2ff; }
  .badge.role-badge.listener { background: rgba(255, 255, 255, 0.1); color: var(--text-secondary); }

  .inline-edit-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 8px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    background: rgba(255, 255, 255, 0.05);
    color: var(--text-secondary);
    cursor: pointer;
    flex-shrink: 0;
    transition: all 0.18s ease;
  }

  .inline-edit-btn:hover {
    color: var(--accent);
    border-color: rgba(30, 215, 96, 0.45);
    background: rgba(30, 215, 96, 0.12);
  }

  .description {
    font-size: 13px;
    color: var(--text-secondary);
    margin: 4px 0 0;
  }

  .add-desc-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin-top: 4px;
    padding: 2px 8px;
    margin-inline-start: -8px;
    border-radius: 6px;
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    cursor: pointer;
    width: fit-content;
    transition: color 0.18s ease, background 0.18s ease;
  }

  .add-desc-btn:hover {
    color: var(--accent);
    background: rgba(30, 215, 96, 0.08);
  }

  .header-right {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    flex-shrink: 0;
    margin-inline-start: auto;
    gap: 10px;
  }

  /* Hero Now Playing */
  .now-playing-hero {
    display: flex;
    gap: 24px;
    padding: 24px;
    border-radius: 16px;
    align-items: center;
  }

  .hero-cover-container {
    width: 150px;
    height: 150px;
    border-radius: 12px;
    overflow: hidden;
    flex-shrink: 0;
    box-shadow: var(--shadow-glass);
    position: relative;
  }

  .hero-cover {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .hero-cover.placeholder {
    background: rgba(255, 255, 255, 0.05);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .hero-content {
    display: flex;
    flex-direction: column;
    gap: 12px;
    flex: 1;
    min-width: 0;
  }

  .sync-status {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
    color: var(--accent);
    font-weight: 600;
  }

  .sync-status.personal-detached {
    color: #fbbf24;
  }

  .pulse-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent);
    animation: pulse 1.5s infinite;
  }

  .pulse-dot.paused {
    background: #fbbf24;
    box-shadow: none;
    animation: none;
  }

  .resume-room-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 10px;
    border: 1px solid rgba(29, 185, 84, 0.4);
    border-radius: 999px;
    background: rgba(29, 185, 84, 0.16);
    color: var(--accent);
    font-size: 11px;
    font-weight: 700;
    cursor: pointer;
    transition: background 0.2s ease;
  }

  .resume-room-pill:hover {
    background: rgba(29, 185, 84, 0.28);
  }

  @keyframes pulse {
    0%, 100% { opacity: 1; transform: scale(1); }
    50% { opacity: 0.4; transform: scale(0.85); }
  }

  .track-title {
    font-size: 22px;
    font-weight: 800;
    color: var(--text-h);
    margin: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-artist {
    font-size: 15px;
    color: var(--text-secondary);
    margin: 2px 0 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .room-dedication-pill {
    margin-top: 8px;
    display: inline-flex;
    align-items: flex-start;
    gap: 8px;
    max-width: 100%;
    padding: 7px 12px;
    border-radius: 12px;
    background: rgba(251, 191, 36, 0.12);
    border: 1px solid rgba(251, 191, 36, 0.3);
    color: #fef3c7;
    font-size: 13px;
    line-height: 1.35;
  }

  .room-dedication-pill :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
    color: #fbbf24;
  }

  .room-dedication-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .room-dedication-from {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.02em;
    color: #fde68a;
  }

  .room-dedication-text {
    font-style: italic;
    overflow-wrap: anywhere;
  }

  .scrubber-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .scrubber-row input {
    flex: 1;
    accent-color: var(--accent);
  }

  .time {
    font-size: 12px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }

  .controls-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 16px;
  }

  .control-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 38px;
    height: 38px;
    border-radius: 50%;
    background: transparent;
    border: none;
    color: var(--text-h);
    cursor: pointer;
    transition: background 0.2s ease, opacity 0.2s ease;
  }

  .control-btn:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.08);
  }

  .control-btn:disabled {
    opacity: 0.3;
    cursor: not-allowed;
  }

  .play-btn {
    width: 48px;
    height: 48px;
    border-radius: 50%;
    background: var(--accent);
    color: #000;
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }

  .play-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .volume-control {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-left: auto;
    color: var(--text-secondary);
  }

  .volume-control input {
    width: 80px;
    accent-color: var(--accent);
  }

  /* Tabs */
  .tabs-bar {
    display: flex;
    border-radius: 12px;
    padding: 4px;
    gap: 6px;
  }

  .tab-btn {
    flex: 1;
    background: transparent;
    border: none;
    color: var(--text-secondary);
    font-size: 14px;
    font-weight: 700;
    padding: 10px;
    border-radius: 8px;
    cursor: pointer;
    transition: all 0.2s;
  }

  .tab-btn.active {
    background: var(--glass-raised);
    color: var(--text-h);
  }

  /* Queue */
  .section-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
    margin-bottom: 16px;
  }

  .queue-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .queue-item {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 14px;
    border-radius: 8px;
    background: rgba(255, 255, 255, 0.03);
    border: 1px solid var(--glass-border);
    transition:
      background 0.16s ease,
      border-color 0.16s ease,
      opacity 0.16s ease;
  }

  .queue-item.draggable {
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    cursor: grab;
  }

  .queue-item.dragging {
    opacity: 0.55;
    background: var(--accent-soft);
    border-color: var(--accent-border);
    cursor: grabbing;
  }

  .queue-item.drag-over {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px rgba(var(--accent-rgb), 0.45);
  }

  .drag-handle {
    color: var(--text-muted);
    cursor: grab;
  }

  .index {
    width: 20px;
    font-size: 13px;
    color: var(--text-muted);
    text-align: center;
  }

  .track-cover {
    width: 36px;
    height: 36px;
    border-radius: 4px;
    overflow: hidden;
    flex-shrink: 0;
  }

  .track-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .track-cover .placeholder {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(255, 255, 255, 0.06);
    color: var(--text-muted);
  }

  .track-details {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }

  .track-details .title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-details .artist {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .queue-item-note {
    margin-top: 3px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    max-width: 100%;
    font-size: 12px;
    font-style: italic;
    color: #fde68a;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .queue-item-note :global(svg) {
    flex-shrink: 0;
    color: #fbbf24;
  }

  .added-by {
    font-size: 12px;
    color: var(--text-muted);
  }

  .duration {
    font-size: 12px;
    color: var(--text-muted);
  }

  .item-actions {
    display: flex;
    gap: 4px;
  }

  .icon-btn.small {
    width: 28px;
    height: 28px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  /* Members */
  .members-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 360px), 1fr));
    gap: 16px;
  }

  .member-card {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
    padding: 12px 16px;
    border-radius: 12px;
  }

  .member-avatar {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.08);
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-h);
    flex-shrink: 0;
  }

  .member-info {
    display: flex;
    flex-direction: column;
    flex: 1 1 140px;
    min-inline-size: 0;
  }

  .device-name {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .member-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    margin-inline-start: auto;
    gap: 6px;
  }

  .member-actions .btn-secondary.small {
    padding: 5px 10px;
    font-size: 11.5px;
  }

  .btn-secondary.small {
    padding: 6px 12px;
    font-size: 12px;
  }

  .btn-primary.small {
    padding: 6px 14px;
    font-size: 12px;
    display: flex;
    align-items: center;
    gap: 4px;
  }

  /* Picker Modals */
  .track-picker-modal,
  .playlist-picker-modal {
    max-width: 560px;
    max-height: min(84vh, 100%);
    max-block-size: min(84dvh, 100%);
  }

  .picker-source-pills {
    display: flex;
    align-items: center;
    align-items: center;
    align-items: safe center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .picker-clear-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 24px;
    min-height: 24px;
    border-radius: 50%;
    border: none;
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-secondary);
    cursor: pointer;
    padding: 0;
    flex-shrink: 0;
  }

  .picker-clear-btn:hover {
    background: rgba(255, 255, 255, 0.16);
    color: var(--text-h);
  }

  .picker-searching-banner {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--accent);
    padding: 4px 8px;
  }

  .picker-error-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    font-size: 12.5px;
    color: #fca5a5;
    background: rgba(239, 68, 68, 0.12);
    border: 1px solid rgba(239, 68, 68, 0.3);
    border-radius: 10px;
    padding: 8px 12px;
  }

  .picker-error-banner span {
    flex: 1 1 auto;
    min-width: 140px;
  }

  .picker-retry-btn {
    padding: 4px 10px;
    font-size: 12px;
    flex-shrink: 0;
  }

  .spin-icon {
    display: inline-flex;
    animation: room-picker-spin 0.9s linear infinite;
  }

  @keyframes room-picker-spin {
    to {
      transform: rotate(360deg);
    }
  }

  .picker-track-main {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
    flex: 1;
  }

  .picker-cover {
    width: 40px;
    height: 40px;
    border-radius: 8px;
    object-fit: cover;
    flex-shrink: 0;
    background: rgba(255, 255, 255, 0.06);
  }

  .picker-cover-placeholder {
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
  }

  .picker-meta-row {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex-wrap: wrap;
  }

  .picker-source-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 6px;
    border-radius: 999px;
    font-size: 10.5px;
    font-weight: 700;
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-secondary);
    flex-shrink: 0;
  }

  .picker-source-badge.youtube {
    background: rgba(56, 189, 248, 0.16);
    color: #38bdf8;
    border: 1px solid rgba(56, 189, 248, 0.3);
  }

  .picker-duration {
    font-size: 11.5px;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .picker-empty {
    padding: 28px 16px;
  }

  .search-box {
    display: flex;
    align-items: center;
    gap: 10px;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid var(--glass-border);
    border-radius: 999px;
    padding: 6px 14px;
  }

  .search-box input {
    background: transparent;
    border: none;
    outline: none;
    color: var(--text-h);
    font-size: 14px;
    width: 100%;
  }

  .picker-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    flex: 1 1 auto;
    min-height: 120px;
    max-height: 400px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .picker-row {
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    border-radius: 8px;
    background: rgba(255, 255, 255, 0.04);
  }

  .picker-row > button {
    flex-shrink: 0;
  }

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
    max-inline-size: 100%;
    max-height: min(88vh, 100%);
    max-block-size: min(88dvh, 100%);
    display: flex;
    flex-direction: column;
    gap: 20px;
    background: rgba(20, 22, 28, 0.96);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px);
    -webkit-backdrop-filter: blur(24px);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    overflow-y: auto;
    overscroll-behavior: contain;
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

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 40px;
    color: var(--text-secondary);
  }

  .loading {
    padding: 20px;
    text-align: center;
    color: var(--text-secondary);
  }

  .badge.pinned-badge {
    background: rgba(255, 140, 0, 0.25);
    color: #ff9d2e;
    border: 1px solid rgba(255, 140, 0, 0.4);
  }

  .owner-controls-bar {
    display: flex;
    align-items: center;
    gap: 12px 16px;
    padding: 12px 20px;
    border-radius: 12px;
    flex-wrap: wrap;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid rgba(255, 255, 255, 0.08);
  }

  .owner-actions-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin-inline-start: auto;
  }

  .control-toggle {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    font-weight: 500;
    color: var(--text-h);
    cursor: pointer;
    user-select: none;
  }

  .control-group {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .control-label {
    font-size: 12.5px;
    color: var(--text-secondary);
    font-weight: 500;
  }

  .tab-badge {
    background: var(--accent);
    color: #06130b;
    font-size: 11px;
    font-weight: 800;
    padding: 1px 6px;
    border-radius: 10px;
    margin-left: 4px;
  }

  /* Song requests tab */
  .requests-section {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .requests-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }

  .requests-actions {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }

  .policy-wrapper {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .policy-label {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--text-secondary);
  }

  .requests-list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .request-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 12px 16px;
    border-radius: 12px;
    background: rgba(255, 255, 255, 0.03);
    border: 1px solid rgba(255, 255, 255, 0.06);
    transition: background 0.2s;
  }

  .request-item:hover {
    background: rgba(255, 255, 255, 0.05);
  }

  .request-item.approved {
    border-color: rgba(30, 215, 96, 0.25);
  }

  .request-item.rejected {
    opacity: 0.6;
    border-color: rgba(255, 70, 70, 0.2);
  }

  .request-main {
    display: flex;
    align-items: center;
    gap: 14px;
    flex: 1;
    min-width: 0;
  }

  .upvote-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.1);
    color: var(--text-secondary);
    padding: 6px 12px;
    border-radius: 20px;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .upvote-btn:hover {
    border-color: #ff477e;
    color: #ff477e;
  }

  .upvote-btn.upvoted {
    background: rgba(255, 71, 126, 0.2);
    border-color: #ff477e;
    color: #ff477e;
  }

  .request-info {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }

  .request-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-h);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .request-sub {
    font-size: 12px;
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .requester {
    color: var(--text-muted);
  }

  .request-note {
    font-style: italic;
    color: var(--text-muted);
  }

  .request-status-tag {
    font-size: 11px;
    font-weight: 700;
    padding: 2px 8px;
    border-radius: 6px;
    text-transform: uppercase;
  }

  .request-status-tag.approved {
    background: rgba(30, 215, 96, 0.2);
    color: #2bf07a;
  }

  .request-status-tag.rejected {
    background: rgba(255, 70, 70, 0.2);
    color: #ff6b6b;
  }

  .request-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
    flex-wrap: wrap;
  }

  .btn-mini {
    padding: 5px 10px;
    border-radius: 6px;
    font-size: 12px;
    font-weight: 600;
    border: none;
    cursor: pointer;
    transition: all 0.2s;
  }

  .btn-mini.approve {
    background: var(--accent);
    color: #000;
  }

  .btn-mini.reject {
    background: rgba(255, 70, 70, 0.15);
    color: #ff6b6b;
  }

  .btn-mini.cancel {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-secondary);
  }

  .transfer-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 10px;
    border-radius: 6px;
    font-size: 11px;
    white-space: nowrap;
    background: rgba(255, 215, 0, 0.12);
    border: 1px solid rgba(255, 215, 0, 0.3);
    color: #ffd700;
    cursor: pointer;
    transition: all 0.2s;
  }

  .member-info .role-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    color: var(--text-secondary);
    margin-top: 2px;
  }

  .btn-icon-sm {
    min-width: 28px;
    min-height: 28px;
  }

  .transfer-btn:hover {
    background: rgba(255, 215, 0, 0.25);
  }

  /* Modals & Forms */
  .small-modal {
    max-width: 440px;
  }

  .form-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .form-group label {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-secondary);
  }

  .form-input,
  .form-textarea,
  .form-select {
    background: rgba(0, 0, 0, 0.35);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 8px;
    padding: 10px 12px;
    font-size: 14px;
    color: var(--text-h);
    outline: none;
    box-sizing: border-box;
    width: 100%;
  }

  .form-input:focus,
  .form-textarea:focus,
  .form-select:focus {
    border-color: var(--accent);
  }

  .form-textarea {
    resize: vertical;
    min-height: 60px;
  }

  .modal-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 8px;
  }

  @container room-main (inline-size < 720px) {
    .room-header {
      padding: 14px 16px;
      gap: 12px;
    }

    .header-left {
      flex: 1 1 100%;
    }

    .header-right {
      width: 100%;
      justify-content: flex-end;
    }

    .now-playing-hero {
      flex-direction: column;
      text-align: center;
      padding: 18px 16px;
      gap: 16px;
    }

    .hero-cover-container {
      width: 136px;
      height: 136px;
      margin: 0 auto;
    }

    .hero-content {
      width: 100%;
    }

    .sync-status {
      justify-content: center;
    }

    .controls-row {
      justify-content: center;
      gap: 12px;
    }

    .volume-control {
      margin-left: 0;
    }

    .request-item {
      flex-direction: column;
      align-items: flex-start;
      gap: 10px;
    }

    .request-actions {
      width: 100%;
      justify-content: flex-end;
    }

    .added-by {
      display: none;
    }
  }

  @media (max-width: 720px) {
    .room-view {
      padding: 16px;
      gap: 16px;
    }

    .room-header {
      flex-wrap: wrap;
      padding: 14px 16px;
      gap: 12px;
    }

    .header-left {
      min-width: 0;
      flex: 1 1 100%;
    }

    .header-titles {
      min-width: 0;
    }

    .header-titles h1 {
      font-size: 20px;
    }

    .badges {
      flex-wrap: wrap;
    }

    .header-right {
      flex-wrap: wrap;
      width: 100%;
      justify-content: flex-end;
    }

    .now-playing-hero {
      flex-direction: column;
      text-align: center;
      padding: 18px 16px;
      gap: 16px;
    }

    .hero-cover-container {
      width: 136px;
      height: 136px;
      margin: 0 auto;
    }

    .hero-content {
      width: 100%;
    }

    .sync-status {
      justify-content: center;
    }

    .controls-row {
      flex-wrap: wrap;
      justify-content: center;
      gap: 12px;
    }

    .volume-control {
      margin-left: 0;
    }

    .section-actions {
      flex-wrap: wrap;
      gap: 8px;
    }

    .queue-item {
      flex-wrap: wrap;
      padding: 8px 10px;
      gap: 8px;
    }

    .added-by {
      display: none;
    }

    .request-item {
      flex-direction: column;
      align-items: flex-start;
      gap: 10px;
    }

    .request-actions {
      width: 100%;
      justify-content: flex-end;
    }

    .member-card {
      flex-wrap: wrap;
    }

    .member-actions {
      flex-wrap: wrap;
      width: 100%;
      justify-content: flex-end;
    }

    .icon-btn.small,
    .btn-icon-sm {
      min-width: 28px;
      min-height: 28px;
    }

    .modal-backdrop {
      padding: 12px;
    }

    .modal-content {
      padding: 16px;
      gap: 12px;
    }

    .picker-row {
      flex-wrap: wrap;
      padding: 10px 12px;
      gap: 8px;
    }

    .picker-track-main {
      flex: 1 1 100%;
    }

    .picker-row > button {
      margin-inline-start: auto;
    }

    .picker-cover {
      width: 36px;
      height: 36px;
    }

    .picker-source-pills .filter-pill {
      padding: 6px 11px;
      font-size: 12px;
    }
  }

  @media (max-width: 400px) {
    .room-view {
      padding: 12px;
      gap: 12px;
    }

    .room-header {
      padding: 12px;
      gap: 10px;
    }

    .owner-controls-bar {
      padding: 10px 12px;
      gap: 10px;
    }

    .tabs-bar {
      padding: 3px;
      gap: 4px;
    }

    .tab-btn {
      padding: 8px 6px;
      font-size: 12.5px;
    }

    .modal-backdrop {
      padding: 8px;
    }

    .modal-content {
      padding: 14px;
      gap: 10px;
    }
  }

  @container room-main (inline-size < 480px) {
    .picker-row {
      flex-wrap: wrap;
      padding: 10px 12px;
      gap: 8px;
    }

    .picker-track-main {
      flex: 1 1 100%;
    }

    .picker-row > button {
      margin-inline-start: auto;
    }
  }

  /* Inline Hero QR Dock (Wide Screens) */
  .hero-qr-dock {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px 14px;
    margin-inline-start: auto;
    flex-shrink: 0;
    border-radius: 16px;
    background: linear-gradient(135deg, rgba(30, 215, 96, 0.14), rgba(16, 20, 26, 0.88));
    border: 1px solid rgba(30, 215, 96, 0.36);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.32), 0 0 0 1px rgba(30, 215, 96, 0.08) inset;
    max-width: 372px;
  }

  .hero-qr-pad {
    display: grid;
    place-items: center;
    width: 152px;
    height: 152px;
    padding: 8px;
    border-radius: 14px;
    border: 2px solid rgba(255, 255, 255, 0.92);
    background: #ffffff;
    color: #111827;
    flex-shrink: 0;
    cursor: pointer;
    box-shadow: 0 8px 22px rgba(0, 0, 0, 0.38);
  }

  .hero-qr-pad :global(svg) {
    display: block;
    width: 136px;
    max-width: 100%;
    height: auto;
  }

  .hero-qr-copy {
    display: flex;
    flex-direction: column;
    gap: 7px;
    min-width: 148px;
    max-width: 184px;
  }

  .hero-qr-headline {
    font-size: 14px;
    font-weight: 700;
    line-height: 1.28;
    color: var(--text-h);
  }

  .hero-qr-sub {
    font-size: 12px;
    line-height: 1.35;
    color: var(--text-m);
  }

  .hero-qr-meta-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .hero-qr-live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    color: #86efac;
    background: rgba(30, 215, 96, 0.16);
    border: 1px solid rgba(30, 215, 96, 0.3);
  }

  .hero-qr-live-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #22c55e;
    box-shadow: 0 0 8px rgba(34, 197, 94, 0.8);
    flex-shrink: 0;
  }

  .hero-qr-lan-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    border-radius: 999px;
    font-size: 10.5px;
    font-weight: 600;
    color: #fcd34d;
    background: rgba(245, 158, 11, 0.16);
    border: 1px solid rgba(245, 158, 11, 0.32);
  }

  .hero-qr-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 2px;
  }

  .hero-qr-tv-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 11px;
    border-radius: 999px;
    border: 1px solid rgba(30, 215, 96, 0.45);
    background: rgba(30, 215, 96, 0.2);
    color: #dcfce7;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }

  .hero-qr-collapse-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 999px;
    border: 1px solid var(--glass-border);
    background: rgba(255, 255, 255, 0.06);
    color: var(--text-m);
    cursor: pointer;
  }

  .hero-qr-collapse-btn:hover {
    color: var(--text-h);
    background: rgba(255, 255, 255, 0.12);
  }

  .hero-qr-collapsed-chip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    align-self: flex-start;
    margin-inline-start: auto;
    flex-shrink: 0;
    padding: 8px 14px;
    border-radius: 999px;
    border: 1px solid rgba(30, 215, 96, 0.38);
    background: rgba(30, 215, 96, 0.12);
    color: #bbf7d0;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }

  @container room-main (inline-size < 940px) {
    .hero-qr-dock,
    .hero-qr-collapsed-chip {
      display: none;
    }
  }

  @media (max-width: 1020px) {
    .hero-qr-dock,
    .hero-qr-collapsed-chip {
      display: none;
    }
  }

  /* Full-Screen Café / TV Mode Dialog */
  .room-tv-dialog {
    margin: 0;
    padding: 0;
    border: none;
    width: 100vw;
    max-width: 100vw;
    height: 100vh;
    height: 100dvh;
    max-height: 100dvh;
    background: #0a0c10;
    color: var(--text-h);
    overflow: hidden;
  }

  .room-tv-dialog[open] {
    display: flex;
  }

  .tv-shell {
    position: relative;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 24px;
    padding: clamp(20px, 3vw, 40px);
    overflow-y: auto;
    overscroll-behavior: contain;
    isolation: isolate;
    background: radial-gradient(circle at 80% 40%, rgba(30, 215, 96, 0.16), transparent 48%), #0b0e14;
  }

  .tv-backdrop-art {
    position: absolute;
    inset: -10%;
    background-size: cover;
    background-position: center;
    filter: blur(56px) brightness(0.28) saturate(1.25);
    opacity: 0.72;
    pointer-events: none;
    z-index: -1;
  }

  .tv-topbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }

  .tv-room-heading {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }

  .tv-room-heading h1 {
    margin: 0;
    font-size: clamp(24px, 3vw, 38px);
    font-weight: 800;
    letter-spacing: -0.02em;
    color: #ffffff;
  }

  .tv-topbar-actions {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .tv-stage {
    flex: 1;
    display: grid;
    grid-template-columns: minmax(0, 1.15fr) minmax(320px, 460px);
    gap: clamp(24px, 4vw, 52px);
    align-items: center;
    min-height: 0;
  }

  .tv-now-playing {
    display: flex;
    flex-direction: column;
    gap: clamp(20px, 2.8vw, 34px);
    min-width: 0;
  }

  .tv-track-hero {
    display: flex;
    align-items: center;
    gap: clamp(20px, 2.5vw, 32px);
  }

  .tv-cover-frame {
    width: clamp(140px, 18vw, 240px);
    height: clamp(140px, 18vw, 240px);
    border-radius: 20px;
    overflow: hidden;
    flex-shrink: 0;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
    background: rgba(255, 255, 255, 0.06);
  }

  .tv-cover-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .tv-cover-img.placeholder {
    display: grid;
    place-items: center;
    color: var(--text-m);
  }

  .tv-track-meta {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }

  .tv-status-pill {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    width: fit-content;
    padding: 5px 12px;
    border-radius: 999px;
    background: rgba(30, 215, 96, 0.16);
    border: 1px solid rgba(30, 215, 96, 0.35);
    color: #bbf7d0;
    font-size: 13px;
    font-weight: 600;
  }

  .tv-track-title {
    margin: 0;
    font-size: clamp(26px, 3.4vw, 48px);
    font-weight: 800;
    line-height: 1.12;
    color: #ffffff;
    overflow-wrap: anywhere;
  }

  .tv-track-artist {
    margin: 0;
    font-size: clamp(16px, 1.8vw, 24px);
    color: rgba(255, 255, 255, 0.78);
    overflow-wrap: anywhere;
  }

  .tv-dedication-banner {
    margin-top: 6px;
    display: inline-flex;
    align-items: flex-start;
    gap: 12px;
    max-width: 100%;
    padding: 12px 16px;
    border-radius: 16px;
    background: linear-gradient(135deg, rgba(251, 191, 36, 0.18), rgba(245, 158, 11, 0.08));
    border: 1px solid rgba(251, 191, 36, 0.4);
    color: #fef3c7;
  }

  .tv-dedication-banner :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
    color: #fbbf24;
  }

  .tv-dedication-copy {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }

  .tv-dedication-from {
    font-size: clamp(12px, 1.1vw, 14px);
    font-weight: 700;
    letter-spacing: 0.03em;
    color: #fde68a;
  }

  .tv-dedication-text {
    margin: 0;
    font-size: clamp(15px, 1.6vw, 22px);
    font-style: italic;
    line-height: 1.3;
    overflow-wrap: anywhere;
  }

  .tv-progress-wrap {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .tv-progress-track {
    height: 8px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.14);
    overflow: hidden;
  }

  .tv-progress-fill {
    height: 100%;
    border-radius: 999px;
    background: linear-gradient(90deg, #1ed760, #4ade80);
    transition: width 0.25s linear;
  }

  .tv-progress-times {
    display: flex;
    justify-content: space-between;
    font-size: 14px;
    font-variant-numeric: tabular-nums;
    color: rgba(255, 255, 255, 0.68);
  }

  .tv-up-next {
    padding: 18px 22px;
    border-radius: 18px;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.1);
  }

  .tv-up-next h3 {
    margin: 0 0 12px;
    font-size: 13px;
    text-transform: uppercase;
    letter-spacing: 0.08em;
    color: rgba(255, 255, 255, 0.65);
  }

  .tv-next-list {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .tv-next-item {
    display: flex;
    align-items: center;
    gap: 14px;
  }

  .tv-next-index {
    width: 24px;
    text-align: center;
    font-size: 14px;
    font-weight: 700;
    color: var(--accent);
  }

  .tv-next-info {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }

  .tv-next-info strong {
    font-size: 15px;
    color: #ffffff;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tv-next-note {
    margin-top: 2px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 13px;
    font-style: italic;
    color: #fde68a;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tv-next-note :global(svg) {
    flex-shrink: 0;
    color: #fbbf24;
  }

  .tv-next-info span {
    font-size: 13px;
    color: rgba(255, 255, 255, 0.65);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tv-next-dur {
    font-size: 13px;
    font-variant-numeric: tabular-nums;
    color: rgba(255, 255, 255, 0.6);
  }

  .tv-empty-cta {
    margin: 0;
    font-size: 16px;
    line-height: 1.5;
    color: rgba(255, 255, 255, 0.78);
  }

  .tv-qr-poster {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 18px;
    padding: clamp(22px, 3vw, 34px);
    border-radius: 26px;
    background: linear-gradient(160deg, rgba(22, 30, 36, 0.94), rgba(10, 14, 20, 0.96));
    border: 1.5px solid rgba(30, 215, 96, 0.45);
    box-shadow: 0 28px 72px rgba(0, 0, 0, 0.55), 0 0 60px rgba(30, 215, 96, 0.14);
    text-align: center;
  }

  .tv-qr-cta h2 {
    margin: 0;
    font-size: clamp(20px, 2vw, 26px);
    font-weight: 800;
    color: #ffffff;
  }

  .tv-qr-cta p {
    margin: 8px 0 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    font-size: 14px;
    color: rgba(255, 255, 255, 0.78);
  }

  .tv-qr-stage {
    display: grid;
    place-items: center;
    padding: 20px;
    border-radius: 22px;
    background: #ffffff;
    box-shadow: 0 18px 46px rgba(0, 0, 0, 0.45);
    min-width: 260px;
    min-height: 260px;
    color: #111827;
  }

  .tv-qr-stage :global(svg) {
    display: block;
    width: clamp(230px, 26vw, 340px);
    max-width: 100%;
    height: auto;
  }

  .tv-qr-url {
    display: block;
    width: 100%;
    padding: 10px 14px;
    border-radius: 12px;
    font-size: 12.5px;
    line-height: 1.4;
    color: rgba(255, 255, 255, 0.9);
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.14);
    overflow-wrap: anywhere;
    user-select: all;
  }

  @media (max-width: 960px) {
    .tv-stage {
      grid-template-columns: 1fr;
    }

    .tv-track-hero {
      flex-direction: column;
      text-align: center;
    }

    .tv-status-pill {
      margin-inline: auto;
    }
  }
</style>
