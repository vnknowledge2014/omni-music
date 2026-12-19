/**
 * W3C WebMCP (`navigator.modelContext`, GAP v1.5.0 / `CUA-004`) bridge for Omni Music.
 *
 * Exposes 6 typed UI tools matching the `gap-ngc-browser` contract (`getTools()` and
 * `executeTool(name, args)` plus optional native `registerTool`/`unregisterTool`).
 * Zero secrets or authentication tokens are ever exposed or echoed.
 */

export interface WebMcpHints {
  readOnlyHint: boolean
  consequentialHint: boolean
  destructiveHint: boolean
  untrustedContentHint: boolean
}

export interface WebMcpToolDescriptor {
  name: string
  description: string
  inputSchema: Record<string, unknown>
  hints: WebMcpHints
}

export interface WebMcpToolEntry extends WebMcpToolDescriptor {
  execute: (args: Record<string, unknown>) => Promise<Record<string, unknown>>
}

export interface OmniWebMcpModelContext {
  getTools: () => WebMcpToolDescriptor[]
  executeTool: (name: string, args?: Record<string, unknown>) => Promise<Record<string, unknown>>
  registerTool?: (tool: WebMcpToolEntry) => void
  unregisterTool?: (name: string) => void
}

export interface OmniWebMcpHandlers {
  getActiveTab: () => string
  isTauri: () => boolean
  canAccessDownloadTab: () => boolean
  resolveTab: (raw: string) => string | null
  setActiveTab: (tab: string) => void
  getRoomSnapshot: () => {
    isInRoom: boolean
    playbackSource: 'room' | 'personal'
    currentRoomId: string | null
    currentRoomName: string | null
    isPlaying: boolean
    canControlPlayback: boolean
    trackTitle: string | null
    trackArtist: string | null
  }
  joinRoomAction: (opts: {
    roomId: string
    autoPlay: boolean
    password?: string
  }) => Promise<{ ok: boolean; roomId: string; playbackSource: 'room' | 'personal'; isPlaying: boolean }>
  leaveRoomAction: (roomId?: string) => Promise<{ ok: boolean }>
  switchPlaybackSource: (source: 'room' | 'personal') => { ok: boolean; playbackSource: 'room' | 'personal' }
  roomPlaybackAction: (action: 'play' | 'pause' | 'next' | 'prev') => Promise<{ ok: boolean; action: string }>
}

type ToolRegistryState = {
  tools: Map<string, WebMcpToolEntry>
  ownedShim: boolean
  prevGetTools?: OmniWebMcpModelContext['getTools']
  prevExecuteTool?: OmniWebMcpModelContext['executeTool']
}

const REGISTRY_SYMBOL = Symbol.for('omni_music.webmcp.registry')

function getNavigatorRef(): (Navigator & { modelContext?: OmniWebMcpModelContext }) | null {
  if (typeof navigator === 'undefined') return null
  return navigator as Navigator & { modelContext?: OmniWebMcpModelContext }
}

function asNonEmptyString(value: unknown): string | undefined {
  if (typeof value !== 'string') return undefined
  const trimmed = value.trim()
  return trimmed.length > 0 ? trimmed : undefined
}

export function buildOmniWebMcpTools(handlers: OmniWebMcpHandlers): WebMcpToolEntry[] {
  return [
    {
      name: 'omni_get_ui_state',
      description:
        'Read the current Omni Music UI tab, active playback source (room or personal), joined room summary, and currently playing track metadata without exposing secrets or tokens.',
      inputSchema: {
        type: 'object',
        properties: {},
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: true,
        consequentialHint: false,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute() {
        const snap = handlers.getRoomSnapshot()
        return {
          ok: true,
          activeTab: handlers.getActiveTab(),
          isTauri: handlers.isTauri(),
          isInRoom: snap.isInRoom,
          playbackSource: snap.playbackSource,
          currentRoomId: snap.currentRoomId,
          currentRoomName: snap.currentRoomName,
          isPlaying: snap.isPlaying,
          canControlPlayback: snap.canControlPlayback,
          trackTitle: snap.trackTitle,
          trackArtist: snap.trackArtist,
        }
      },
    },
    {
      name: 'omni_navigate_tab',
      description: 'Navigate the Omni Music UI to a supported tab (home, search, library, playlists, rooms, albums, artists, favorites, eq, download, settings, lyrics, queue, shazam).',
      inputSchema: {
        type: 'object',
        properties: {
          tab: { type: 'string', description: 'Target tab identifier or alias.' },
        },
        required: ['tab'],
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: false,
        consequentialHint: false,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute(args) {
        const raw = asNonEmptyString(args.tab)
        if (!raw) {
          throw new Error('omni_navigate_tab requires a non-empty `tab` string')
        }
        const mapped = handlers.resolveTab(raw)
        if (!mapped) {
          throw new Error(`Unsupported tab: ${raw}`)
        }
        if (mapped === 'shazam' && !handlers.isTauri()) {
          throw new Error('Tab `shazam` is only available on Desktop')
        }
        if (mapped === 'download' && !handlers.canAccessDownloadTab()) {
          throw new Error('Tab `download` is not permitted for the current caller')
        }
        handlers.setActiveTab(mapped)
        return { ok: true, tab: mapped }
      },
    },
    {
      name: 'omni_join_room',
      description:
        'Join a listening room, suspend personal audio playback, switch playback source to the room, and optionally start room playback if paused.',
      inputSchema: {
        type: 'object',
        properties: {
          roomId: { type: 'string', description: 'Target listening room ID.' },
          autoPlay: { type: 'boolean', description: 'Whether to start playback after joining if paused.' },
          password: { type: 'string', description: 'Optional room password (never echoed in output).' },
        },
        required: ['roomId'],
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: false,
        consequentialHint: true,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute(args) {
        const roomId = asNonEmptyString(args.roomId) ?? asNonEmptyString(args.room_id)
        if (!roomId) {
          throw new Error('omni_join_room requires a non-empty `roomId`')
        }
        const autoPlay = Boolean(args.autoPlay ?? args.auto_play ?? false)
        const password = asNonEmptyString(args.password)
        const result = await handlers.joinRoomAction({ roomId, autoPlay, password })
        return {
          ok: result.ok,
          roomId: result.roomId,
          playbackSource: result.playbackSource,
          isPlaying: result.isPlaying,
          autoPlay,
        }
      },
    },
    {
      name: 'omni_leave_room',
      description: 'Leave the current (or specified) listening room and clean up local room sync state.',
      inputSchema: {
        type: 'object',
        properties: {
          roomId: { type: 'string', description: 'Optional room ID to leave.' },
        },
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: false,
        consequentialHint: true,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute(args) {
        const roomId = asNonEmptyString(args.roomId) ?? asNonEmptyString(args.room_id)
        const result = await handlers.leaveRoomAction(roomId)
        return { ok: Boolean(result.ok), roomId: roomId ?? null }
      },
    },
    {
      name: 'omni_switch_playback_source',
      description: 'Switch the local player source between the joined listening room (`room`) and local library (`personal`).',
      inputSchema: {
        type: 'object',
        properties: {
          source: { type: 'string', enum: ['room', 'personal'] },
        },
        required: ['source'],
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: false,
        consequentialHint: false,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute(args) {
        const source = asNonEmptyString(args.source) ?? asNonEmptyString(args.playbackSource)
        if (source !== 'room' && source !== 'personal') {
          throw new Error('omni_switch_playback_source requires `source` of `room` or `personal`')
        }
        return handlers.switchPlaybackSource(source)
      },
    },
    {
      name: 'omni_room_playback',
      description: 'Control playback in the currently joined listening room (`play`, `pause`, `next`, or `prev`).',
      inputSchema: {
        type: 'object',
        properties: {
          action: { type: 'string', enum: ['play', 'pause', 'next', 'prev'] },
        },
        required: ['action'],
        additionalProperties: false,
      },
      hints: {
        readOnlyHint: false,
        consequentialHint: true,
        destructiveHint: false,
        untrustedContentHint: false,
      },
      async execute(args) {
        const action = asNonEmptyString(args.action)?.toLowerCase()
        if (action !== 'play' && action !== 'pause' && action !== 'next' && action !== 'prev') {
          throw new Error('omni_room_playback requires `action` of `play`, `pause`, `next`, or `prev`')
        }
        return handlers.roomPlaybackAction(action)
      },
    },
  ]
}

function toDescriptor(tool: WebMcpToolEntry): WebMcpToolDescriptor {
  return {
    name: tool.name,
    description: tool.description,
    inputSchema: tool.inputSchema,
    hints: { ...tool.hints },
  }
}

export function registerOmniWebMcp(handlers: OmniWebMcpHandlers): () => void {
  const nav = getNavigatorRef()
  if (!nav) {
    return () => {}
  }

  const tools = buildOmniWebMcpTools(handlers)
  const toolNames = tools.map((t) => t.name)
  const host = nav as unknown as Record<symbol, ToolRegistryState | undefined>

  let existing = nav.modelContext
  let state = host[REGISTRY_SYMBOL]

  if (!existing) {
    const registry = new Map<string, WebMcpToolEntry>()
    const shim: OmniWebMcpModelContext = {
      getTools: () => Array.from(registry.values(), toDescriptor),
      executeTool: async (name: string, args?: Record<string, unknown>) => {
        const entry = registry.get(name)
        if (!entry) {
          throw new Error(`Unknown WebMCP tool: ${name}`)
        }
        return entry.execute(args && typeof args === 'object' ? args : {})
      },
    }
    state = { tools: registry, ownedShim: true }
    host[REGISTRY_SYMBOL] = state
    try {
      Object.defineProperty(nav, 'modelContext', {
        value: shim,
        configurable: true,
        writable: true,
        enumerable: false,
      })
    } catch {
      return () => {}
    }
    existing = shim
  } else if (!state) {
    const registry = new Map<string, WebMcpToolEntry>()
    state = {
      tools: registry,
      ownedShim: false,
      prevGetTools: typeof existing.getTools === 'function' ? existing.getTools.bind(existing) : undefined,
      prevExecuteTool:
        typeof existing.executeTool === 'function' ? existing.executeTool.bind(existing) : undefined,
    }
    host[REGISTRY_SYMBOL] = state
    if (typeof existing.registerTool !== 'function') {
      const prevGet = state.prevGetTools
      const prevExec = state.prevExecuteTool
      existing.getTools = () => [
        ...(prevGet ? prevGet() : []),
        ...Array.from(registry.values(), toDescriptor),
      ]
      existing.executeTool = async (name: string, args?: Record<string, unknown>) => {
        const entry = registry.get(name)
        if (entry) {
          return entry.execute(args && typeof args === 'object' ? args : {})
        }
        if (prevExec) return prevExec(name, args)
        throw new Error(`Unknown WebMCP tool: ${name}`)
      }
    }
  }

  for (const tool of tools) {
    state.tools.set(tool.name, tool)
    if (typeof existing.registerTool === 'function') {
      existing.registerTool(tool)
    }
  }

  let cleanedUp = false
  return () => {
    if (cleanedUp) return
    cleanedUp = true
    const currentState = host[REGISTRY_SYMBOL]
    const currentModelContext = nav.modelContext
    if (!currentState) return
    for (const name of toolNames) {
      currentState.tools.delete(name)
      if (currentModelContext && typeof currentModelContext.unregisterTool === 'function') {
        try {
          currentModelContext.unregisterTool(name)
        } catch {
          // Ignore teardown errors from external modelContext implementations.
        }
      }
    }
    if (currentState.tools.size === 0) {
      if (currentState.ownedShim) {
        try {
          delete nav.modelContext
        } catch {
          // Ignore if non-configurable.
        }
      } else if (currentModelContext && typeof currentModelContext.registerTool !== 'function') {
        if (currentState.prevGetTools) currentModelContext.getTools = currentState.prevGetTools
        if (currentState.prevExecuteTool) currentModelContext.executeTool = currentState.prevExecuteTool
      }
      delete host[REGISTRY_SYMBOL]
    }
  }
}
