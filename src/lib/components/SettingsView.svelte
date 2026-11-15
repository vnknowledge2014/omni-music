<script lang="ts">
  import { onMount, onDestroy } from 'svelte'
  import { portalToBody } from '../actions/portal'
  import { safeLocalGet, safeLocalRemove } from '../storage'
  import { call, isTauri } from '../backend'
  import {
    Settings,
    Folder,
    Database,
    Bot,
    Check,
    HardDrive,
    PlayCircle,
    ArrowUp,
    ArrowDown,
    Menu as MenuIcon,
    GripVertical,
    Cpu,
    ExternalLink,
    Eye,
    EyeOff,
    AlertTriangle,
    Loader2,
    AlertCircle,
    Trash2,
  } from '@lucide/svelte'
  import { audioState } from '../audio.svelte.ts'
  import { authState } from '../authState.svelte'
  import { settingsState, DEFAULT_MENU_IDS, DEFAULT_API_BASE_URL, DEFAULT_AGENT_MODEL, DEFAULT_SYSTEM_ONE_URL, getDownloadQuality, setDownloadQuality, getAutoFixMetadata, setAutoFixMetadata, type DownloadQuality } from '../settingsState.svelte.ts'

  let libraryFolders: { id: string; path: string }[] = $state([])

  import { i18n } from '../i18n/index.svelte.ts'
  import type { Locale } from '../i18n/index.svelte.ts'
  import { askHuman } from '../dialogs.svelte'
  import { toasts } from '../toastState.svelte'
  import OmniSelect from './OmniSelect.svelte'
  import QRCode from 'qrcode'
  import DOMPurify from 'dompurify'

  const languageOptions = $derived<Array<{ value: Locale; label: string }>>([
    { value: 'en', label: i18n.t('settings.language_en') },
    { value: 'vi', label: i18n.t('settings.language_vi') },
    { value: 'zh', label: i18n.t('settings.language_zh') },
  ])

  const pairingPermissionOptions = [
    { value: 'read', label: 'read' },
    { value: 'playback', label: 'playback' },
    { value: 'write', label: 'write' },
  ]

  function selectLanguage(lang: Locale) {
    i18n.setLocale(lang)
  }

  async function loadLibraryFolders() {
    if (!isTauri() || !authState.canWrite) {
      libraryFolders = []
      return
    }
    try {
      const folders = (await call('get_library_folders')) as [string, string][]
      libraryFolders = Array.isArray(folders) ? folders.map((f) => ({ id: f[0], path: f[1] })) : []
    } catch (err) {
      console.error(err)
    }
  }

  async function loadAgentMemories() {
    if (!authState.canWrite) {
      agentMemories = []
      return
    }
    try {
      agentMemories = await call('get_agent_memories') as any[]
    } catch (err) {
      console.error(err)
    }
  }

  onMount(() => {
    loadLibraryFolders()
    loadAgentMemories()
    refreshCacheSize()
    syncApiKeyState()
    loadServerInfo()
    loadAgentSettings()
    loadSystemOneStatus()
    loadPairedDevices()
  })

  let cacheSize = $state('—')

  // Model and base URL live on the BACKEND, not in localStorage: they are
  // per-installation settings, and a browser client must see the same values
  // the desktop app uses. Keeping them client-side is what produced
  // "model 'llama3' not found" on the web.
  let agentModel = $state(DEFAULT_AGENT_MODEL)
  let apiBaseUrl = $state(DEFAULT_API_BASE_URL)
  let settingsLoaded = $state(false)
  let settingsStatus = $state('')

  let lastSavedModel = $state('')
  let lastSavedBaseUrl = $state('')
  let saveDebounceTimer: ReturnType<typeof setTimeout> | null = null

  onDestroy(() => {
    if (saveDebounceTimer) {
      clearTimeout(saveDebounceTimer)
      saveDebounceTimer = null
    }
    if (siriTimer) {
      clearTimeout(siriTimer)
      siriTimer = null
    }
  })

  async function loadAgentSettings() {
    try {
      const s = (await call('get_agent_settings')) as {
        agent_model: string
        api_base_url: string
        use_system_one: boolean
        system_one_url: string | null
      }
      agentModel = s.agent_model || DEFAULT_AGENT_MODEL
      apiBaseUrl = s.api_base_url || DEFAULT_API_BASE_URL
      useSystemOne = s.use_system_one ?? false
      systemOneUrl = s.system_one_url || DEFAULT_SYSTEM_ONE_URL
      lastSavedModel = agentModel
      lastSavedBaseUrl = apiBaseUrl
      // One-time migration from the localStorage era (write-capable clients only).
      const legacyModel = localStorage.getItem('agentModel')
      const legacyUrl = localStorage.getItem('apiBaseUrl')
      if (authState.canWrite && (legacyModel || legacyUrl)) {
        await call('set_agent_settings', {
          agentModel: legacyModel || agentModel,
          apiBaseUrl: legacyUrl || apiBaseUrl,
        })
        localStorage.removeItem('agentModel')
        localStorage.removeItem('apiBaseUrl')
        await loadAgentSettings()
        return
      }
    } catch (e) {
      console.error('Failed to load agent settings:', e)
    } finally {
      settingsLoaded = true
    }
  }

  function normalizeAgentApiBaseUrl(model: string, rawUrl: string): string {
    let normalized = rawUrl.trim().replace(/\/+$/, '')
    if (
      normalized &&
      (model.toLowerCase().startsWith('ollama/') || /ollama\.com|:11434\b/i.test(normalized))
    ) {
      normalized = normalized.replace(/\/(v1|api)$/i, '')
    }
    return normalized
  }

  async function saveAgentSettings() {
    if (!settingsLoaded || !authState.canWrite) return
    const modelToSave = agentModel.trim()
    const urlToSave = normalizeAgentApiBaseUrl(modelToSave, apiBaseUrl)
    if (!modelToSave || !urlToSave) return
    if (urlToSave !== apiBaseUrl) {
      apiBaseUrl = urlToSave
    }
    if (modelToSave === lastSavedModel && urlToSave === lastSavedBaseUrl) return

    try {
      await call('set_agent_settings', { agentModel: modelToSave, apiBaseUrl: urlToSave })
      lastSavedModel = modelToSave
      lastSavedBaseUrl = urlToSave
      settingsStatus = i18n.t('settings.status_saved')
    } catch (e) {
      settingsStatus = i18n.t('settings.status_save_failed', { error: e })
    }
    setTimeout(() => { settingsStatus = '' }, 4000)
  }

  function scheduleSaveAgentSettings() {
    if (!settingsLoaded || !authState.canWrite) return
    if (saveDebounceTimer) clearTimeout(saveDebounceTimer)
    saveDebounceTimer = setTimeout(() => {
      saveDebounceTimer = null
      saveAgentSettings()
    }, 600)
  }

  function flushAgentSettings() {
    if (saveDebounceTimer) {
      clearTimeout(saveDebounceTimer)
      saveDebounceTimer = null
    }
    saveAgentSettings()
  }
  // The API key is NEVER kept in the WebView. It is written straight to the OS
  // keychain and this field is cleared; anything reading localStorage (XSS, a
  // prompt-injected agent turn) can no longer find a secret to exfiltrate.
  let apiKey = $state('')
  let showApiKey = $state(false)
  let apiKeyStored = $state(false)
  let apiKeyStatus = $state('')

  async function syncApiKeyState() {
    // Reading the keychain is desktop-only; on web this threw and left a
    // console error on every visit to Settings.
    if (!isTauri()) return
    try {
      // One-time migration of any key left over from the localStorage era.
      const legacy = localStorage.getItem('apiKey')
      if (legacy) {
        await call('set_api_key', { key: legacy })
        localStorage.removeItem('apiKey')
      }
      apiKeyStored = (await call('has_api_key')) as boolean
    } catch (e) {
      console.error('Failed to read API key state:', e)
    }
  }

  async function saveApiKey() {
    const trimmed = apiKey.trim()
    if (!trimmed) return
    if (/\s/.test(trimmed)) {
      apiKeyStatus = i18n.t('settings.api_key_invalid_whitespace')
      setTimeout(() => { apiKeyStatus = '' }, 4000)
      return
    }
    try {
      await call('set_api_key', { key: trimmed })
      apiKeyStored = true
      apiKey = ''
      showApiKey = false
      apiKeyStatus = i18n.t('settings.api_key_saved')
    } catch (e) {
      apiKeyStatus = String(e)
    }
    setTimeout(() => { apiKeyStatus = '' }, 4000)
  }

  async function clearApiKey() {
    try {
      await call('clear_api_key')
      apiKeyStored = false
      apiKey = ''
      showApiKey = false
      apiKeyStatus = i18n.t('settings.api_key_cleared')
    } catch (e) {
      apiKeyStatus = String(e)
    }
    setTimeout(() => { apiKeyStatus = '' }, 4000)
  }
  // Persisted and actually honoured by download_youtube (was a dead toggle).
  let autoDownload = $state(getAutoFixMetadata())
  let siriStatus = $state('')
  let siriState = $state<'idle' | 'installing' | 'done' | 'error'>('idle')
  let siriTimer: ReturnType<typeof setTimeout> | null = null

  // ── Web version ──────────────────────────────────────────────────
  let webUiStatus = $state('')
  type ServerInfo = {
    url: string
    token: string
    port: number
    /** Whether this process actually bound beyond loopback. */
    lan: boolean
    /** The stored toggle, which differs from `lan` until a restart. */
    lanEnabled: boolean
    lanPending: boolean
    lanIp: string | null
    lanUrl: string | null
    guestEnabled?: boolean
    guestToken?: string
    guestLanUrl?: string | null
  }
  let serverInfo = $state<ServerInfo | null>(null)
  let lanAccess = $state(false)
  let guestAccess = $state(false)
  let guestQrSvg = $state('')
  let rotatingGuestToken = $state(false)

  async function loadServerInfo() {
    if (!isTauri()) return
    try {
      serverInfo = (await call('get_server_info')) as ServerInfo
      lanAccess = serverInfo?.lanEnabled ?? false
      guestAccess = serverInfo?.guestEnabled ?? false
      await refreshGuestQr()
    } catch (e) {
      console.warn('server info unavailable:', e)
    }
  }

  async function refreshGuestQr() {
    if (!serverInfo?.guestLanUrl || !guestAccess) {
      guestQrSvg = ''
      return
    }
    try {
      const svg = await QRCode.toString(serverInfo.guestLanUrl, {
        type: 'svg',
        width: 180,
        margin: 2,
        errorCorrectionLevel: 'M',
      })
      guestQrSvg = DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } })
    } catch (e) {
      console.warn('Guest QR generation failed:', e)
      guestQrSvg = ''
    }
  }

  async function toggleGuestAccess() {
    try {
      await call('set_guest_access', { enabled: guestAccess })
      await loadServerInfo()
      webUiStatus = guestAccess
        ? i18n.t('settings.guest_enabled')
        : i18n.t('settings.guest_disabled')
    } catch (e) {
      guestAccess = !guestAccess
      webUiStatus = i18n.t('settings.status_save_failed', { error: e })
    }
    setTimeout(() => { webUiStatus = '' }, 8000)
  }

  async function copyGuestUrl() {
    if (!serverInfo?.guestLanUrl) return
    try {
      await navigator.clipboard.writeText(serverInfo.guestLanUrl)
      webUiStatus = i18n.t('settings.guest_link_copied')
    } catch {
      webUiStatus = serverInfo.guestLanUrl
    }
    setTimeout(() => { webUiStatus = '' }, 8000)
  }

  async function handleRotateGuestToken() {
    if (
      !(await askHuman(i18n.t('settings.rotate_guest_token_confirm'), {
        title: i18n.t('settings.rotate_guest_token'),
        okLabel: i18n.t('settings.rotate_guest_token'),
        danger: true,
      }))
    ) {
      return
    }
    rotatingGuestToken = true
    try {
      await call('rotate_guest_token')
      await loadServerInfo()
      toasts.success(i18n.t('settings.guest_token_rotated'))
    } catch (e: any) {
      toasts.error(String(e?.message || e))
    } finally {
      rotatingGuestToken = false
    }
  }

  async function toggleLanAccess() {
    try {
      await call('set_lan_access', { enabled: lanAccess })
      // Re-read rather than patching locally: only the backend knows whether
      // a restart is still pending for the new value to take effect.
      await loadServerInfo()
      webUiStatus = lanAccess
        ? i18n.t('settings.lan_enabled')
        : i18n.t('settings.lan_disabled')
    } catch (e) {
      lanAccess = !lanAccess // revert the optimistic flip
      webUiStatus = i18n.t('settings.status_save_failed', { error: e })
    }
    setTimeout(() => { webUiStatus = '' }, 8000)
  }

  async function copyLanUrl() {
    if (!serverInfo?.lanUrl) return
    try {
      await navigator.clipboard.writeText(serverInfo.lanUrl)
      webUiStatus = i18n.t('settings.copied_lan')
    } catch {
      webUiStatus = serverInfo.lanUrl
    }
    setTimeout(() => { webUiStatus = '' }, 10000)
  }

  async function openWebUi() {
    try {
      await call('open_web_ui')
      webUiStatus = i18n.t('settings.opened_browser')
    } catch (e) {
      webUiStatus = i18n.t('settings.open_browser_failed', { error: e })
    }
    setTimeout(() => { webUiStatus = '' }, 4000)
  }

  async function copyWebUrl() {
    if (!serverInfo) return
    const url = `${serverInfo.url}/?token=${encodeURIComponent(serverInfo.token)}`
    try {
      await navigator.clipboard.writeText(url)
      webUiStatus = i18n.t('settings.copied_link')
    } catch {
      webUiStatus = url
    }
    setTimeout(() => { webUiStatus = '' }, 6000)
  }

  // ── Remote agent pairing ───────────────────────────────────────────
  type PairingSession = {
    session_id: string
    code: string
    expires_in_seconds: number
  }
  type PairedDevice = {
    id: string
    name: string
    permission_level: string
    created_at: number
    last_seen_at?: number | null
  }
  let pairingSession = $state<PairingSession | null>(null)
  let pairedDevices = $state<PairedDevice[]>([])
  let pairingStatus = $state('')
  let pairingPermission = $state('read')
  let pairingQrSvg = $state('')

  async function refreshPairingQr() {
    if (!pairingSession || !serverInfo) {
      pairingQrSvg = ''
      return
    }
    const host = serverInfo.lanIp || '127.0.0.1'
    const cmd = `omnimusic pair --host ${host} --code ${pairingSession.code}`
    try {
      const svg = await QRCode.toString(cmd, { type: 'svg', width: 180, margin: 2, errorCorrectionLevel: 'M' })
      pairingQrSvg = DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } })
    } catch (e) {
      console.warn('QR generation failed:', e)
      pairingQrSvg = ''
    }
  }

  async function loadPairedDevices() {
    if (!isTauri()) return
    try {
      const resp = (await call('list_paired_devices_cmd')) as { devices: PairedDevice[] }
      pairedDevices = resp.devices || []
    } catch (e) {
      console.warn('failed to load paired devices:', e)
    }
  }

  async function createPairingSession() {
    if (!isTauri()) return
    pairingStatus = ''
    try {
      pairingSession = (await call('start_pairing_cmd', {
        permissionLevel: pairingPermission,
        deviceName: 'Remote Agent',
      })) as PairingSession
      await refreshPairingQr()
    } catch (e) {
      pairingStatus = i18n.t('settings.pairing_code_failed', { error: e })
    }
  }

  $effect(() => {
    if (pairingSession && serverInfo) {
      refreshPairingQr()
    } else {
      pairingQrSvg = ''
    }
  })

  async function copyPairingCommand() {
    if (!pairingSession || !serverInfo) return
    const host = serverInfo.lanIp || '127.0.0.1'
    const cmd = `omnimusic pair --host ${host} --code ${pairingSession.code}`
    try {
      await navigator.clipboard.writeText(cmd)
      pairingStatus = i18n.t('settings.copied_pairing')
    } catch {
      pairingStatus = cmd
    }
    setTimeout(() => { pairingStatus = '' }, 6000)
  }

  async function revokeDevice(id: string) {
    try {
      await call('revoke_paired_device_cmd', { id })
      await loadPairedDevices()
    } catch (e) {
      pairingStatus = i18n.t('settings.revoke_failed', { error: e })
    }
  }

  async function installSiriShortcut() {
    if (siriTimer) {
      clearTimeout(siriTimer)
      siriTimer = null
    }
    siriState = 'installing'
    siriStatus = i18n.t('settings.siri_installing')
    try {
      await call('install_siri_shortcut')
      siriState = 'done'
      siriStatus = i18n.t('settings.siri_done')
      siriTimer = setTimeout(() => {
        siriStatus = ''
        siriState = 'idle'
        siriTimer = null
      }, 3000)
    } catch (e: any) {
      siriState = 'error'
      siriStatus = i18n.t('settings.siri_error')
      console.error('Siri shortcut install error:', e)
      siriTimer = setTimeout(() => {
        siriStatus = ''
        siriState = 'idle'
        siriTimer = null
      }, 5000)
    }
  }
  let downloadQuality = $state<DownloadQuality>(getDownloadQuality())

  // NOTE: the crossfade slider in the template binds to
  // `audioState.crossfadeDuration` (which the audio engine does honour).
  // This local was a leftover from before that existed.


  let qualityOptions = $derived<Array<{ value: DownloadQuality; label: string }>>([
    { value: 'bestaudio', label: i18n.t('settings.quality_best') },
    { value: '192k', label: i18n.t('settings.quality_high') },
    { value: '128k', label: i18n.t('settings.quality_standard') },
  ])

  function selectQuality(value: DownloadQuality) {
    downloadQuality = value
    setDownloadQuality(downloadQuality)
  }

  const models = [
    { id: 'ollama/llama3', name: 'Llama 3 (Local)' },
    { id: 'openai/gpt-4o', name: 'GPT-4o (Cloud)' },
    { id: 'anthropic/claude-3-opus', name: 'Claude 3 Opus (Cloud)' },
  ]

  // System-1 (Laya) fast-brain toggle
  let useSystemOne = $state(false)
  let systemOneUrl = $state(DEFAULT_SYSTEM_ONE_URL)
  let systemOneStatus = $state<'unknown' | 'running' | 'idle' | 'not_installed' | 'error'>('unknown')
  let systemOneLoading = $state(false)

  async function loadSystemOneStatus() {
    if (!isTauri()) return
    try {
      const s = (await call('get_system_one_status')) as {
        enabled: boolean
        reachable: boolean
        installed: boolean
        url: string
      }
      useSystemOne = s.enabled
      systemOneUrl = s.url || DEFAULT_SYSTEM_ONE_URL
      if (s.reachable) {
        systemOneStatus = 'running'
      } else if (!s.enabled) {
        systemOneStatus = s.installed ? 'idle' : 'not_installed'
      } else {
        systemOneStatus = 'error'
      }
    } catch (e) {
      console.error('Failed to load System-1 status:', e)
      systemOneStatus = useSystemOne ? 'error' : 'idle'
    }
  }

  async function toggleSystemOne() {
    if (!isTauri()) return
    systemOneLoading = true
    try {
      await call('set_system_one_enabled', { enabled: useSystemOne })
      await loadSystemOneStatus()
      settingsStatus = useSystemOne
        ? i18n.t('settings.system_one_enabled')
        : i18n.t('settings.system_one_disabled')
    } catch (e) {
      useSystemOne = !useSystemOne
      settingsStatus = i18n.t('settings.status_save_failed', { error: e })
    } finally {
      systemOneLoading = false
    }
    setTimeout(() => { settingsStatus = '' }, 4000)
  }

  function openLayaInstallGuide() {
    window.open('https://github.com/receptron/laya', '_blank')
  }
  $effect(() => {
    // track both
    const curModel = agentModel
    const curUrl = apiBaseUrl

    if (!settingsLoaded || !authState.canWrite) return
    if (curModel === lastSavedModel && curUrl === lastSavedBaseUrl) return

    scheduleSaveAgentSettings()
  })

  let showCustomAlert = $state(false)
  let customAlertMessage = $state('')

  function showAlert(message: string) {
    customAlertMessage = message
    showCustomAlert = true
  }

  /** Per-track data this app caches in localStorage. */
  const CACHE_KEY_PREFIXES = ['omni_ai_analysis_', 'lyricsCache_', 'lyricsOffset_']

  function cachedKeys(): string[] {
    if (typeof localStorage === 'undefined') return []
    const keys: string[] = []
    try {
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i)
        if (key && CACHE_KEY_PREFIXES.some((p) => key.startsWith(p))) keys.push(key)
      }
    } catch {
      // Storage unavailable
    }
    return keys
  }

  function refreshCacheSize() {
    let bytes = 0
    for (const key of cachedKeys()) {
      bytes += key.length + (safeLocalGet(key)?.length ?? 0)
    }
    cacheSize =
      bytes === 0 ? '0 KB' : bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`
  }

  async function handleClearCache() {
    // This used to only show a success message without clearing anything.
    for (const key of cachedKeys()) safeLocalRemove(key)
    refreshCacheSize()
    showAlert(i18n.t('settings.cache_cleared'))
  }

  let isScanning = $state(false)

  async function handleAddLibraryFolder() {
    try {
      isScanning = true
      const count = (await call('scan_folder')) as number
      if (count > 0) {
        showAlert(i18n.t('settings.scan_success', { count }))
        await loadLibraryFolders()
        window.dispatchEvent(new CustomEvent('reloadTracks'))
      }
    } catch (err) {
      showAlert(i18n.t('settings.scan_error', { error: String(err) }))
    } finally {
      isScanning = false
    }
  }

  async function handleRemoveFolder(id: string) {
    try {
      await call('remove_library_folder', { folderId: id })
      await loadLibraryFolders()
    } catch (err) {
      showAlert(i18n.t('settings.remove_folder_error', { error: String(err) }))
    }
  }

  let agentMemories: { id: string; type: string; content: string; created_at: number }[] = $state([])

  async function handleDeleteMemory(id: string) {
    if (!authState.canWrite) return
    try {
      await call('delete_agent_memory', { id })
      await loadAgentMemories()
    } catch (err) {
      showAlert(String(err))
    }
  }

  async function handleClearMemories() {
    if (!authState.canWrite) return
    try {
      await call('clear_agent_memories')
      await loadAgentMemories()
    } catch (err) {
      showAlert(String(err))
    }
  }

  function isHiddenSidebarItem(id: string): boolean {
    if (!isTauri() && id === 'shazam') return true
    if (!authState.canWrite && id === 'download') return true
    return false
  }

  function mergeSidebarOrderWithHidden(visibleOrder: string[]): string[] {
    const currentFull =
      settingsState.sidebarOrder && settingsState.sidebarOrder.length > 0
        ? [...settingsState.sidebarOrder]
        : [...DEFAULT_MENU_IDS]
    for (const id of DEFAULT_MENU_IDS) {
      if (!currentFull.includes(id)) currentFull.push(id)
    }
    const visibleQueue = [...visibleOrder]
    return currentFull.map((id) => {
      if (isHiddenSidebarItem(id)) return id
      return visibleQueue.shift() ?? id
    })
  }

  function getSidebarItems() {
    const baseIds = DEFAULT_MENU_IDS.filter((id) => !isHiddenSidebarItem(id))
    const order = settingsState.sidebarOrder
    // Return a COPY — callers below splice/assign into this array, and handing
    // out the shared DEFAULT_MENU_IDS constant let them corrupt it app-wide.
    if (!order || order.length === 0) return [...baseIds]

    const sorted = []
    const available = [...baseIds]
    for (const id of order) {
      if (isHiddenSidebarItem(id)) continue
      const idx = available.indexOf(id)
      if (idx !== -1) {
        sorted.push(available[idx])
        available.splice(idx, 1)
      }
    }
    sorted.push(...available)
    return sorted
  }

  let draggedIndex: number | null = $state(null)
  let overIndex: number | null = $state(null)
  let pointerActive = false

  function handlePointerDown(e: PointerEvent, index: number) {
    const target = e.currentTarget as HTMLElement
    target.setPointerCapture(e.pointerId)
    draggedIndex = index
    overIndex = index
    pointerActive = true
    document.documentElement.dataset.internalDrag = 'true'
  }

  function handlePointerMove(e: PointerEvent) {
    if (!pointerActive || draggedIndex === null) return
    // Find which item the pointer is over
    const listEl = document.querySelector('.sidebar-order-list')
    if (!listEl) return
    const children = Array.from(listEl.children) as HTMLElement[]
    for (let i = 0; i < children.length; i++) {
      const rect = children[i].getBoundingClientRect()
      if (e.clientY >= rect.top && e.clientY <= rect.bottom) {
        if (overIndex !== i) {
          overIndex = i
          // Perform live swap
          const items = getSidebarItems()
          const item = items.splice(draggedIndex, 1)[0]
          items.splice(i, 0, item)
          settingsState.saveSidebarOrder(mergeSidebarOrderWithHidden(items))
          draggedIndex = i
        }
        break
      }
    }
  }

  function handlePointerUp(e: PointerEvent) {
    if (!pointerActive) return
    const target = e.currentTarget as HTMLElement
    target.releasePointerCapture(e.pointerId)
    pointerActive = false
    draggedIndex = null
    overIndex = null
    delete document.documentElement.dataset.internalDrag
  }

  function moveSidebarItem(index: number, direction: number) {
    const items = getSidebarItems()
    const targetIndex = index + direction
    if (targetIndex < 0 || targetIndex >= items.length) return

    const temp = items[index]
    items[index] = items[targetIndex]
    items[targetIndex] = temp

    settingsState.saveSidebarOrder(mergeSidebarOrderWithHidden(items))
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && showCustomAlert) {
      showCustomAlert = false
    }
  }}
/>

<main class="settings-view">
  <header class="header">
    <div class="header-titles">
      <h1>{i18n.t('settings.title')}</h1>
      <span class="subtitle">{i18n.t('settings.subtitle')}</span>
    </div>
  </header>

  <div class="settings-content">
    <!-- Appearance & Language Settings -->
    <section class="settings-group glass">
      <div class="group-header">
        <Settings size="20" class="icon" />
        <h2>{i18n.t('settings.appearance')}</h2>
      </div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.language')}</span>
          <span class="description">{i18n.t('settings.language_desc')}</span>
        </div>
        <div class="setting-action">
          <OmniSelect
            class="settings-select"
            ariaLabel={i18n.t('settings.language')}
            value={i18n.locale}
            options={languageOptions}
            onchange={(lang) => selectLanguage(lang)}
            testId="settings-language-select"
          />
        </div>
      </div>
    </section>

    <!-- Sidebar Customization Settings -->
    <section class="settings-group glass">
      <div class="group-header">
        <MenuIcon size="20" class="icon" />
        <h2>{i18n.t('settings.sidebar_customization')}</h2>
      </div>
      <div class="setting-item" style="flex-direction: column; align-items: stretch; gap: 12px;">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.sidebar_order')}</span>
          <span class="description">{i18n.t('settings.sidebar_order_desc')}</span>
        </div>

        <div class="sidebar-order-list" role="list">
          {#each getSidebarItems() as itemId, index (itemId)}
            {@const visibleItems = getSidebarItems()}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <div 
              role="listitem"
              tabindex="0"
              class="sidebar-order-item" 
              class:dragging={draggedIndex === index}
              style="touch-action: none; user-select: none; -webkit-user-select: none;"
              onpointerdown={(e) => handlePointerDown(e, index)}
              onpointermove={handlePointerMove}
              onpointerup={handlePointerUp}
              onpointercancel={handlePointerUp}
              onkeydown={(e) => {
                if (e.key === 'ArrowUp') {
                  e.preventDefault()
                  moveSidebarItem(index, -1)
                } else if (e.key === 'ArrowDown') {
                  e.preventDefault()
                  moveSidebarItem(index, 1)
                }
              }}
            >
              <div style="display: flex; align-items: center; gap: 12px;">
                <GripVertical size={16} class="drag-handle" />
                <span class="item-name"
                  >{i18n.t(`sidebar.${itemId === 'library' ? 'all_tracks' : itemId}`)}</span
                >
              </div>
              <div class="sidebar-order-actions">
                <button
                  type="button"
                  class="api-key-btn"
                  disabled={index === 0}
                  aria-label={i18n.t('settings.move_up')}
                  title={i18n.t('settings.move_up')}
                  onpointerdown={(e) => e.stopPropagation()}
                  onclick={() => moveSidebarItem(index, -1)}
                >
                  <ArrowUp size={14} />
                </button>
                <button
                  type="button"
                  class="api-key-btn"
                  disabled={index === visibleItems.length - 1}
                  aria-label={i18n.t('settings.move_down')}
                  title={i18n.t('settings.move_down')}
                  onpointerdown={(e) => e.stopPropagation()}
                  onclick={() => moveSidebarItem(index, 1)}
                >
                  <ArrowDown size={14} />
                </button>
              </div>
            </div>
          {/each}
        </div>
      </div>
    </section>

    <!-- Library Settings -->
    <section class="settings-group glass">
      <div class="group-header">
        <Folder size="20" class="icon" />
        <h2>{i18n.t('settings.library_folders_title')}</h2>
      </div>
      <div class="setting-item" style="flex-direction: column; align-items: stretch; gap: 12px;">
        <div
          class="setting-info"
          style="flex-direction: row; justify-content: space-between; align-items: center;"
        >
          <div style="display: flex; flex-direction: column; gap: 4px;">
            <span class="setting-label">{i18n.t('settings.watched_folders')}</span>
            <span class="description">{i18n.t('settings.watched_folders_desc')}</span>
          </div>
          {#if isTauri()}
            <button class="btn-secondary small" onclick={handleAddLibraryFolder} disabled={isScanning}>
              {isScanning ? i18n.t('settings.scanning') : i18n.t('settings.add_folder')}
            </button>
          {/if}
        </div>

        <div class="folder-list">
          {#each libraryFolders as folder}
            <div class="folder-item">
              <span class="folder-path">{folder.path}</span>
              {#if isTauri()}
                <button class="btn-danger small" onclick={() => handleRemoveFolder(folder.id)}
                  >{i18n.t('settings.remove')}</button
                >
              {/if}
            </div>
          {/each}
          {#if libraryFolders.length === 0}
            <div class="folder-empty">{i18n.t('settings.no_folders')}</div>
          {/if}
        </div>
      </div>
      <div class="divider"></div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.audio_cache')}</span>
          <span class="description">{i18n.t('settings.audio_cache_desc', { size: cacheSize })}</span
          >
        </div>
        <div class="setting-action">
          <button class="btn-danger small" onclick={handleClearCache}
            >{i18n.t('settings.clear_cache')}</button
          >
        </div>
      </div>
    </section>

    <!-- Agent & AI Settings -->
    <section class="settings-group glass">
      <div class="group-header">
        <Bot size="20" class="icon" />
        <h2>{i18n.t('settings.ai_librarian')}</h2>
      </div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.active_model')}</span>
          <span class="description">{i18n.t('settings.active_model_desc')}</span>
        </div>
        <div class="setting-action">
          <input
            type="text"
            list="models-list"
            bind:value={agentModel}
            onblur={flushAgentSettings}
            disabled={!authState.canWrite}
            placeholder="e.g. ollama/llama3"
            aria-label={i18n.t('settings.active_model')}
            class="model-input"
          />
          <datalist id="models-list">
            {#each models as model}
              <option value={model.id}>{model.name}</option>
            {/each}
          </datalist>
          <div class="model-hint">
            <span class="hint-label">{i18n.t('settings.format_label')}</span>
            <code>ollama/model</code> — Ollama local &nbsp;|&nbsp;
            <code>openai/model</code> — OpenAI / Proxy API
            <br/>
            <span class="hint-label">{i18n.t('settings.proxy_label')}</span>
            <code>openai/&lt;proxy_model_name&gt;</code> — {i18n.t('settings.proxy_hint')}
          </div>
        </div>
      </div>
      <div class="divider"></div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.api_base_url_label')}</span>
          <span class="description">{i18n.t('settings.api_base_url_desc')}</span>
        </div>
        <div class="setting-action">
          <input
            type="text"
            bind:value={apiBaseUrl}
            onblur={flushAgentSettings}
            disabled={!authState.canWrite}
            placeholder={DEFAULT_API_BASE_URL}
            aria-label={i18n.t('settings.api_base_url_label')}
            class="model-input"
            style="width: 250px"
          />
        </div>
      </div>
      <div class="divider"></div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.api_key_label')}</span>
          <span class="description">{i18n.t('settings.api_key_label_desc')}</span>
        </div>
        <div class="setting-action row">
          <!-- The key lives in the OS keychain and never enters the WebView, so
               reading and writing it are desktop-only. In a browser the field
               claimed no key was stored even when one was, and saving failed.
               The key still applies to AI calls made from here — Rust resolves
               it server-side. -->
          {#if !isTauri()}
            <span class="description">{i18n.t('settings.keychain_desc')}</span>
          {:else}
          <div class="api-key-row">
            <input
              type={showApiKey ? 'text' : 'password'}
              placeholder={apiKeyStored ? i18n.t('settings.keychain_placeholder') : 'sk-...'}
              aria-label={i18n.t('settings.api_key_label')}
              bind:value={apiKey}
              onkeydown={(e) => {
                if (e.isComposing || e.keyCode === 229) return
                if (e.key === 'Enter' && apiKey.trim()) {
                  e.preventDefault()
                  saveApiKey()
                }
              }}
            />
            <button
              type="button"
              class="api-key-btn"
              onclick={() => (showApiKey = !showApiKey)}
              aria-label={showApiKey ? i18n.t('settings.api_key_hide') : i18n.t('settings.api_key_show')}
              title={showApiKey ? i18n.t('settings.api_key_hide') : i18n.t('settings.api_key_show')}
            >
              {#if showApiKey}<EyeOff size={14} />{:else}<Eye size={14} />{/if}
            </button>
            <button
              type="button"
              class="api-key-btn"
              disabled={!apiKey.trim()}
              onclick={saveApiKey}
            >
              {i18n.t('settings.api_key_save')}
            </button>
            {#if apiKeyStored}
              <button type="button" class="api-key-btn danger" onclick={clearApiKey}>
                {i18n.t('settings.api_key_clear')}
              </button>
            {/if}
          </div>
          {#if apiKeyStatus}
            <span class="api-key-status">{apiKeyStatus}</span>
          {/if}
          {/if}
          {#if settingsStatus}
            <span class="api-key-status">{settingsStatus}</span>
          {/if}
        </div>
      </div>
      <div class="divider"></div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.system_one_label')}</span>
          <span class="description">{i18n.t('settings.system_one_desc')}</span>
          {#if isTauri()}
            <span class="system-one-url">{systemOneUrl}</span>
          {/if}
        </div>
        <div class="setting-action row">
          {#if !isTauri()}
            <span class="description">{i18n.t('settings.desktop_only_desc')}</span>
          {:else}
            <label class="toggle-switch" class:loading={systemOneLoading} aria-label={i18n.t('settings.system_one_label')}>
              <input
                type="checkbox"
                role="switch"
                aria-label={i18n.t('settings.system_one_label')}
                bind:checked={useSystemOne}
                onchange={toggleSystemOne}
                disabled={systemOneLoading}
              />
              <span class="toggle-slider"></span>
            </label>
            <span class="system-one-badge {systemOneStatus}">
              {#if systemOneStatus === 'running'}
                <Cpu size={14} />
                {i18n.t('settings.system_one_running')}
              {:else if systemOneStatus === 'idle' || systemOneStatus === 'not_installed'}
                {i18n.t('settings.system_one_idle')}
              {:else if systemOneStatus === 'error'}
                {i18n.t('settings.system_one_error')}
              {:else}
                {i18n.t('settings.system_one_checking')}
              {/if}
            </span>
            {#if systemOneStatus === 'not_installed' || systemOneStatus === 'error'}
              <button type="button" class="api-key-btn" onclick={openLayaInstallGuide}>
                <ExternalLink size={14} />
                {i18n.t('settings.system_one_install')}
              </button>
            {/if}
          {/if}
        </div>
      </div>
      <div class="divider"></div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.auto_fix_meta')}</span>
          <span class="description">{i18n.t('settings.auto_fix_meta_desc')}</span>
        </div>
        <div class="setting-action">
          <label class="toggle-switch" aria-label={i18n.t('settings.auto_fix_meta')}>
            <input
              type="checkbox"
              role="switch"
              aria-label={i18n.t('settings.auto_fix_meta')}
              bind:checked={autoDownload}
              onchange={() => setAutoFixMetadata(autoDownload)}
            />
            <span class="toggle-slider"></span>
          </label>
        </div>
      </div>
      <div class="divider"></div>
      {#if isTauri()}
        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">{i18n.t('settings.web_ui')}</span>
            <span class="description">{i18n.t('settings.web_ui_desc')}</span>
          </div>
          <div class="setting-action">
            <button type="button" class="api-key-btn" onclick={openWebUi}>{i18n.t('settings.open_browser')}</button>
            <button type="button" class="api-key-btn" onclick={copyWebUrl}>{i18n.t('settings.copy_link')}</button>
          </div>
        </div>

        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">{i18n.t('settings.allow_lan')}</span>
            <span class="description">{i18n.t('settings.allow_lan_desc')}</span>
          </div>
          <div class="setting-action">
            <label class="toggle-switch" aria-label={i18n.t('settings.allow_lan')}>
              <input
                type="checkbox"
                role="switch"
                aria-label={i18n.t('settings.allow_lan')}
                bind:checked={lanAccess}
                onchange={toggleLanAccess}
              />
              <span class="toggle-slider"></span>
            </label>
          </div>
        </div>

        {#if serverInfo?.lanPending}
          <span class="api-key-status status-with-icon">
            <AlertTriangle size={14} aria-hidden="true" />
            {i18n.t('settings.restart_required')}
          </span>
        {:else if serverInfo?.lan}
          <div class="setting-item">
            <div class="setting-info">
              <span class="setting-label">{i18n.t('settings.lan_link')}</span>
              <span class="description">
                {#if serverInfo.lanUrl}
                  {i18n.t('settings.lan_link_desc', { url: `http://${serverInfo.lanIp}:${serverInfo.port}` })}
                {:else}
                  {i18n.t('settings.no_lan_ip')}
                {/if}
              </span>
            </div>
            <div class="setting-action">
              <button
                type="button"
                class="api-key-btn"
                onclick={copyLanUrl}
                disabled={!serverInfo.lanUrl}>{i18n.t('settings.copy_lan_link')}</button
              >
            </div>
          </div>

          <!-- Guest Mode Card -->
          <div class="setting-item">
            <div class="setting-info">
              <span class="setting-label">{i18n.t('settings.guest_mode_title')}</span>
              <span class="description">{i18n.t('settings.guest_mode_desc')}</span>
            </div>
            <div class="setting-action">
              <label class="toggle-switch" aria-label={i18n.t('settings.guest_mode_title')}>
                <input
                  type="checkbox"
                  role="switch"
                  aria-label={i18n.t('settings.guest_mode_title')}
                  bind:checked={guestAccess}
                  onchange={toggleGuestAccess}
                />
                <span class="toggle-slider"></span>
              </label>
            </div>
          </div>

          {#if guestAccess}
            <div class="guest-card glass">
              {#if serverInfo.guestLanUrl}
                {#if guestQrSvg}
                  <div class="guest-qr-container">
                    <div class="pairing-qr">
                      {@html guestQrSvg}
                    </div>
                    <span class="pairing-hint">{i18n.t('settings.scan_qr_hint')}</span>
                  </div>
                {/if}
                <div class="guest-details">
                  <div class="guest-url-row">
                    <code class="guest-url-code">{serverInfo.guestLanUrl}</code>
                    <button type="button" class="api-key-btn" onclick={copyGuestUrl}>
                      {i18n.t('settings.copy_guest_link')}
                    </button>
                  </div>
                  <div class="guest-rotate-row">
                    <button
                      type="button"
                      class="btn-secondary btn-sm"
                      disabled={rotatingGuestToken}
                      onclick={handleRotateGuestToken}
                    >
                      {rotatingGuestToken ? i18n.t('settings.rotating') : i18n.t('settings.rotate_guest_token')}
                    </button>
                  </div>
                </div>
              {:else}
                <span class="description">{i18n.t('settings.no_lan_ip')}</span>
              {/if}
            </div>
          {/if}
        {/if}

        {#if webUiStatus}
          <span class="api-key-status">{webUiStatus}</span>
        {/if}

        <div class="divider"></div>

        <!-- Remote agent pairing -->
        <div class="setting-item" style="flex-direction: column; align-items: flex-start; gap: 16px;">
          <div class="setting-info" style="width: 100%;">
            <span class="setting-label">{i18n.t('settings.remote_pairing')}</span>
            <span class="description">{i18n.t('settings.remote_pairing_desc')}</span>
          </div>
          <div style="display: flex; gap: 12px; flex-wrap: wrap; align-items: center;">
            <OmniSelect
              size="sm"
              minMenuWidth={150}
              bind:value={pairingPermission}
              ariaLabel={i18n.t('settings.remote_pairing')}
              options={pairingPermissionOptions}
              testId="pairing-permission-select"
            />
            <button type="button" class="api-key-btn" onclick={createPairingSession}>
              {i18n.t('settings.generate_pairing_code')}
            </button>
            <button type="button" class="api-key-btn" onclick={loadPairedDevices}>
              {i18n.t('settings.refresh_devices')}
            </button>
          </div>

          {#if pairingSession}
            <div class="pairing-code-card">
              <div class="pairing-code">{pairingSession.code}</div>
              {#if pairingQrSvg}
                <div class="pairing-qr">{@html pairingQrSvg}</div>
              {/if}
              <div class="pairing-hint">
                {i18n.t('settings.run_on_cli')}
                <code>omnimusic pair --host {serverInfo?.lanIp || '127.0.0.1'} --code {pairingSession.code}</code>
              </div>
              <div class="pairing-hint">{i18n.t('settings.pairing_expires', { seconds: pairingSession.expires_in_seconds })}</div>
              <button type="button" class="api-key-btn" onclick={copyPairingCommand}>{i18n.t('settings.copy_command')}</button>
            </div>
          {/if}

          {#if pairingStatus}
            <span class="api-key-status">{pairingStatus}</span>
          {/if}

          {#if pairedDevices.length > 0}
            <div class="paired-device-list" style="width: 100%;">
              <span class="setting-label">{i18n.t('settings.paired_devices', { count: pairedDevices.length })}</span>
              {#each pairedDevices as device}
                <div class="paired-device-item">
                  <div class="device-info">
                    <strong>{device.name}</strong>
                    <span class="device-meta">{i18n.t('settings.device_permission', { perm: device.permission_level, id: device.id.slice(0, 8) })}</span>
                  </div>
                  <button
                    type="button"
                    class="api-key-btn"
                    style="background: transparent; color: var(--danger); border-color: var(--danger);"
                    onclick={() => revokeDevice(device.id)}
                  >
                    {i18n.t('settings.revoke')}
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        </div>

        <div class="divider"></div>
      {/if}

      {#if isTauri()}
        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">{i18n.t('settings.siri_shortcut')}</span>
            <span class="description">{i18n.t('settings.siri_shortcut_desc')}</span>
          </div>
          <div class="setting-action">
            <button type="button" class="btn-primary hover-lift press" onclick={installSiriShortcut}>
              {#if siriState === 'installing'}
                <Loader2 size={14} class="spin" aria-hidden="true" />
              {:else if siriState === 'done'}
                <Check size={14} aria-hidden="true" />
              {:else if siriState === 'error'}
                <AlertCircle size={14} aria-hidden="true" />
              {/if}
              {siriStatus || i18n.t('settings.siri_install_btn')}
            </button>
          </div>
        </div>
      {/if}
    </section>

    <!-- AI Memory Management -->
    {#if authState.canWrite}
      <section class="settings-group glass">
        <div class="group-header">
          <Database size="20" class="icon" />
          <h2>{i18n.t('settings.ai_memory')}</h2>
        </div>
        <div class="setting-item" style="flex-direction: column; align-items: flex-start; gap: 16px;">
          <div class="setting-info" style="width: 100%;">
            <span class="setting-label">{i18n.t('settings.ai_memory_label')}</span>
            <span class="description">{i18n.t('settings.ai_memory_desc')}</span>
          </div>
          <div class="memory-list" style="width: 100%; display: flex; flex-direction: column; gap: 8px; max-height: 300px; overflow-y: auto;">
            {#if agentMemories.length === 0}
              <div class="empty-state" style="color: var(--text-muted); font-size: 0.9rem; padding: 16px; text-align: center; border: 1px dashed var(--glass-border-strong); border-radius: 12px; background: rgba(255, 255, 255, 0.02);">
                {i18n.t('settings.ai_memory_empty')}
              </div>
            {:else}
              {#each agentMemories as mem}
                <div class="memory-item" style="display: flex; justify-content: space-between; align-items: center; padding: 12px 16px; background: rgba(255, 255, 255, 0.04); border: 1px solid var(--glass-border); border-radius: 10px; gap: 16px;">
                  <div class="mem-content" style="flex: 1; font-size: 0.92rem; line-height: 1.45; white-space: pre-wrap;">
                    {mem.content}
                  </div>
                  <button
                    type="button"
                    class="icon-btn small danger hover-scale"
                    onclick={() => handleDeleteMemory(mem.id)}
                    aria-label={i18n.t('common.delete')}
                    title={i18n.t('common.delete')}
                  >
                    <Trash2 size={15} aria-hidden="true" />
                  </button>
                </div>
              {/each}
            {/if}
          </div>
          {#if agentMemories.length > 0}
            <div style="width: 100%; display: flex; justify-content: flex-end; margin-top: 8px;">
              <button type="button" class="btn-danger small hover-lift press" onclick={handleClearMemories}>
                {i18n.t('settings.ai_memory_clear_all')}
              </button>
            </div>
          {/if}
        </div>
      </section>
    {/if}

    <!-- Download Preferences -->
    <section class="settings-group glass">
      <div class="group-header">
        <HardDrive size="20" class="icon" />
        <h2>{i18n.t('settings.download_prefs')}</h2>
      </div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.audio_quality')}</span>
          <span class="description">{i18n.t('settings.audio_quality_desc')}</span>
        </div>
        <div class="setting-action">
          <OmniSelect
            class="settings-select"
            ariaLabel={i18n.t('settings.audio_quality')}
            value={downloadQuality}
            options={qualityOptions}
            onchange={(val) => selectQuality(val)}
            testId="settings-quality-select"
          />
        </div>
      </div>
    </section>

    <!-- Playback Preferences -->
    <section class="settings-group glass">
      <div class="group-header">
        <PlayCircle size="20" class="icon" />
        <h2>{i18n.t('settings.playback_prefs')}</h2>
      </div>
      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.crossfade')}</span>
          <span class="description"
            >{i18n.t('settings.crossfade_desc')}
            <span style="color: var(--accent); font-weight: 600; font-size: 0.75rem;"
              >{audioState.crossfadeDuration}s</span
            ></span
          >
        </div>
        <div class="setting-action row">
          <!-- Crossfade is a property of the native engine: WebAudioPlayer has
               a single <audio> element and no second source to blend into, and
               the early-advance logic lives in the desktop-only engine position
               handler. The slider used to move here and do nothing at all. -->
          {#if isTauri()}
            <input
              type="range"
              min="0"
              max="12"
              step="1"
              aria-label={i18n.t('settings.crossfade')}
              aria-valuetext={`${audioState.crossfadeDuration}s`}
              value={audioState.crossfadeDuration}
              oninput={(e) => audioState.setCrossfadeDuration(e.currentTarget.valueAsNumber)}
              style="width: 200px;"
            />
          {:else}
            <span class="description">{i18n.t('settings.desktop_only_desc')}</span>
          {/if}
        </div>
      </div>
    </section>
  </div>

  {#if showCustomAlert}
    <div
      use:portalToBody
      class="modal-backdrop fade-in"
      role="dialog"
      aria-modal="true"
      aria-labelledby="settings-alert-modal-title"
      tabindex="-1"
      onclick={(e) => {
        if (e.target === e.currentTarget) showCustomAlert = false
      }}
      onkeydown={(e) => {
        if (e.key === 'Escape') showCustomAlert = false
      }}
    >
      <div class="modal-content glass pop-in">
        <h2 id="settings-alert-modal-title">Omni Music</h2>
        <p style="margin: 16px 0; color: var(--text-main); text-align: center;">
          {customAlertMessage}
        </p>
        <div class="modal-actions">
          <button
            class="btn-primary press"
            style="width: 100%; justify-content: center;"
            onclick={() => (showCustomAlert = false)}>{i18n.t('common.ok')}</button
          >
        </div>
      </div>
    </div>
  {/if}
</main>

<style>
  .api-key-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .api-key-btn {
    padding: 6px 14px;
    border-radius: 999px;
    border: 1px solid var(--glass-border-strong);
    background: rgba(255, 255, 255, 0.04);
    color: var(--text-h);
    cursor: pointer;
    white-space: nowrap;
    font-size: 12.5px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    transition: background 0.18s ease, border-color 0.18s ease, color 0.18s ease;
  }
  .api-key-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .sidebar-order-actions {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .api-key-btn:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.1);
    border-color: rgba(255, 255, 255, 0.22);
  }
  .api-key-btn.danger {
    color: #ff7b7b;
    border-color: rgba(255, 107, 107, 0.34);
    background: rgba(255, 69, 58, 0.12);
  }
  .api-key-btn.danger:hover:not(:disabled) {
    background: rgba(255, 69, 58, 0.22);
  }
  .api-key-status {
    display: block;
    margin-top: 6px;
    font-size: 12px;
    color: var(--accent);
  }

  .settings-view {
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    min-width: 0;
    height: 100%;
    padding: 28px 32px;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    margin-bottom: 24px;
  }

  .header-titles h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.15;
    color: var(--text-h);
  }

  .subtitle {
    font-size: 13.5px;
    color: var(--text-secondary);
    margin-top: 4px;
    display: block;
  }

  .settings-content {
    display: flex;
    flex-direction: column;
    gap: 24px;
    max-width: 840px;
    padding-bottom: 160px;
  }

  .settings-group {
    border-radius: 16px;
    padding: 24px;
    display: flex;
    flex-direction: column;
  }

  .group-header {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 24px;
    color: var(--accent);
  }

  .group-header h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 600;
    color: var(--text-h);
  }

  .setting-item {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    padding: 8px 0;
    gap: 24px;
    flex-wrap: wrap;
  }

  .setting-info {
    display: flex;
    flex-direction: column;
    gap: 4px;
    flex: 1;
    min-inline-size: min(200px, 100%);
  }

  .setting-info .setting-label {
    font-size: 15px;
    font-weight: 500;
    color: var(--text-h);
  }

  .setting-info .description {
    font-size: 13px;
    color: var(--text-muted);
  }

  .setting-action {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    align-items: safe center;
    gap: 8px;
    min-inline-size: 0;
    max-inline-size: 100%;
  }

  .setting-action.row {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
    align-items: safe center;
    min-inline-size: 0;
    max-inline-size: 100%;
  }

  input[type='range'] {
    max-inline-size: 100%;
  }

  input[type='text'],
  input[type='password'] {
    background: var(--surface-input);
    border: 1px solid var(--glass-border-strong);
    color: var(--text-h);
    padding: 9px 14px;
    border-radius: 10px;
    font-size: 13.5px;
    width: 250px;
    outline: none;
    transition: border-color 0.2s ease, box-shadow 0.2s ease;
  }

  input[type='text']:focus,
  input[type='password']:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }

  input[type='password'] {
    font-family: var(--font-mono);
    letter-spacing: 2px;
  }

  :global(.settings-select) {
    width: 280px;
  }

  .divider {
    height: 1px;
    background: var(--glass-border);
    margin: 16px 0;
  }

  .folder-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: rgba(0, 0, 0, 0.2);
    padding: 12px;
    border-radius: 8px;
  }
  .folder-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 8px 12px;
    background: rgba(255, 255, 255, 0.05);
    border-radius: 6px;
  }
  .folder-path {
    font-size: 13px;
    color: var(--text-h);
    word-break: break-all;
  }
  .folder-empty {
    font-size: 13px;
    color: var(--text-muted);
    text-align: center;
    padding: 12px;
  }

  .sidebar-order-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--glass-surface);
    border: 1px solid var(--glass-border);
    border-radius: 12px;
    padding: 12px;
  }

  .sidebar-order-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 10px 16px;
    background: var(--glass-raised);
    border-radius: 8px;
    transition: background 0.2s, transform 0.15s, box-shadow 0.15s;
    cursor: grab;
  }

  .sidebar-order-item:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .sidebar-order-item.dragging {
    opacity: 0.85;
    cursor: grabbing;
    background: rgba(255, 255, 255, 0.12);
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.3);
    transform: scale(1.02);
    z-index: 10;
    position: relative;
  }

  :global(.drag-handle) {
    cursor: grab;
    color: var(--text-secondary);
    opacity: 0.5;
    transition: opacity 0.2s;
  }

  .sidebar-order-item:hover :global(.drag-handle) {
    opacity: 1;
  }

  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(5, 6, 9, 0.72);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    align-items: safe center;
    justify-content: center;
    padding: 20px;
    overflow-y: auto;
    overscroll-behavior: contain;
    z-index: 9999;
  }

  .modal-content {
    background: var(--surface-modal);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    padding: 24px;
    border-radius: 16px;
    width: min(360px, 100%);
    max-height: min(88vh, 100%);
    max-block-size: min(88dvh, 100%);
    overflow-y: auto;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
    align-items: center;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
  }

  .modal-content h2 {
    margin: 0;
    font-size: 17px;
    font-weight: 700;
    color: var(--text-h);
  }

  .modal-actions {
    display: flex;
    gap: 12px;
    justify-content: flex-end;
    margin-top: 20px;
    width: 100%;
  }

  .model-hint {
    margin-top: 8px;
    font-size: 11px;
    color: rgba(255, 255, 255, 0.4);
    line-height: 1.6;
  }

  .model-hint code {
    background: rgba(255, 255, 255, 0.08);
    padding: 1px 5px;
    border-radius: 4px;
    font-size: 10.5px;
    color: rgba(255, 255, 255, 0.6);
  }

  .model-hint .hint-label {
    font-weight: 600;
    color: rgba(255, 255, 255, 0.5);
  }

  .pairing-code-card {
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    border-radius: 12px;
    padding: 16px;
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 12px;
    align-items: flex-start;
  }

  .pairing-qr {
    align-self: center;
    background: white;
    border-radius: 8px;
    padding: 8px;
    line-height: 0;
  }

  .pairing-qr :global(svg) {
    width: 180px;
    height: 180px;
    display: block;
  }

  .pairing-code {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    font-size: 28px;
    letter-spacing: 4px;
    font-weight: 700;
    color: var(--accent);
    text-align: center;
    user-select: all;
  }

  .pairing-hint {
    font-size: 13px;
    color: var(--text-h);
    line-height: 1.5;
  }

  .pairing-hint code {
    background: rgba(255, 255, 255, 0.08);
    padding: 2px 6px;
    border-radius: 4px;
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    font-size: 12px;
  }

  .paired-device-list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .paired-device-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    background: var(--glass-raised);
    border: 1px solid var(--glass-border);
    border-radius: 10px;
    padding: 10px 12px;
  }

  .device-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .device-meta {
    font-size: 12px;
    color: var(--text-h);
  }

  /* Guest Mode Card */
  .guest-card {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 16px;
    border-radius: 12px;
    background: rgba(255, 255, 255, 0.03);
    border: 1px solid var(--glass-border);
    margin-top: 8px;
    width: 100%;
    box-sizing: border-box;
  }

  .guest-qr-container {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }

  .guest-details {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .guest-url-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    background: rgba(0, 0, 0, 0.2);
    padding: 8px 12px;
    border-radius: 8px;
  }

  .guest-url-code {
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    font-size: 13px;
    color: var(--accent);
    word-break: break-all;
    flex: 1;
  }

  .guest-rotate-row {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }

  .btn-sm {
    padding: 6px 12px;
    font-size: 12px;
  }

  .system-one-url {
    display: block;
    font-size: 11px;
    color: var(--text-muted, rgba(255, 255, 255, 0.5));
    margin-top: 4px;
    font-family: monospace;
  }

  .system-one-badge {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    padding: 4px 8px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.06);
  }

  .system-one-badge.running {
    color: #69db7c;
    background: rgba(105, 219, 124, 0.12);
  }

  .system-one-badge.idle {
    color: var(--text-muted);
  }

  .system-one-badge.error {
    color: #ff8787;
    background: rgba(255, 135, 135, 0.12);
  }

  .toggle.loading {
    opacity: 0.6;
    pointer-events: none;
  }

  .status-with-icon {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  :global(.spin) {
    animation: settingsSpin 1s linear infinite;
  }

  @keyframes settingsSpin {
    from {
      transform: rotate(0deg);
    }
    to {
      transform: rotate(360deg);
    }
  }

  @container app-main (inline-size < 640px) {
    .settings-view {
      padding: 20px 16px;
    }

    .settings-group {
      padding: 18px 16px;
    }

    .header-titles h1 {
      font-size: 24px;
    }

    input[type='text'],
    input[type='password'],
    .model-input,
    :global(.settings-select) {
      width: 100% !important;
      max-width: 100%;
      box-sizing: border-box;
    }

    .api-key-row {
      flex-wrap: wrap;
      width: 100%;
    }
  }

  @media (max-width: 720px) {
    .settings-view {
      padding: 20px 16px;
    }

    .settings-group {
      padding: 18px 16px;
    }

    .header-titles h1 {
      font-size: 28px;
    }

    input[type='text'],
    input[type='password'],
    .model-input,
    :global(.settings-select) {
      width: 100% !important;
      max-width: 100%;
      box-sizing: border-box;
    }

    .api-key-row {
      flex-wrap: wrap;
      width: 100%;
    }
  }

  @media (max-width: 400px) {
    .settings-view {
      padding: 16px 12px;
    }

    .settings-group {
      padding: 14px 12px;
    }

    .header-titles h1 {
      font-size: 24px;
    }
  }
</style>
