<script lang="ts">
  import { call, isTauri } from '../backend'
  import {
    Settings,
    Folder,
    Database,
    Bot,
    Check,
    HardDrive,
    ChevronDown,
    PlayCircle,
    ArrowUp,
    ArrowDown,
    Menu as MenuIcon,
    GripVertical,
  } from '@lucide/svelte'
  import { open as openDialog } from '@tauri-apps/plugin-dialog'
  import { audioState } from '../audio.svelte.ts'
  import { settingsState, DEFAULT_MENU_IDS, DEFAULT_API_BASE_URL, DEFAULT_AGENT_MODEL, getDownloadQuality, setDownloadQuality, getAutoFixMetadata, setAutoFixMetadata, type DownloadQuality } from '../settingsState.svelte.ts'

  let libraryFolders: { id: string; path: string }[] = $state([])

  import { i18n } from '../i18n/index.svelte.ts'
  import type { Locale } from '../i18n/index.svelte.ts'
  import QRCode from 'qrcode'
  import DOMPurify from 'dompurify'

  let isLanguageOpen = $state(false)
  function selectLanguage(lang: Locale) {
    i18n.setLocale(lang)
    isLanguageOpen = false
  }

  async function loadLibraryFolders() {
    try {
      const folders = (await call('get_library_folders')) as [string, string][]
      libraryFolders = folders.map((f) => ({ id: f[0], path: f[1] }))
    } catch (err) {
      console.error(err)
    }
  }

  async function loadAgentMemories() {
    try {
      agentMemories = await call('get_agent_memories') as any[]
    } catch (err) {
      console.error(err)
    }
  }

  $effect(() => {
    loadLibraryFolders()
    loadAgentMemories()
    refreshCacheSize()
    syncApiKeyState()
    loadServerInfo()
    loadAgentSettings()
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

  async function loadAgentSettings() {
    try {
      const s = (await call('get_agent_settings')) as {
        agent_model: string
        api_base_url: string
      }
      agentModel = s.agent_model || DEFAULT_AGENT_MODEL
      apiBaseUrl = s.api_base_url || DEFAULT_API_BASE_URL
      // One-time migration from the localStorage era.
      const legacyModel = localStorage.getItem('agentModel')
      const legacyUrl = localStorage.getItem('apiBaseUrl')
      if (legacyModel || legacyUrl) {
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

  async function saveAgentSettings() {
    if (!settingsLoaded) return
    try {
      await call('set_agent_settings', { agentModel, apiBaseUrl })
      settingsStatus = 'Đã lưu — áp dụng cho cả bản desktop và bản web.'
    } catch (e) {
      settingsStatus = `Không lưu được: ${e}`
    }
    setTimeout(() => { settingsStatus = '' }, 4000)
  }
  // The API key is NEVER kept in the WebView. It is written straight to the OS
  // keychain and this field is cleared; anything reading localStorage (XSS, a
  // prompt-injected agent turn) can no longer find a secret to exfiltrate.
  let apiKey = $state('')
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
    try {
      await call('set_api_key', { key: apiKey })
      apiKeyStored = apiKey.trim().length > 0
      apiKey = ''
      apiKeyStatus = apiKeyStored
        ? i18n.t('settings.api_key_saved')
        : i18n.t('settings.api_key_cleared')
    } catch (e) {
      apiKeyStatus = String(e)
    }
    setTimeout(() => { apiKeyStatus = '' }, 4000)
  }

  async function clearApiKey() {
    apiKey = ''
    await saveApiKey()
  }
  // Persisted and actually honoured by download_youtube (was a dead toggle).
  let autoDownload = $state(getAutoFixMetadata())
  let siriStatus = $state('')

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
  }
  let serverInfo = $state<ServerInfo | null>(null)
  let lanAccess = $state(false)

  async function loadServerInfo() {
    if (!isTauri()) return
    try {
      serverInfo = (await call('get_server_info')) as ServerInfo
      lanAccess = serverInfo?.lanEnabled ?? false
    } catch (e) {
      console.warn('server info unavailable:', e)
    }
  }

  async function toggleLanAccess() {
    try {
      await call('set_lan_access', { enabled: lanAccess })
      // Re-read rather than patching locally: only the backend knows whether
      // a restart is still pending for the new value to take effect.
      await loadServerInfo()
      webUiStatus = lanAccess
        ? 'Đã bật. Khởi động lại ứng dụng để các máy khác truy cập được.'
        : 'Đã tắt. Khởi động lại ứng dụng để chỉ còn máy này truy cập được.'
    } catch (e) {
      lanAccess = !lanAccess // revert the optimistic flip
      webUiStatus = `Không lưu được: ${e}`
    }
    setTimeout(() => { webUiStatus = '' }, 8000)
  }

  async function copyLanUrl() {
    if (!serverInfo?.lanUrl) return
    try {
      await navigator.clipboard.writeText(serverInfo.lanUrl)
      webUiStatus = 'Đã sao chép liên kết LAN (kèm token) — gửi cho máy cùng mạng.'
    } catch {
      webUiStatus = serverInfo.lanUrl
    }
    setTimeout(() => { webUiStatus = '' }, 10000)
  }

  async function openWebUi() {
    try {
      await call('open_web_ui')
      webUiStatus = 'Đã mở trong trình duyệt.'
    } catch (e) {
      webUiStatus = `Không mở được: ${e}`
    }
    setTimeout(() => { webUiStatus = '' }, 4000)
  }

  async function copyWebUrl() {
    if (!serverInfo) return
    const url = `${serverInfo.url}/?token=${encodeURIComponent(serverInfo.token)}`
    try {
      await navigator.clipboard.writeText(url)
      webUiStatus = 'Đã sao chép liên kết (kèm token).'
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
      pairingStatus = `Không tạo được mã: ${e}`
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
      pairingStatus = 'Đã sao chép lệnh pair.'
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
      pairingStatus = `Không thu hồi được: ${e}`
    }
  }

  async function installSiriShortcut() {
    siriStatus = '⏳ Installing...';
    try {
      await call('install_siri_shortcut');
      siriStatus = '✅ Done!';
      setTimeout(() => { siriStatus = ''; }, 3000);
    } catch (e: any) {
      siriStatus = '❌ Error';
      console.error('Siri shortcut install error:', e);
      setTimeout(() => { siriStatus = ''; }, 5000);
    }
  }
  let downloadQuality = $state<DownloadQuality>(getDownloadQuality())

  // NOTE: the crossfade slider in the template binds to
  // `audioState.crossfadeDuration` (which the audio engine does honour).
  // This local was a leftover from before that existed.


  let isQualityOpen = $state(false)
  const qualityOptions = [
    { value: 'bestaudio', label: 'Best Audio (FLAC/WAV/320k)' },
    { value: '192k', label: 'High Quality (192kbps)' },
    { value: '128k', label: 'Standard Quality (128kbps)' },
  ]

  function selectQuality(value: string) {
    downloadQuality = value as DownloadQuality
    setDownloadQuality(downloadQuality)
    isQualityOpen = false
  }

  const models = [
    { id: 'ollama/llama3', name: 'Llama 3 (Local)' },
    { id: 'openai/gpt-4o', name: 'GPT-4o (Cloud)' },
    { id: 'anthropic/claude-3-opus', name: 'Claude 3 Opus (Cloud)' },
  ]

  // Persist model/base-url to the backend whenever they change, so every
  // client (desktop and browser) picks the change up.
  $effect(() => {
    // track both
    void agentModel
    void apiBaseUrl
    if (settingsLoaded) saveAgentSettings()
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
    const keys: string[] = []
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i)
      if (key && CACHE_KEY_PREFIXES.some((p) => key.startsWith(p))) keys.push(key)
    }
    return keys
  }

  function refreshCacheSize() {
    let bytes = 0
    for (const key of cachedKeys()) {
      bytes += key.length + (localStorage.getItem(key)?.length ?? 0)
    }
    cacheSize =
      bytes === 0 ? '0 KB' : bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`
  }

  async function handleClearCache() {
    // This used to only show a success message without clearing anything.
    for (const key of cachedKeys()) localStorage.removeItem(key)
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
    try {
      await call('delete_agent_memory', { id })
      await loadAgentMemories()
    } catch (err) {
      showAlert(String(err))
    }
  }

  async function handleClearMemories() {
    try {
      await call('clear_agent_memories')
      await loadAgentMemories()
    } catch (err) {
      showAlert(String(err))
    }
  }

  function getSidebarItems() {
    const order = settingsState.sidebarOrder
    // Return a COPY — callers below splice/assign into this array, and handing
    // out the shared DEFAULT_MENU_IDS constant let them corrupt it app-wide.
    if (!order || order.length === 0) return [...DEFAULT_MENU_IDS]

    const sorted = []
    const available = [...DEFAULT_MENU_IDS]
    for (const id of order) {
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
          settingsState.saveSidebarOrder(items)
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

    settingsState.saveSidebarOrder(items)
  }
</script>

<main class="settings-view">
  <header class="header">
    <div class="header-titles">
      <h1 class="text-gradient">{i18n.t('settings.title')}</h1>
      <span class="subtitle">{i18n.t('settings.subtitle')}</span>
    </div>
  </header>

  <div class="settings-content">
    <!-- Appearance & Language Settings -->
    <section
      class="settings-group glass"
      style="z-index: {isLanguageOpen ? 10 : 1}; position: relative; overflow: visible;"
    >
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
          <div class="custom-select">
            <button class="select-trigger" onclick={() => (isLanguageOpen = !isLanguageOpen)}>
              {i18n.locale === 'en'
                ? i18n.t('settings.language_en')
                : i18n.locale === 'zh'
                  ? i18n.t('settings.language_zh')
                  : i18n.t('settings.language_vi')}
              <ChevronDown size={16} />
            </button>
            {#if isLanguageOpen}
              <div
                class="backdrop"
                onclick={() => (isLanguageOpen = false)}
                onkeydown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') isLanguageOpen = false
                }}
                role="button"
                tabindex="-1"
                aria-label="Close"
              ></div>
              <div class="select-options fade-in">
                <button
                  class="option-item {i18n.locale === 'en' ? 'selected' : ''}"
                  onclick={() => selectLanguage('en')}
                >
                  {i18n.t('settings.language_en')}
                  {#if i18n.locale === 'en'}<Check size={16} class="check-icon" />{/if}
                </button>
                <button
                  class="option-item {i18n.locale === 'vi' ? 'selected' : ''}"
                  onclick={() => selectLanguage('vi')}
                >
                  {i18n.t('settings.language_vi')}
                  {#if i18n.locale === 'vi'}<Check size={16} class="check-icon" />{/if}
                </button>
                <button
                  class="option-item {i18n.locale === 'zh' ? 'selected' : ''}"
                  onclick={() => selectLanguage('zh')}
                >
                  {i18n.t('settings.language_zh')}
                  {#if i18n.locale === 'zh'}<Check size={16} class="check-icon" />{/if}
                </button>
              </div>
            {/if}
          </div>
        </div>
      </div>
    </section>

    <!-- Sidebar Customization Settings -->
    <section class="settings-group glass">
      <div class="group-header">
        <MenuIcon size="20" class="icon" />
        <h2>
          {i18n.t('settings.sidebar_customization') === 'settings.sidebar_customization'
            ? 'Sidebar Menu Order'
            : i18n.t('settings.sidebar_customization')}
        </h2>
      </div>
      <div class="setting-item" style="flex-direction: column; align-items: stretch; gap: 12px;">
        <div class="setting-info">
          <span class="setting-label"
            >{i18n.t('settings.sidebar_order') === 'settings.sidebar_order'
              ? 'Menu Order'
              : i18n.t('settings.sidebar_order')}</span
          >
          <span class="description"
            >{i18n.t('settings.sidebar_order_desc') === 'settings.sidebar_order_desc'
              ? 'Customize the order of items in the left sidebar.'
              : i18n.t('settings.sidebar_order_desc')}</span
          >
        </div>

        <div class="sidebar-order-list" role="list">
          {#each getSidebarItems() as itemId, index (itemId)}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div 
              role="listitem"
              class="sidebar-order-item" 
              class:dragging={draggedIndex === index}
              style="touch-action: none; user-select: none; -webkit-user-select: none;"
              onpointerdown={(e) => handlePointerDown(e, index)}
              onpointermove={handlePointerMove}
              onpointerup={handlePointerUp}
              onpointercancel={handlePointerUp}
            >
              <div style="display: flex; align-items: center; gap: 12px;">
                <GripVertical size={16} class="drag-handle" />
                <span class="item-name"
                  >{i18n.t(`sidebar.${itemId === 'library' ? 'all_tracks' : itemId}`)}</span
                >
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
          <button class="btn-secondary" onclick={handleAddLibraryFolder} disabled={isScanning}>
            {isScanning ? i18n.t('settings.scanning') : i18n.t('settings.add_folder')}
          </button>
        </div>

        <div class="folder-list">
          {#each libraryFolders as folder}
            <div class="folder-item">
              <span class="folder-path">{folder.path}</span>
              <button class="btn-danger" onclick={() => handleRemoveFolder(folder.id)}
                >{i18n.t('settings.remove')}</button
              >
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
          <button class="btn-danger" onclick={handleClearCache}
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
            placeholder="e.g. ollama/llama3"
            class="model-input"
          />
          <datalist id="models-list">
            {#each models as model}
              <option value={model.id}>{model.name}</option>
            {/each}
          </datalist>
          <div class="model-hint">
            <span class="hint-label">Format:</span>
            <code>ollama/model</code> — Ollama local &nbsp;|&nbsp;
            <code>openai/model</code> — OpenAI / Proxy API
            <br/>
            <span class="hint-label">Proxy:</span>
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
            placeholder={DEFAULT_API_BASE_URL}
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
            <span class="description"
              >Khoá API được lưu trong Keychain của máy, chỉ đặt được trên ứng dụng
              máy tính. Các yêu cầu AI từ trình duyệt vẫn dùng khoá đó.</span
            >
          {:else}
          <div class="api-key-row">
            <input
              type="password"
              placeholder={apiKeyStored ? '•••••••• (đã lưu trong Keychain)' : 'sk-...'}
              bind:value={apiKey}
              onkeydown={(e) => { if (e.key === 'Enter') saveApiKey() }}
            />
            <button type="button" class="api-key-btn" onclick={saveApiKey}>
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
          <span class="setting-label">{i18n.t('settings.auto_fix_meta')}</span>
          <span class="description">{i18n.t('settings.auto_fix_meta_desc')}</span>
        </div>
        <div class="setting-action">
          <label class="toggle">
            <input
              type="checkbox"
              bind:checked={autoDownload}
              onchange={() => setAutoFixMetadata(autoDownload)}
            />
            <span class="slider"></span>
          </label>
        </div>
      </div>
      <div class="divider"></div>
      {#if isTauri()}
        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">Bản web</span>
            <span class="description"
              >Mở giao diện này trong trình duyệt. Ứng dụng desktop vẫn làm phần việc
              native (quét đĩa, tải nhạc, AI), nên trình duyệt dùng được đầy đủ dữ liệu.</span
            >
          </div>
          <div class="setting-action">
            <button type="button" class="api-key-btn" onclick={openWebUi}>Mở trong trình duyệt</button>
            <button type="button" class="api-key-btn" onclick={copyWebUrl}>Sao chép liên kết</button>
          </div>
        </div>

        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">Cho phép máy khác trong mạng LAN</span>
            <span class="description"
              >Mặc định chỉ máy này mở được. Bật lên để điện thoại/laptop cùng mạng Wi-Fi
              vào nghe nhạc từ thư viện này — nhạc phát trên loa máy họ. Ai có liên kết
              (kèm token) đều vào được, kể cả sửa playlist và tải nhạc, nên chỉ bật ở
              mạng bạn tin tưởng.</span
            >
          </div>
          <div class="setting-action">
            <label class="toggle">
              <input type="checkbox" bind:checked={lanAccess} onchange={toggleLanAccess} />
              <span class="slider"></span>
            </label>
          </div>
        </div>

        {#if serverInfo?.lanPending}
          <span class="api-key-status">
            ⚠️ Cần khởi động lại ứng dụng để áp dụng.
          </span>
        {:else if serverInfo?.lan}
          <div class="setting-item">
            <div class="setting-info">
              <span class="setting-label">Liên kết cho máy khác</span>
              <span class="description">
                {#if serverInfo.lanUrl}
                  http://{serverInfo.lanIp}:{serverInfo.port} — mở link này trên máy
                  cùng mạng. Token đã nằm trong liên kết, chỉ cần dán vào trình duyệt.
                {:else}
                  Đang bật nhưng không tìm thấy địa chỉ LAN — máy này có thể chưa nối mạng.
                {/if}
              </span>
            </div>
            <div class="setting-action">
              <button
                type="button"
                class="api-key-btn"
                onclick={copyLanUrl}
                disabled={!serverInfo.lanUrl}>Sao chép liên kết LAN</button
              >
            </div>
          </div>
        {/if}

        {#if webUiStatus}
          <span class="api-key-status">{webUiStatus}</span>
        {/if}

        <div class="divider"></div>

        <!-- Remote agent pairing -->
        <div class="setting-item" style="flex-direction: column; align-items: flex-start; gap: 16px;">
          <div class="setting-info" style="width: 100%;">
            <span class="setting-label">Cặp nối agent từ xa</span>
            <span class="description">
              Tạo mã cặp nối 8 ký tự cho OmniMusicCLI. CLI chạy trên máy khác sẽ thiết lập
              khóa phiên (PAKE) qua WebSocket và lưu token vào keychain. Mức quyền mặc định là
              <em>read</em>; chọn <em>playback</em> nếu agent cần điều khiển phát nhạc,
              <em>write</em> nếu cần sửa thư viện/playlist.
            </span>
          </div>
          <div style="display: flex; gap: 12px; flex-wrap: wrap; align-items: center;">
            <select bind:value={pairingPermission} class="select-trigger">
              <option value="read">read</option>
              <option value="playback">playback</option>
              <option value="write">write</option>
            </select>
            <button type="button" class="api-key-btn" onclick={createPairingSession}>
              Tạo mã cặp nối
            </button>
            <button type="button" class="api-key-btn" onclick={loadPairedDevices}>
              Làm mới danh sách thiết bị
            </button>
          </div>

          {#if pairingSession}
            <div class="pairing-code-card">
              <div class="pairing-code">{pairingSession.code}</div>
              {#if pairingQrSvg}
                <div class="pairing-qr">{@html pairingQrSvg}</div>
              {/if}
              <div class="pairing-hint">
                Chạy trên máy CLI:
                <code>omnimusic pair --host {serverInfo?.lanIp || '127.0.0.1'} --code {pairingSession.code}</code>
              </div>
              <div class="pairing-hint">Mã hết hạn sau {pairingSession.expires_in_seconds}s.</div>
              <button type="button" class="api-key-btn" onclick={copyPairingCommand}>Sao chép lệnh</button>
            </div>
          {/if}

          {#if pairingStatus}
            <span class="api-key-status">{pairingStatus}</span>
          {/if}

          {#if pairedDevices.length > 0}
            <div class="paired-device-list" style="width: 100%;">
              <span class="setting-label">Thiết bị đã cặp ({pairedDevices.length})</span>
              {#each pairedDevices as device}
                <div class="paired-device-item">
                  <div class="device-info">
                    <strong>{device.name}</strong>
                    <span class="device-meta">quyền: {device.permission_level} · {device.id.slice(0, 8)}</span>
                  </div>
                  <button
                    type="button"
                    class="api-key-btn"
                    style="background: transparent; color: var(--danger); border-color: var(--danger);"
                    onclick={() => revokeDevice(device.id)}
                  >
                    Thu hồi
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        </div>

        <div class="divider"></div>
      {/if}

      <div class="setting-item">
        <div class="setting-info">
          <span class="setting-label">{i18n.t('settings.siri_shortcut')}</span>
          <span class="description">{i18n.t('settings.siri_shortcut_desc')}</span>
        </div>
        <div class="setting-action">
          <button class="btn-primary hover-lift press" onclick={installSiriShortcut}>
            {siriStatus || i18n.t('settings.siri_install_btn')}
          </button>
        </div>
      </div>
    </section>

    <!-- AI Memory Management -->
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
            <div class="empty-state" style="color: var(--text-muted); font-size: 0.9rem; padding: 16px; text-align: center; border: 1px dashed var(--border-color); border-radius: 8px;">
              {i18n.t('settings.ai_memory_empty')}
            </div>
          {:else}
            {#each agentMemories as mem}
              <div class="memory-item" style="display: flex; justify-content: space-between; align-items: center; padding: 12px 16px; background: rgba(255, 255, 255, 0.05); border-radius: 8px; gap: 16px;">
                <div class="mem-content" style="flex: 1; font-size: 0.95rem; line-height: 1.4; white-space: pre-wrap;">
                  {mem.content}
                </div>
                <button class="btn-icon danger hover-scale" onclick={() => handleDeleteMemory(mem.id)} title="Delete">
                  <svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"></path><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"></path><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"></path></svg>
                </button>
              </div>
            {/each}
          {/if}
        </div>
        {#if agentMemories.length > 0}
          <div style="width: 100%; display: flex; justify-content: flex-end; margin-top: 8px;">
            <button class="btn-primary danger hover-lift press" onclick={handleClearMemories}>
              {i18n.t('settings.ai_memory_clear_all')}
            </button>
          </div>
        {/if}
      </div>
    </section>

    <!-- Download Preferences -->
    <section
      class="settings-group glass"
      style="z-index: {isQualityOpen ? 10 : 1}; position: relative;"
    >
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
          <div class="custom-select">
            <button
              class="select-trigger"
              class:open={isQualityOpen}
              onclick={() => (isQualityOpen = !isQualityOpen)}
            >
              {qualityOptions.find((o) => o.value === downloadQuality)?.label}
              <ChevronDown size={16} />
            </button>
            {#if isQualityOpen}
              <div
                class="backdrop"
                onclick={() => (isQualityOpen = false)}
                onkeydown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') isQualityOpen = false
                }}
                role="button"
                tabindex="-1"
                aria-label="Close dropdown"
              ></div>
              <div class="select-options fade-in">
                {#each qualityOptions as option}
                  <button
                    class="option-item {downloadQuality === option.value ? 'selected' : ''}"
                    onclick={() => selectQuality(option.value)}
                  >
                    {option.label}
                    {#if downloadQuality === option.value}
                      <Check size={16} class="check-icon" />
                    {/if}
                  </button>
                {/each}
              </div>
            {/if}
          </div>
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
              value={audioState.crossfadeDuration}
              oninput={(e) => audioState.setCrossfadeDuration(e.currentTarget.valueAsNumber)}
              style="width: 200px;"
            />
          {:else}
            <span class="description">Chỉ có trên ứng dụng máy tính</span>
          {/if}
        </div>
      </div>
    </section>
  </div>

  {#if showCustomAlert}
    <div
      class="modal-backdrop fade-in"
      role="dialog"
      aria-modal="true"
      tabindex="-1"
      onclick={(e) => {
        if (e.target === e.currentTarget) showCustomAlert = false
      }}
      onkeydown={(e) => {
        if (e.key === 'Escape') showCustomAlert = false
      }}
    >
      <div class="modal-content glass pop-in">
        <h2>Omni Music</h2>
        <p style="margin: 16px 0; color: var(--text-primary); text-align: center;">
          {customAlertMessage}
        </p>
        <div class="modal-actions">
          <button
            class="btn-primary press"
            style="width: 100%; justify-content: center;"
            onclick={() => (showCustomAlert = false)}>OK</button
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
    padding: 6px 12px;
    border-radius: 6px;
    border: 1px solid var(--glass-border);
    background: transparent;
    color: var(--text-primary);
    cursor: pointer;
    white-space: nowrap;
    font-size: 12px;
  }
  .api-key-btn:hover { background: rgba(255, 255, 255, 0.08); }
  .api-key-btn.danger { color: #ff6b6b; }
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
    padding: 32px 48px;
    overflow-y: auto;
    box-sizing: border-box;
  }

  .header {
    margin-bottom: 32px;
  }

  .header-titles h1 {
    margin: 0;
    font-size: 38px;
    letter-spacing: -0.04em;
    color: var(--text-h);
  }

  .subtitle {
    font-size: 14px;
    color: var(--text-secondary);
    margin-top: 8px;
    display: block;
  }

  .settings-content {
    display: flex;
    flex-direction: column;
    gap: 32px;
    max-width: 800px;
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
    min-width: 200px;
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

  .setting-action.row {
    display: flex;
    gap: 12px;
    align-items: center;
  }

  input[type='text'],
  input[type='password'] {
    background: var(--glass-hover);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 8px 12px;
    border-radius: 8px;
    font-size: 13px;
    width: 250px;
    outline: none;
  }

  input[type='password'] {
    font-family: monospace;
    letter-spacing: 2px;
  }

  /* Custom Select Styles */
  .custom-select {
    position: relative;
    width: 280px;
  }

  .select-trigger {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.1);
    color: #fff;
    padding: 10px 14px;
    border-radius: 8px;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .select-trigger:hover,
  .select-trigger.open {
    background: rgba(255, 255, 255, 0.1);
    border-color: rgba(255, 255, 255, 0.2);
  }

  .backdrop {
    position: fixed;
    top: 0;
    left: 0;
    width: 100vw;
    height: 100vh;
    z-index: 90;
    cursor: default;
  }

  .select-options {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    width: 100%;
    background: rgba(30, 30, 30, 0.98);
    backdrop-filter: blur(16px);
    -webkit-backdrop-filter: blur(16px);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 8px;
    padding: 6px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.8);
    z-index: 100;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .option-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    padding: 10px 12px;
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.7);
    font-size: 13px;
    font-weight: 500;
    border-radius: 6px;
    cursor: pointer;
    transition: all 0.2s ease;
    text-align: left;
  }

  .option-item:hover {
    background: rgba(255, 255, 255, 0.1);
    color: #fff;
  }

  .option-item.selected {
    color: #fff;
    background: rgba(255, 255, 255, 0.05);
  }

  .btn-secondary {
    background: var(--glass-hover);
    border: 1px solid var(--glass-border);
    color: var(--text-h);
    padding: 8px 16px;
    border-radius: 8px;
    font-weight: 500;
    cursor: pointer;
    transition: background 0.2s;
  }

  .btn-secondary:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .btn-danger {
    background: rgba(255, 85, 85, 0.1);
    border: 1px solid rgba(255, 85, 85, 0.2);
    color: #ff5555;
    padding: 8px 16px;
    border-radius: 8px;
    font-weight: 500;
    cursor: pointer;
    transition: background 0.2s;
  }

  .btn-danger:hover {
    background: rgba(255, 85, 85, 0.2);
  }

  .divider {
    height: 1px;
    background: var(--glass-border);
    margin: 16px 0;
  }

  /* Toggle Switch */
  .toggle {
    position: relative;
    display: inline-block;
    width: 44px;
    height: 24px;
  }

  .toggle input {
    opacity: 0;
    width: 0;
    height: 0;
  }

  .slider {
    position: absolute;
    cursor: pointer;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background-color: var(--glass-border);
    transition: 0.4s;
    border-radius: 24px;
  }

  .slider:before {
    position: absolute;
    content: '';
    height: 18px;
    width: 18px;
    left: 3px;
    bottom: 3px;
    background-color: white;
    transition: 0.4s;
    border-radius: 50%;
  }

  input:checked + .slider {
    background-color: var(--accent);
  }

  input:checked + .slider:before {
    transform: translateX(20px);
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
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background: rgba(0, 0, 0, 0.6);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 9999;
  }

  .modal-content {
    background: rgba(30, 30, 30, 0.8);
    border: 1px solid rgba(255, 255, 255, 0.1);
    padding: 24px;
    border-radius: 16px;
    width: 320px;
    display: flex;
    flex-direction: column;
    align-items: center;
    box-shadow: 0 10px 40px rgba(0, 0, 0, 0.5);
  }

  .modal-content h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
  }

  .modal-actions {
    display: flex;
    gap: 12px;
    justify-content: flex-end;
    margin-top: 24px;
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
    color: var(--primary);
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
</style>
