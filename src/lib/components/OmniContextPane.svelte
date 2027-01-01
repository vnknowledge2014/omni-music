<script lang="ts">
  import { deviceId, isGuestMode } from '../deviceSync'
  import { safeRandomUuid } from '../uuid'
  import { roomSync } from '../roomSync.svelte'
  import { call, subscribe, streamAgUiChat, isTauri, authToken, AUTH_TOKEN_CHANGED_EVENT } from '../backend'
  import { audioState, mapRustTrack, type Track } from '../audio.svelte.ts';
  import { createBrokenImageTracker, hideBrokenImages } from '../brokenImages.svelte.ts';
  import { authState } from '../authState.svelte';
  import { askHuman } from '../dialogs.svelte.ts';
  import {
    A2A_DEFAULT_SESSION_ID,
    attachRoomContextToPayload,
    buildAgentContextPayload,
    formatActiveToolStatus,
    shouldPersistExternalSessionId,
    type ChatSessionSummary,
  } from '../omniContextHelpers';
  import {
    normalizeClarificationPayload,
    parseMessageMetadata,
    type ChatClarification,
  } from '../chatClarification';
  import { Sparkles, Info, Activity, Wand2, RefreshCw, Send, Plus, History, Trash2, Zap, X, Music } from '@lucide/svelte';
  import { i18n } from '../i18n/index.svelte.ts';
  import { marked } from 'marked';
  import { sanitizeMarkdownHtml } from '../security';
  import { onDestroy, onMount, tick } from 'svelte';
  import { safeLocalGet, safeLocalRemove, safeLocalSet } from '../storage';

  interface Props {
    activeTab?: string;
    onClose?: () => void;
  }

  let { activeTab, onClose }: Props = $props();
  const covers = createBrokenImageTracker();

  function sanitizedMarkdown(content: string): string {
    if (!content) return '';
    const raw = marked.parse(content, { breaks: true, gfm: true }) as string;
    return sanitizeMarkdownHtml(raw);
  }

  function parseSuggestions(content: string): { text: string, suggestions: string[] } {
    const suggestions: string[] = [];
    const regex = /\[SUGGEST:\s*(.*?)\]/g;
    let text = content;
    let match;
    while ((match = regex.exec(content)) !== null) {
      if (match[1].trim()) {
        suggestions.push(match[1].trim());
      }
    }
    text = text.replace(regex, '').trim();
    return { text, suggestions };
  }

  let aiData: any = $state(null);
  let isAnalyzing = $state(false);
  let errorMsg = $state('');
  let currentTrackId = $state('');
  let fromCache = $state(false);
  let analysisReqSeq = 0;

  const isRoomMode = $derived(roomSync.activePlaybackSource === 'room');
  const activeTrack = $derived<Track | null>(
    isRoomMode
      ? roomSync.currentTrack
        ? mapRustTrack(roomSync.currentTrack)
        : null
      : audioState.currentTrack,
  );

  let chatMessages: {
    role: 'user' | 'agent'
    content: string
    source?: 'system_one' | 'llm'
    clarification?: ChatClarification
  }[] = $state([]);
  let chatInput = $state('');
  let isChatting = $state(false);
  let activeToolName = $state<string | null>(null);
  let chatSessions = $state<ChatSessionSummary[]>([]);
  let showSessionList = $state(false);
  let isLocalTurnInFlight = false;
  let pendingTurnSource: 'system_one' | 'llm' | null = null;
  let pendingTurnClarification: ChatClarification | null = null;
  let liveStreamMsgIdx: number | null = null;

  function applyLiveStreamContent(content: string, src: 'system_one' | 'llm') {
    if (liveStreamMsgIdx === null) {
      liveStreamMsgIdx = chatMessages.length;
      chatMessages = [...chatMessages, { role: 'agent', content, source: src }];
    } else if (chatMessages[liveStreamMsgIdx]?.role === 'agent') {
      chatMessages[liveStreamMsgIdx] = { role: 'agent', content, source: src };
    }
    tick().then(() => {
      if (chatMessagesEl) {
        chatMessagesEl.scrollTop = chatMessagesEl.scrollHeight;
      }
    });
  }

  function resetLiveStreamBubble() {
    if (liveStreamMsgIdx !== null) {
      const dropIdx = liveStreamMsgIdx;
      liveStreamMsgIdx = null;
      chatMessages = chatMessages.filter((_, idx) => idx !== dropIdx);
    }
  }
  let pendingCommandTimer: ReturnType<typeof setTimeout> | null = null;
  let sessionId = $state('');
  let paneWidth = $state(360);
  let chatHeight = $state(300);
  let isResizing = false;
  let isResizingVertical = false;
  let chatMessagesEl: HTMLDivElement | undefined = $state();
  let chatInputEl: HTMLTextAreaElement | undefined = $state();
  let sessionDropdownWrapEl: HTMLDivElement | undefined = $state();

  const activeSessionTitle = $derived.by(() => {
    const matched = chatSessions.find((s) => s.id === sessionId);
    if (matched?.title && matched.title !== 'New Session') {
      return matched.title;
    }
    return i18n.t('omni_context.chat_header');
  });

  const chatDeviceId = () => (isTauri() ? 'desktop' : deviceId());

  async function refreshChatSessions() {
    if (!isTauri() && !authToken()) return;
    try {
      const devId = chatDeviceId();
      const list = await call<ChatSessionSummary[]>('list_chat_sessions', {
        limit: 15,
        deviceId: devId,
        device_id: devId,
      });
      if (Array.isArray(list)) {
        chatSessions = list;
      }
    } catch (e) {
      console.error('Failed to list chat sessions:', e);
    }
  }

  async function selectChatSession(targetId: string) {
    if (!targetId || isChatting) return;
    showSessionList = false;
    sessionId = targetId;
    if (shouldPersistExternalSessionId(targetId)) {
      safeLocalSet('omni_chat_session_id', targetId);
    }
    try {
      const devId = chatDeviceId();
      const history: any = await call('get_chat_session', {
        sessionId: targetId,
        session_id: targetId,
        deviceId: devId,
        device_id: devId,
      });
      if (Array.isArray(history) && !isLocalTurnInFlight) {
        chatMessages = history
          .filter(
            (h) =>
              !(
                h.role === 'user' &&
                typeof h.content === 'string' &&
                h.content.trimStart().startsWith('[SYSTEM_EVENT]')
              ),
          )
          .map((h) => {
            const parsedMeta = parseMessageMetadata(h.metadata_json);
            return {
              role: h.role,
              content: h.content,
              source: h.source || parsedMeta.source,
              ...(parsedMeta.clarification ? { clarification: parsedMeta.clarification } : {}),
            };
          });
      }
    } catch (e) {
      console.error('Failed to load selected chat session:', e);
    }
  }

  function startNewChat() {
    if (isChatting) return;
    const nextId = safeRandomUuid();
    sessionId = nextId;
    safeLocalSet('omni_chat_session_id', nextId);
    chatMessages = [];
    activeToolName = null;
    showSessionList = false;
    tick().then(() => chatInputEl?.focus());
  }

  async function deleteCurrentChat() {
    if (!(authState.canWrite || authState.isGuest || isGuestMode()) || isChatting || chatMessages.length === 0) return;
    const confirmed = await askHuman(i18n.t('omni_context.confirm_delete_chat'), {
      title: i18n.t('omni_context.delete_chat'),
      okLabel: i18n.t('omni_context.delete_confirm_btn'),
      cancelLabel: i18n.t('omni_context.cancel_btn'),
      danger: true,
    });
    if (!confirmed) return;
    const targetSessionId = sessionId;
    startNewChat();
    try {
      const devId = chatDeviceId();
      await call('delete_chat_session', {
        sessionId: targetSessionId,
        session_id: targetSessionId,
        deviceId: devId,
        device_id: devId,
      });
    } catch (e) {
      console.error('Failed to delete chat session:', e);
    }
    await refreshChatSessions();
  }

  async function toggleSessionHistory() {
    if (!showSessionList) {
      await refreshChatSessions();
    }
    showSessionList = !showSessionList;
  }

  // Auto-scroll chat to bottom when new messages arrive
  $effect(() => {
    // eslint-disable-next-line @typescript-eslint/no-unused-expressions
    chatMessages.length; // track dependency
    isChatting; // track dependency
    tick().then(() => {
      if (chatMessagesEl) {
        chatMessagesEl.scrollTop = chatMessagesEl.scrollHeight;
      }
    });
  });

  onMount(() => {
    let mounted = true;
    const savedWidth = safeLocalGet('omni_chat_pane_width');
    if (savedWidth) {
      const parsedWidth = parseInt(savedWidth, 10);
      if (Number.isFinite(parsedWidth) && parsedWidth >= 320) paneWidth = parsedWidth;
    }
    const savedHeight = safeLocalGet('omni_chat_pane_height');
    if (savedHeight) {
      const parsedHeight = parseInt(savedHeight, 10);
      if (Number.isFinite(parsedHeight) && parsedHeight >= 150) chatHeight = parsedHeight;
    }
    
    // Check if there is a pending command when mounted or triggered via Siri deep-link
    const processPendingCommand = () => {
      const pending = safeLocalGet('omni_pending_ai_command');
      if (pending) {
        safeLocalRemove('omni_pending_ai_command');
        chatInput = pending;
        if (pendingCommandTimer) {
          clearTimeout(pendingCommandTimer);
        }
        pendingCommandTimer = setTimeout(() => {
          pendingCommandTimer = null;
          sendChatMessage();
        }, 50);
      }
    };

    let savedSession = safeLocalGet('omni_chat_session_id');
    if (!savedSession || !savedSession.trim() || !shouldPersistExternalSessionId(savedSession)) {
      savedSession = safeRandomUuid();
      safeLocalSet('omni_chat_session_id', savedSession);
    }
    sessionId = savedSession;
    
    const initDevId = chatDeviceId();
    const loadInitialChatState = () => {
      if (!isTauri() && !authToken()) return;
      call('get_chat_session', {
          sessionId,
          session_id: sessionId,
          deviceId: initDevId,
          device_id: initDevId,
      }).then((history: any) => {
          if (Array.isArray(history) && !isLocalTurnInFlight) {
              chatMessages = history
                  .filter(h => !(h.role === 'user' && typeof h.content === 'string' && h.content.trimStart().startsWith('[SYSTEM_EVENT]')))
                  .map((h) => {
                    const parsedMeta = parseMessageMetadata(h.metadata_json);
                    return {
                      role: h.role,
                      content: h.content,
                      source: h.source || parsedMeta.source,
                      ...(parsedMeta.clarification ? { clarification: parsedMeta.clarification } : {}),
                    };
                  });
          }
      }).catch(e => {
          console.error('Failed to load chat history:', e);
      }).finally(() => {
          refreshChatSessions();
          processPendingCommand();
      });
    };
    loadInitialChatState();

    const handleAuthTokenChanged = () => {
      if (isTauri() || authToken()) {
        loadInitialChatState();
      }
    };
    window.addEventListener(AUTH_TOKEN_CHANGED_EVENT, handleAuthTokenChanged);

    const handleVoiceCommand = () => {
      processPendingCommand();
    };
    window.addEventListener('omni-ai-command', handleVoiceCommand);

    const handleOutsideClick = (e: MouseEvent) => {
      if (showSessionList && sessionDropdownWrapEl && !sessionDropdownWrapEl.contains(e.target as Node)) {
        showSessionList = false;
      }
    };
    const handleKeydown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && showSessionList) {
        showSessionList = false;
      }
    };
    window.addEventListener('mousedown', handleOutsideClick);
    window.addEventListener('keydown', handleKeydown);

    // Listen for agent system responses dispatched from audio.svelte.ts singleton.
    // This fires when a background download finishes and the agent auto-responds
    // (e.g. adding tracks to a playlist). Works even if the pane was closed when
    // the download finished, because audio.svelte.ts re-loads chat from DB.
    const handleSystemResponse = (e: Event) => {
      const detail = (e as CustomEvent).detail;
      const msg = detail?.content ?? detail?.message;
      if (!msg) return;
      const eventSessionId = detail.sessionId || detail.session_id;
      if (eventSessionId) {
        if (!shouldPersistExternalSessionId(eventSessionId)) return;
        if (eventSessionId !== sessionId) return;
      }
      const role: 'user' | 'agent' = detail.role || 'agent';
      const source: 'system_one' | 'llm' = detail.source === 'system_one' ? 'system_one' : 'llm';
      const clarification = normalizeClarificationPayload(detail?.clarification ?? detail?.metadata?.clarification) ?? undefined;
      const lastIdx = chatMessages.length - 1;
      const lastMsg = lastIdx >= 0 ? chatMessages[lastIdx] : undefined;
      if (lastMsg && lastMsg.role === role && lastMsg.content === msg) {
        if (source === 'system_one' && lastMsg.source !== 'system_one') {
          chatMessages[lastIdx].source = 'system_one';
        }
        if (clarification && !lastMsg.clarification) {
          chatMessages[lastIdx].clarification = clarification;
        }
        return;
      }
      chatMessages = [...chatMessages, { role, content: msg, source, ...(clarification ? { clarification } : {}) }];
    };
    window.addEventListener('omni-agent-system-response', handleSystemResponse);

    const safeSubscribe = <T,>(
      eventName: string,
      handler: (event: { payload: T }) => void,
    ) =>
      subscribe<T>(eventName, handler).then((fn) => {
        if (!mounted) {
          try { fn?.(); } catch {}
          return undefined;
        }
        return fn;
      });

    const unlistenTurnMeta = safeSubscribe<{
      session_id?: string;
      source?: 'llm' | 'system_one';
      clarification?: unknown;
    }>('omni-agent-turn-meta', (event) => {
      const p = event.payload;
      if (!p || !p.session_id || !shouldPersistExternalSessionId(p.session_id)) return;
      if (p.session_id !== sessionId) return;
      const nextSource: 'llm' | 'system_one' = p.source ?? 'system_one';
      const nextClar = normalizeClarificationPayload(p.clarification);
      pendingTurnSource = nextSource;
      if (nextClar) {
        pendingTurnClarification = nextClar;
      }
      const lastIdx = chatMessages.length - 1;
      if (
        lastIdx >= 0 &&
        chatMessages[lastIdx].role === 'agent' &&
        (!isLocalTurnInFlight || liveStreamMsgIdx === lastIdx)
      ) {
        chatMessages[lastIdx] = {
          ...chatMessages[lastIdx],
          source: nextSource,
          ...(nextClar ? { clarification: nextClar } : {}),
        };
      }
    });

    const unlistenToolStatus = safeSubscribe<{
      session_id?: string;
      tool?: string;
      phase: 'start' | 'done';
    }>('agent-tool-status', (event) => {
      const p = event.payload;
      if (!p || !isChatting) return;
      if (p.session_id && p.session_id !== sessionId) return;
      if (p.phase === 'start' && p.tool) {
        activeToolName = p.tool;
      } else if (p.phase === 'done') {
        activeToolName = null;
      }
    });

    const unlistenChatDelta = safeSubscribe<{
      session_id?: string;
      phase: 'start' | 'delta' | 'reset' | 'end';
      delta?: string;
      content?: string;
      source?: 'llm' | 'system_one';
    }>('agent-chat-delta', (event) => {
      if (!isTauri() || !isLocalTurnInFlight) return;
      const p = event.payload;
      if (!p || !p.session_id || p.session_id !== sessionId) return;
      const src = pendingTurnSource ?? p.source ?? 'llm';
      if (p.phase === 'start') {
        activeToolName = null;
      } else if (p.phase === 'delta' && typeof p.delta === 'string' && p.delta.length > 0) {
        const prev =
          liveStreamMsgIdx !== null && chatMessages[liveStreamMsgIdx]?.role === 'agent'
            ? chatMessages[liveStreamMsgIdx].content
            : '';
        applyLiveStreamContent(prev + p.delta, src);
      } else if (p.phase === 'reset') {
        resetLiveStreamBubble();
      } else if (p.phase === 'end' && typeof p.content === 'string') {
        applyLiveStreamContent(p.content, src);
      }
    });

    // Mirror external CLI chat turns directly in the Agent UI Chat pane (ignoring omni-a2a-* sessions)
    let externalTurnChain = Promise.resolve();
    const unlistenExternalTurn = safeSubscribe<{
      phase: 'start' | 'complete' | 'error';
      session_id?: string;
      prompt?: string;
      response?: string;
      error?: string;
      source?: 'llm' | 'system_one';
      metadata?: { source?: 'llm' | 'system_one'; clarification?: unknown };
    }>('agent-external-chat-turn', (event) => {
      externalTurnChain = externalTurnChain
        .then(async () => {
          if (!authState.canWrite || isGuestMode()) return;
          if (isLocalTurnInFlight) return;
          const p = event.payload;
          if (!p || !p.session_id || !shouldPersistExternalSessionId(p.session_id)) return;
          const targetSid = p.session_id;
          if (targetSid !== sessionId) {
            sessionId = targetSid;
            safeLocalSet('omni_chat_session_id', targetSid);
            if (p.phase === 'start') {
              const devId = chatDeviceId();
              try {
                const history: any = await call('get_chat_session', {
                  sessionId: targetSid,
                  session_id: targetSid,
                  deviceId: devId,
                  device_id: devId,
                });
                if (sessionId !== targetSid) return;
                if (Array.isArray(history)) {
                  chatMessages = history
                    .filter(
                      (h) =>
                        !(
                          h.role === 'user' &&
                          typeof h.content === 'string' &&
                          h.content.trimStart().startsWith('[SYSTEM_EVENT]')
                        ),
                    )
                    .map((h) => {
                      const parsedMeta = parseMessageMetadata(h.metadata_json);
                      return {
                        role: h.role,
                        content: h.content,
                        source: h.source || parsedMeta.source,
                        ...(parsedMeta.clarification ? { clarification: parsedMeta.clarification } : {}),
                      };
                    });
                } else {
                  chatMessages = [];
                }
              } catch {
                if (sessionId === targetSid) chatMessages = [];
              }
            } else {
              chatMessages = [];
            }
          }
          if (p.phase === 'start') {
            if (p.prompt) {
              const lastMsg = chatMessages.length > 0 ? chatMessages[chatMessages.length - 1] : undefined;
              if (!lastMsg || lastMsg.role !== 'user' || lastMsg.content !== p.prompt) {
                chatMessages = [...chatMessages, { role: 'user', content: p.prompt }];
              }
            }
            isChatting = true;
          } else if (p.phase === 'complete') {
            if (p.response) {
              const extSource: 'llm' | 'system_one' =
                p.source ?? p.metadata?.source ?? 'llm';
              const extClar = normalizeClarificationPayload(p.metadata?.clarification) ?? undefined;
              const lastIdx = chatMessages.length - 1;
              const lastMsg = lastIdx >= 0 ? chatMessages[lastIdx] : undefined;
              if (lastMsg && lastMsg.role === 'agent' && lastMsg.content === p.response) {
                if (extSource === 'system_one' && lastMsg.source !== 'system_one') {
                  chatMessages[lastIdx].source = 'system_one';
                }
                if (extClar && !lastMsg.clarification) {
                  chatMessages[lastIdx].clarification = extClar;
                }
              } else {
                chatMessages = [...chatMessages, { role: 'agent', content: p.response, source: extSource, ...(extClar ? { clarification: extClar } : {}) }];
              }
            }
            pendingTurnSource = null;
            pendingTurnClarification = null;
            activeToolName = null;
            isChatting = false;
            refreshChatSessions();
          } else if (p.phase === 'error') {
            chatMessages = [
              ...chatMessages,
              { role: 'agent', content: i18n.t('omni_context.chat_error', { error: p.error || 'Unknown' }) },
            ];
            pendingTurnSource = null;
            activeToolName = null;
            isChatting = false;
          }
        })
        .catch(() => {});
    });

    const unlistenChatSessions = safeSubscribe<{ action?: string }>(
      'agent-chat-sessions-changed',
      () => {
        refreshChatSessions();
        if (!isLocalTurnInFlight && !isChatting && (isTauri() || authToken())) {
          const targetSid = sessionId;
          const devId = chatDeviceId();
          call('get_chat_session', {
            sessionId: targetSid,
            session_id: targetSid,
            deviceId: devId,
            device_id: devId,
          })
            .then((history: any) => {
              if (sessionId !== targetSid || isLocalTurnInFlight || isChatting) return;
              if (Array.isArray(history)) {
                chatMessages = history
                  .filter(
                    (h) =>
                      !(
                        h.role === 'user' &&
                        typeof h.content === 'string' &&
                        h.content.trimStart().startsWith('[SYSTEM_EVENT]')
                      ),
                  )
                  .map((h) => {
                    const parsedMeta = parseMessageMetadata(h.metadata_json);
                    return {
                      role: h.role,
                      content: h.content,
                      source: h.source || parsedMeta.source,
                      ...(parsedMeta.clarification ? { clarification: parsedMeta.clarification } : {}),
                    };
                  });
              }
            })
            .catch(() => {});
        }
      },
    );

    return () => {
      mounted = false;
      if (pendingCommandTimer) {
        clearTimeout(pendingCommandTimer);
        pendingCommandTimer = null;
      }
      window.removeEventListener('omni-ai-command', handleVoiceCommand);
      window.removeEventListener(AUTH_TOKEN_CHANGED_EVENT, handleAuthTokenChanged);
      window.removeEventListener('mousedown', handleOutsideClick);
      window.removeEventListener('keydown', handleKeydown);
      window.removeEventListener('omni-agent-system-response', handleSystemResponse);
      unlistenTurnMeta.then((fn) => { try { fn?.(); } catch {} }).catch(() => {});
      unlistenToolStatus.then((fn) => { try { fn?.(); } catch {} }).catch(() => {});
      unlistenChatDelta.then((fn) => { try { fn?.(); } catch {} }).catch(() => {});
      unlistenExternalTurn.then((fn) => { try { fn?.(); } catch {} }).catch(() => {});
      unlistenChatSessions.then((fn) => { try { fn?.(); } catch {} }).catch(() => {});
    };
  });

  async function sendChatMessage() {
    if (!chatInput.trim() || isChatting) return;
    const msg = chatInput.trim();
    chatInput = '';
    if (chatInputEl) {
      chatInputEl.style.height = 'auto';
    }
    chatMessages = [...chatMessages, { role: 'user', content: msg }];
    isChatting = true;
    activeToolName = null;
    isLocalTurnInFlight = true;
    pendingTurnSource = null;
    pendingTurnClarification = null;
    liveStreamMsgIdx = null;
    
    const model = /* resolved by the backend from shared settings */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
    
    // Always prepare a complete structured context payload (including source_type,
    // file_path, video_id, buffering, and cross-device mirroring state).
    let contextPayload = buildAgentContextPayload({
      currentTrack: activeTrack,
      isPlaying: isRoomMode ? roomSync.isPlaying : audioState.isPlaying,
      isBuffering: isRoomMode ? false : audioState.isBuffering,
      bufferProgress: isRoomMode ? null : audioState.bufferProgress,
      isMirroring: isRoomMode ? false : audioState.isMirroring,
      activeDeviceName: isRoomMode ? null : audioState.activeDeviceName,
      currentTime: isRoomMode ? roomSync.localCurrentTime : audioState.currentTime,
      volume: isRoomMode ? roomSync.effectiveVolume : audioState.volume,
      isShuffle: isRoomMode ? false : audioState.isShuffle,
      repeatMode: isRoomMode ? roomSync.repeatMode : audioState.repeatMode,
      autoEqEnabled: audioState.autoEqEnabled,
      activeTab: activeTab ?? null,
      personalQueue: audioState.upcomingQueue ?? [],
      playbackMode: isRoomMode ? 'single' : audioState.activePlaybackMode,
      activeCollectionTitle: isRoomMode ? null : audioState.activeCollectionTitle,
      lastPlaybackError: isRoomMode ? null : audioState.error,
    });

    if (roomSync.isInRoom && roomSync.currentRoom) {
      contextPayload = attachRoomContextToPayload(contextPayload, {
        id: roomSync.currentRoom.meta.id,
        name: roomSync.currentRoom.meta.name,
        role: roomSync.myRole,
        members: roomSync.currentRoom.members,
        playback_mode: roomSync.currentRoom.meta.playback_mode,
        repeat_mode: roomSync.currentRoom.meta.repeat_mode,
        sync_volume: roomSync.currentRoom.meta.sync_volume,
        is_pinned: roomSync.currentRoom.meta.is_pinned,
        request_policy: roomSync.currentRoom.meta.request_policy,
        current_track: roomSync.currentTrack,
        pending_requests_count: roomSync.pendingRequestsCount,
        active_playback_source: roomSync.activePlaybackSource,
        local_room_audio_muted: roomSync.localRoomAudioMuted,
      });
    }

    try {
      const devId = chatDeviceId();
      const activeRoomMemberToken =
        roomSync.isInRoom && roomSync.currentRoom
          ? roomSync.getMemberToken(roomSync.currentRoom.meta.id)
          : undefined;
      let result = '';
      let streamSource: 'llm' | 'system_one' | undefined;
      let streamClarification: ChatClarification | undefined;
      if (isTauri()) {
        result = await call<string>('agent_chat', {
          deviceId: devId,
          device_id: devId,
          sessionId: sessionId,
          prompt: msg,
          contextJson: contextPayload,
          agentModel: model,
          apiBaseUrl: apiBaseUrl,
          apiKey: apiKey,
          ...(activeRoomMemberToken ? { roomMemberToken: activeRoomMemberToken } : {}),
        });
      } else {
        const streamed = await streamAgUiChat(
          {
            sessionId,
            deviceId: devId,
            prompt: msg,
            contextJson: contextPayload,
            ...(activeRoomMemberToken ? { roomMemberToken: activeRoomMemberToken } : {}),
          },
          {
            onToolStart: (toolName) => {
              activeToolName = toolName;
            },
            onToolDone: () => {
              activeToolName = null;
            },
            onMetaSource: (src) => {
              pendingTurnSource = src;
              if (liveStreamMsgIdx !== null && chatMessages[liveStreamMsgIdx]?.role === 'agent') {
                chatMessages[liveStreamMsgIdx].source = src;
              }
            },
            onClarification: (clar) => {
              pendingTurnClarification = clar;
              if (liveStreamMsgIdx !== null && chatMessages[liveStreamMsgIdx]?.role === 'agent') {
                chatMessages[liveStreamMsgIdx] = {
                  ...chatMessages[liveStreamMsgIdx],
                  clarification: clar,
                };
              }
            },
            onTextReset: () => {
              resetLiveStreamBubble();
            },
            onTextDelta: (_delta, accumulated) => {
              applyLiveStreamContent(accumulated, pendingTurnSource ?? 'llm');
            },
          },
        );
        result = streamed.text;
        streamSource = streamed.source;
        streamClarification = streamed.clarification;
      }
      const resolvedSource: 'system_one' | 'llm' = pendingTurnSource ?? streamSource ?? 'llm';
      const resolvedClarification = pendingTurnClarification ?? streamClarification;
      pendingTurnSource = null;
      pendingTurnClarification = null;
      if (liveStreamMsgIdx !== null && chatMessages[liveStreamMsgIdx]?.role === 'agent') {
        if (result) {
          chatMessages[liveStreamMsgIdx] = {
            role: 'agent',
            content: result,
            source: resolvedSource,
            ...(resolvedClarification ? { clarification: resolvedClarification } : {}),
          };
        } else {
          chatMessages[liveStreamMsgIdx] = {
            ...chatMessages[liveStreamMsgIdx],
            source: resolvedSource,
            ...(resolvedClarification ? { clarification: resolvedClarification } : {}),
          };
        }
      } else {
        const lastIdx = chatMessages.length - 1;
        const lastMsg = lastIdx >= 0 ? chatMessages[lastIdx] : undefined;
        if (lastMsg && lastMsg.role === 'agent' && lastMsg.content === result) {
          chatMessages[lastIdx] = {
            ...chatMessages[lastIdx],
            source: resolvedSource,
            ...(resolvedClarification ? { clarification: resolvedClarification } : {}),
          };
        } else if (result) {
          chatMessages = [
            ...chatMessages,
            {
              role: 'agent',
              content: result,
              source: resolvedSource,
              ...(resolvedClarification ? { clarification: resolvedClarification } : {}),
            },
          ];
        }
      }
    } catch (e: any) {
      pendingTurnSource = null;
      pendingTurnClarification = null;
      resetLiveStreamBubble();
      chatMessages = [...chatMessages, { role: 'agent', content: i18n.t('omni_context.chat_error', { error: e.toString() }), source: 'llm' }];
    } finally {
      pendingTurnSource = null;
      pendingTurnClarification = null;
      liveStreamMsgIdx = null;
      isLocalTurnInFlight = false;
      activeToolName = null;
      isChatting = false;
      refreshChatSessions();
    }
  }

  function startResize(e: MouseEvent) {
    isResizing = true;
    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', stopResize);
    window.addEventListener('blur', stopResize);
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
  }

  function handleMouseMove(e: MouseEvent) {
    if (!isResizing) return;
    const newWidth = window.innerWidth - e.clientX;
    paneWidth = Math.max(320, Math.min(newWidth, 800));
  }

  function stopResize() {
    if (!isResizing) return;
    isResizing = false;
    window.removeEventListener('mousemove', handleMouseMove);
    window.removeEventListener('mouseup', stopResize);
    window.removeEventListener('blur', stopResize);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    safeLocalSet('omni_chat_pane_width', paneWidth.toString());
  }

  function startResizeVertical(e: MouseEvent) {
    isResizingVertical = true;
    window.addEventListener('mousemove', handleMouseMoveVertical);
    window.addEventListener('mouseup', stopResizeVertical);
    window.addEventListener('blur', stopResizeVertical);
    document.body.style.cursor = 'row-resize';
    document.body.style.userSelect = 'none';
  }

  function handleMouseMoveVertical(e: MouseEvent) {
    if (!isResizingVertical) return;
    // Calculate new height from the bottom of the window
    // Window innerHeight minus player bar height (~90px) minus mouse Y
    const newHeight = window.innerHeight - 90 - e.clientY;
    chatHeight = Math.max(150, Math.min(newHeight, window.innerHeight - 300));
  }

  function stopResizeVertical() {
    if (!isResizingVertical) return;
    isResizingVertical = false;
    window.removeEventListener('mousemove', handleMouseMoveVertical);
    window.removeEventListener('mouseup', stopResizeVertical);
    window.removeEventListener('blur', stopResizeVertical);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    safeLocalSet('omni_chat_pane_height', chatHeight.toString());
  }

  onDestroy(() => {
    stopResize();
    stopResizeVertical();
    if (pendingCommandTimer) {
      clearTimeout(pendingCommandTimer);
      pendingCommandTimer = null;
    }
  });

  $effect(() => {
    const track = activeTrack;
    if (track && track.id !== currentTrackId) {
      currentTrackId = track.id;
      loadAnalysis(track);
    } else if (!track) {
      analysisReqSeq++;
      currentTrackId = '';
      aiData = null;
      fromCache = false;
      errorMsg = '';
      isAnalyzing = false;
    }
  });

  function getCacheKey(trackId: string) {
    return `omni_ai_analysis_${trackId}`;
  }

  async function loadAnalysis(track: Track) {
    const reqTrackId = track.id;
    const seq = ++analysisReqSeq;
    // Check storage cache first — accept real DSP BPM numbers AND streamed
    // tracks where DSP BPM is legitimately absent (`bpm === undefined`), while
    // rejecting malformed payloads.
    const cached = safeLocalGet(getCacheKey(reqTrackId));
    if (cached) {
      try {
        const parsed = JSON.parse(cached);
        if (
          parsed &&
          (parsed.bpm === undefined || typeof parsed.bpm === 'number') &&
          (typeof parsed.suggestion === 'string' ||
            typeof parsed.vibe === 'string' ||
            typeof parsed.sentiment === 'string')
        ) {
          if (seq === analysisReqSeq && activeTrack?.id === reqTrackId) {
            aiData = parsed;
            fromCache = true;
            errorMsg = '';
            isAnalyzing = false;
          }
          return;
        }
        safeLocalRemove(getCacheKey(reqTrackId));
      } catch {
        safeLocalRemove(getCacheKey(reqTrackId));
      }
    }

    fromCache = false;
    await analyzeTrack(track, seq);
  }

  async function reAnalyze() {
    const track = activeTrack;
    if (!track) return;
    safeLocalRemove(getCacheKey(track.id));
    fromCache = false;
    await analyzeTrack(track);
  }

  async function analyzeTrack(track: Track, existingSeq?: number) {
    const reqTrackId = track.id;
    const seq = existingSeq ?? ++analysisReqSeq;
    isAnalyzing = true;
    errorMsg = '';
    aiData = null;

    const model = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';

    try {
      const result = await call('analyze_track', {
        title: track.title,
        artist: track.artist,
        model,
        apiKey,
        apiBaseUrl,
        trackId: reqTrackId,
        filePath: track.file_path,
        videoId: track.video_id,
      });
      if (result && typeof result === 'object') {
        safeLocalSet(getCacheKey(reqTrackId), JSON.stringify(result));
      }
      if (seq !== analysisReqSeq || activeTrack?.id !== reqTrackId) return;
      aiData = result;
      fromCache = false;
    } catch (e: any) {
      if (seq !== analysisReqSeq || activeTrack?.id !== reqTrackId) return;
      errorMsg = e.toString();
    } finally {
      if (seq === analysisReqSeq && activeTrack?.id === reqTrackId) {
        isAnalyzing = false;
      }
    }
  }
</script>

<aside id="tour-omni-pane" class="context-pane" style="--pane-width: {paneWidth}px;">
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="resize-handle" onmousedown={startResize} role="separator" tabindex="-1"></div>

  <div class="pane-content-top">
    <div class="pane-header">
      <h3>{i18n.t('omni_context.title')}</h3>
      <div class="pane-header-actions">
        <Sparkles size={18} class="ai-icon" aria-hidden="true" />
        <button
          type="button"
          class="icon-btn mobile-close-pane"
          aria-label={i18n.t('common.close')}
          onclick={() => onClose?.()}
        >
          <X size={18} aria-hidden="true" />
        </button>
      </div>
    </div>

    {#if activeTrack}
    <div class="track-info fade-in">
      {#if covers.usable(activeTrack.cover)}
        <img src={covers.usable(activeTrack.cover)} alt={activeTrack.title} class="large-cover" decoding="async" onerror={covers.handleError} />
      {:else}
        <div class="cover-placeholder" aria-hidden="true">
          <Music size={56} aria-hidden="true" />
        </div>
      {/if}
      <div class="title-group">
        <h2 class="title">{activeTrack.title}</h2>
        <p class="artist">{activeTrack.artist}</p>
      </div>
    </div>

    <div class="ai-cards fade-in">
      {#if isAnalyzing}
        <div class="empty-state" style="padding: 20px 0;">
          <Sparkles size={24} class="ai-icon spin" aria-hidden="true" />
          <p style="margin-top: 10px;">{i18n.t('omni_context.analyzing')}</p>
        </div>
      {:else if errorMsg}
        <div class="empty-state" style="padding: 20px 0;">
          <p class="error" style="color: #ff5555; font-size: 0.9em; text-align: left;">{errorMsg}</p>
        </div>
      {:else if aiData}
        <div class="ai-card highlight">
          <div class="card-title"><Wand2 size={16} class="ai-icon" aria-hidden="true" /> {i18n.t('omni_context.suggestion')}</div>
          <p>{aiData.suggestion}</p>
        </div>
        
        <div class="ai-card">
          <div class="card-title"><Activity size={16} aria-hidden="true" /> {i18n.t('omni_context.vibe_tempo')}</div>
          <p>{aiData.vibe}</p>
        </div>
        
        <div class="ai-card">
          <div class="card-title"><Info size={16} aria-hidden="true" /> {i18n.t('omni_context.sentiment')}</div>
          <p>{aiData.sentiment}</p>
        </div>

        <div class="cache-actions">
          {#if fromCache}
            <span class="cache-badge"><Sparkles size={11} aria-hidden="true" /> {i18n.t('omni_context.cached')}</span>
          {/if}
          <button type="button" class="re-analyze-btn" onclick={reAnalyze} title={i18n.t('omni_context.reanalyze')}>
            <RefreshCw size={14} aria-hidden="true" />
            <span>{i18n.t('omni_context.reanalyze')}</span>
          </button>
        </div>
      {:else}
        <div class="empty-state" style="padding: 20px 0;">
          <p style="font-size: 0.9em; color: var(--text-muted);">{i18n.t('omni_context.analysis_pending')}</p>
        </div>
      {/if}
    </div>
    {:else}
      <div class="empty-state fade-in">
        <Sparkles size={32} class="ai-icon-large" aria-hidden="true" />
        <h3>{i18n.t('omni_context.listening')}</h3>
        <p>{i18n.t('omni_context.play_track')}</p>
      </div>
    {/if}
  </div>

  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="resize-handle-horizontal" onmousedown={startResizeVertical} role="separator" tabindex="-1">
    <div class="resize-handle-horizontal-dash"></div>
  </div>

  <div class="chat-section" style="height: {chatHeight}px;">
    <div class="chat-toolbar" bind:this={sessionDropdownWrapEl}>
      <button
        type="button"
        class="chat-session-trigger"
        onclick={toggleSessionHistory}
        aria-expanded={showSessionList}
        aria-controls="omni-chat-sessions-panel"
        aria-label={i18n.t('omni_context.history')}
      >
        <History size={14} aria-hidden="true" />
        <span class="chat-session-title">{activeSessionTitle}</span>
      </button>

      <div class="chat-toolbar-actions">
        <button
          type="button"
          class="chat-icon-btn"
          onclick={startNewChat}
          disabled={isChatting}
          aria-label={i18n.t('omni_context.new_chat')}
          title={i18n.t('omni_context.new_chat')}
        >
          <Plus size={15} aria-hidden="true" />
        </button>
        {#if chatMessages.length > 0 && (authState.canWrite || authState.isGuest || isGuestMode())}
          <button
            type="button"
            class="chat-icon-btn danger"
            onclick={deleteCurrentChat}
            disabled={isChatting}
            aria-label={i18n.t('omni_context.delete_chat')}
            title={i18n.t('omni_context.delete_chat')}
          >
            <Trash2 size={14} aria-hidden="true" />
          </button>
        {/if}
      </div>

      {#if showSessionList}
        <div id="omni-chat-sessions-panel" class="chat-sessions-panel">
          {#if chatSessions.length === 0}
            <p class="chat-sessions-empty">{i18n.t('omni_context.no_sessions')}</p>
          {:else}
            {#each chatSessions as sess (sess.id)}
              <button
                type="button"
                class="chat-session-item"
                class:active={sess.id === sessionId}
                onclick={() => selectChatSession(sess.id)}
              >
                <span class="chat-session-item-title">
                  {sess.title && sess.title !== 'New Session'
                    ? sess.title
                    : i18n.t('omni_context.untitled_session')}
                </span>
              </button>
            {/each}
          {/if}
        </div>
      {/if}
    </div>

    <div class="chat-messages" bind:this={chatMessagesEl} use:hideBrokenImages>
      {#each chatMessages as msg, msgIdx (msgIdx)}
        {@const parsed = msg.role === 'agent' ? parseSuggestions(msg.content) : { text: msg.content, suggestions: [] }}
        <div class="chat-bubble {msg.role}">
          {#if msg.role === 'agent' && msg.source === 'system_one'}
            <span class="system-one-badge" title={i18n.t('omni_context.system_one_badge')}>
              <Zap size={12} aria-hidden="true" /> System-1
            </span>
          {/if}
          {@html sanitizedMarkdown(parsed.text)}
          {#if msg.clarification}
            {@const clar = msg.clarification}
            {@const isActiveCard = msgIdx === chatMessages.length - 1 && !isChatting}
            {@const recommendedOpt = clar.options.find((o) => o.recommended) ?? clar.options[0]}
            <div class="clarification-card" class:answered={!isActiveCard}>
              <div class="clarification-header">
                <span class="clarification-badge">
                  {i18n.t('omni_context.clarify_badge', { round: clar.round, max: clar.max_rounds })}
                </span>
                {#if !isActiveCard}
                  <span class="clarification-answered">{i18n.t('omni_context.clarify_answered')}</span>
                {/if}
              </div>
              {#if clar.reason}
                <div class="clarification-reason">{clar.reason}</div>
              {/if}
              <div class="clarification-options">
                {#each clar.options as opt (opt.id)}
                  <button
                    type="button"
                    class="clarification-option"
                    class:recommended={opt.recommended}
                    disabled={!isActiveCard}
                    onclick={() => {
                      chatInput = opt.reply_text || opt.label;
                      sendChatMessage();
                    }}
                  >
                    <span class="clarification-option-top">
                      <span class="clarification-option-label">{opt.label}</span>
                      {#if opt.recommended}
                        <span class="clarification-rec-pill">{i18n.t('omni_context.clarify_recommended')}</span>
                      {/if}
                    </span>
                    {#if opt.description}
                      <span class="clarification-option-desc">{opt.description}</span>
                    {/if}
                  </button>
                {/each}
              </div>
              {#if isActiveCard}
                <div class="clarification-footer">
                  {#if recommendedOpt}
                    <button
                      type="button"
                      class="clarification-quick-rec"
                      onclick={() => {
                        chatInput = recommendedOpt.reply_text || recommendedOpt.label;
                        sendChatMessage();
                      }}
                    >
                      {i18n.t('omni_context.clarify_run_recommended')}
                    </button>
                  {/if}
                  {#if clar.allow_free_text}
                    <span class="clarification-hint">{i18n.t('omni_context.clarify_or_type')}</span>
                  {/if}
                </div>
              {/if}
            </div>
          {/if}
          {#if parsed.suggestions.length > 0 && !msg.clarification}
            <div class="chat-suggestions">
              {#each parsed.suggestions as sug}
                <button type="button" class="suggestion-chip" onclick={() => { chatInput = sug; sendChatMessage(); }}>{sug}</button>
              {/each}
            </div>
          {/if}
        </div>
      {/each}
      {#if isChatting}
        <div class="chat-bubble agent loading">
          <div class="typing-indicator" aria-hidden="true">
            <span></span><span></span><span></span>
          </div>
          <span class="loading-text">{formatActiveToolStatus(activeToolName, i18n.t)}</span>
        </div>
      {/if}
    </div>
    <div class="chat-input-wrapper">
      <textarea 
        bind:this={chatInputEl}
        bind:value={chatInput} 
        aria-label={i18n.t('omni_context.chat_input_label')}
        placeholder={i18n.t('omni_context.chat_placeholder')} 
        onkeydown={(e) => { 
          if (e.isComposing || e.keyCode === 229) return;
          if (e.key === 'Enter' && !e.shiftKey) { 
            e.preventDefault();
            sendChatMessage(); 
          } 
        }}
        oninput={(e) => {
          const target = e.currentTarget as HTMLTextAreaElement;
          target.style.height = 'auto';
          target.style.height = Math.min(target.scrollHeight, 150) + 'px';
        }}
        rows="1"
      ></textarea>
      <button type="button" class="send-btn" onclick={sendChatMessage} disabled={!chatInput.trim() || isChatting} aria-label={i18n.t('omni_context.send')}>
        <Send size={18} aria-hidden="true" />
      </button>
    </div>
  </div>
</aside>

<style>
  .context-pane {
    width: var(--pane-width, 360px);
    min-width: min(var(--pane-width, 360px), 100vw);
    height: 100%;
    min-height: 0;
    padding: 0;
    box-sizing: border-box;
    border-left: 1px solid var(--glass-border);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    overflow: clip;
    background: rgba(18, 18, 18, 0.4);
    position: relative;
  }

  .pane-content-top {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-gutter: stable;
    padding: 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .resize-handle {
    position: absolute;
    top: 0;
    left: -3px; /* Slightly overflow for easier grabbing */
    width: 6px;
    height: 100%;
    cursor: col-resize;
    z-index: 10;
    background: transparent;
  }
  
  .resize-handle:hover, .resize-handle:active {
    background: rgba(255, 255, 255, 0.05); /* Very subtle white instead of harsh green line */
  }

  .resize-handle-horizontal {
    width: 100%;
    height: 16px;
    margin: 0;
    cursor: row-resize;
    z-index: 10;
    display: flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    flex-shrink: 0;
  }

  .resize-handle-horizontal-dash {
    width: 32px;
    height: 4px;
    border-radius: 2px;
    background: var(--glass-border-strong);
    transition: background 0.2s ease;
  }

  .resize-handle-horizontal:hover .resize-handle-horizontal-dash,
  .resize-handle-horizontal:active .resize-handle-horizontal-dash {
    background: var(--text-muted);
  }

  @media (max-width: 1100px) {
    .context-pane {
      position: absolute;
      top: 0;
      right: 0;
      width: min(var(--pane-width, 360px), 100vw) !important;
      min-width: 0 !important;
      max-inline-size: 100%;
      z-index: 100;
      background: rgba(18, 18, 20, 0.96);
      backdrop-filter: blur(16px);
      -webkit-backdrop-filter: blur(16px);
      border-left: 1px solid var(--glass-border-strong);
      box-shadow: -10px 0 30px rgba(0, 0, 0, 0.5);
    }

    .mobile-close-pane {
      display: inline-flex !important;
    }
  }

  @media (max-width: 480px) {
    .context-pane {
      inline-size: 100% !important;
      min-width: 0 !important;
      border-left: none;
    }

    .pane-content-top {
      padding: 16px;
    }

    .chat-section {
      padding: 12px 16px 16px;
    }
  }

  .pane-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-h);
    flex-shrink: 0;
  }

  .pane-header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .mobile-close-pane {
    display: none;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    padding: 0;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-bg);
    color: var(--text-secondary);
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease;
  }

  .mobile-close-pane:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .pane-header h3 {
    margin: 0;
    font-size: 1.1rem;
    font-weight: 700;
  }


  .track-info {
    display: flex;
    flex-direction: column;
    gap: 16px;
    flex-shrink: 0;
  }

  .large-cover {
    width: min(100%, clamp(136px, 23vh, 220px));
    align-self: center;
    aspect-ratio: 1;
    border-radius: 12px;
    object-fit: cover;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
  }

  .cover-placeholder {
    width: min(100%, clamp(136px, 23vh, 220px));
    align-self: center;
    aspect-ratio: 1;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    background: linear-gradient(135deg, rgba(30, 215, 96, 0.1) 0%, rgba(255, 255, 255, 0.04) 100%);
    border: 1px solid var(--glass-border);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
  }

  .title-group {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .title {
    margin: 0;
    font-size: 1.4rem;
    color: var(--text-h);
    font-weight: 800;
    line-height: 1.2;
  }

  .artist {
    margin: 0;
    font-size: 1rem;
    color: var(--text-secondary);
  }

  .ai-cards {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding-bottom: 24px;
  }

  .ai-card {
    background: var(--glass-raised);
    border-radius: 12px;
    padding: 16px;
    border: 1px solid var(--glass-border);
    transition: transform 0.2s ease, box-shadow 0.2s ease;
  }
  
  .ai-card.highlight {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }

  .ai-card:hover {
    transform: translateY(-2px);
    box-shadow: var(--shadow-soft);
  }

  .card-title {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--text-h);
    font-weight: 600;
    margin-bottom: 8px;
    font-size: 0.95rem;
  }

  .ai-card p {
    margin: 0;
    color: var(--text-secondary);
    font-size: 0.9rem;
    line-height: 1.5;
  }
  
  .ai-card.highlight p {
    color: rgba(255, 255, 255, 0.9);
  }

  .empty-state {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    color: var(--text-muted);
  }
  
  .empty-state h3 {
    margin: 0 0 8px 0;
    color: var(--text-h);
    font-weight: 600;
  }
  
  .empty-state p {
    margin: 0;
    font-size: 0.9rem;
  }
  
  .fade-in {
    animation: fadeIn 0.4s ease forwards;
  }
  
  @keyframes fadeIn {
    from { opacity: 0; transform: translateY(10px); }
    to { opacity: 1; transform: translateY(0); }
  }



  .cache-actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding-top: 4px;
  }

  .cache-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 0.75rem;
    color: var(--accent);
    opacity: 0.7;
    font-weight: 500;
  }

  .re-analyze-btn {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border: 1px solid var(--glass-border);
    border-radius: 8px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 0.8rem;
    cursor: pointer;
    transition: all 0.2s ease;
    margin-left: auto;
  }

  .re-analyze-btn:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .chat-section {
    display: flex;
    flex-direction: column;
    gap: 10px;
    flex: none; /* Removed flex: 1 to respect explicit height */
    min-height: 150px; /* Lower min-height */
    margin-top: 0; /* Remove auto margin */
    border-top: 1px solid var(--glass-border);
    padding: 12px 24px 20px 24px;
    position: relative;
  }

  .chat-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    position: relative;
  }

  .chat-session-trigger {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-block-size: 28px;
    padding: 4px 10px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-bg);
    color: var(--text-secondary);
    font: inherit;
    font-size: 0.8rem;
    cursor: pointer;
    max-width: calc(100% - 76px);
    transition: background 0.15s ease, color 0.15s ease, border-color 0.15s ease;
  }

  .chat-session-trigger:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .chat-session-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .chat-toolbar-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .chat-icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-inline-size: 28px;
    min-block-size: 28px;
    padding: 4px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: var(--glass-bg);
    color: var(--text-secondary);
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease, border-color 0.15s ease;
  }

  .chat-icon-btn:hover:not(:disabled) {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .chat-icon-btn.danger:hover:not(:disabled) {
    color: #ff6b6b;
    border-color: rgba(255, 107, 107, 0.4);
  }

  .chat-icon-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .chat-sessions-panel {
    position: absolute;
    top: calc(100% + 6px);
    inset-inline: 0;
    max-height: 190px;
    overflow-y: auto;
    background: rgba(22, 22, 26, 0.98);
    border: 1px solid var(--glass-border-strong, var(--glass-border));
    border-radius: 10px;
    padding: 6px;
    z-index: 25;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.45);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .chat-sessions-empty {
    margin: 0;
    padding: 8px 10px;
    font-size: 0.8rem;
    color: var(--text-muted);
  }

  .chat-session-item {
    display: flex;
    align-items: center;
    width: 100%;
    min-block-size: 30px;
    padding: 6px 10px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 0.82rem;
    text-align: left;
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease;
  }

  .chat-session-item:hover {
    background: var(--glass-hover);
    color: var(--text-h);
  }

  .chat-session-item.active {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.16);
    color: var(--accent);
    font-weight: 500;
  }

  .chat-session-item-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  :where(.chat-session-trigger, .chat-icon-btn, .chat-session-item, .re-analyze-btn, .suggestion-chip, .clarification-option, .clarification-quick-rec, .send-btn):focus-visible,
  .chat-input-wrapper textarea:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .chat-messages {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .chat-bubble {
    padding: 10px 14px;
    border-radius: 12px;
    font-size: 0.9em;
    line-height: 1.4;
    max-width: 90%;
  }

  .chat-bubble.user {
    align-self: flex-end;
    background: var(--accent);
    color: #06130b;
    font-weight: 600;
    border-bottom-right-radius: 4px;
  }

  .chat-bubble.agent {
    align-self: flex-start;
    background: var(--glass-bg);
    border: 1px solid var(--glass-border);
    border-bottom-left-radius: 4px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
    width: 100%; /* Take full width within max-width limits to accommodate tables */
  }

  /* Markdown specific styles */
  :global(.chat-bubble p) {
    margin: 4px 0;
  }

  :global(.chat-bubble table) {
    width: 100%;
    border-collapse: collapse;
    margin: 8px 0;
    display: block;
    overflow-x: auto;
    font-size: 0.85em;
  }

  :global(.chat-bubble th), :global(.chat-bubble td) {
    border: 1px solid var(--glass-border-strong);
    padding: 6px 12px;
    text-align: left;
  }

  :global(.chat-bubble th) {
    background: rgba(255, 255, 255, 0.05);
    font-weight: 600;
  }

  .chat-bubble.loading {
    color: var(--text-muted);
    font-size: 0.9em;
    display: flex;
    align-items: center;
    gap: 12px;
    background: transparent;
    border: none;
    padding: 4px 8px;
  }
  
  .typing-indicator {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 8px 12px;
    background: rgba(255, 255, 255, 0.05);
    border-radius: 16px;
    border: 1px solid var(--glass-border);
  }

  .typing-indicator span {
    width: 6px;
    height: 6px;
    background-color: var(--accent);
    border-radius: 50%;
    animation: typing 1.4s infinite ease-in-out both;
  }

  .typing-indicator span:nth-child(1) {
    animation-delay: -0.32s;
  }

  .typing-indicator span:nth-child(2) {
    animation-delay: -0.16s;
  }

  @keyframes typing {
    0%, 80%, 100% { transform: scale(0); opacity: 0.3; }
    40% { transform: scale(1); opacity: 1; box-shadow: 0 0 6px var(--accent); }
  }

  .loading-text {
    background: linear-gradient(90deg, var(--text-muted) 0%, var(--accent) 50%, var(--text-muted) 100%);
    background-size: 200% auto;
    color: transparent;
    -webkit-background-clip: text;
    background-clip: text;
    animation: shine 2.5s linear infinite;
    font-weight: 500;
  }

  @keyframes shine {
    to { background-position: 200% center; }
  }
  
  .chat-suggestions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 12px;
  }
  
  .suggestion-chip {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.15);
    border: 1px solid rgba(var(--accent-rgb, 29, 185, 84), 0.3);
    color: var(--accent);
    padding: 6px 12px;
    border-radius: 16px;
    font-size: 0.85rem;
    cursor: pointer;
    transition: all 0.2s;
    font-family: inherit;
    text-align: left;
  }
  
  .suggestion-chip:hover {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.25);
    transform: translateY(-1px);
  }

  .clarification-card {
    width: 100%;
    margin-top: 6px;
    padding: 10px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.035);
    border: 1px solid rgba(var(--accent-rgb, 29, 185, 84), 0.28);
    display: flex;
    flex-direction: column;
    gap: 8px;
    box-sizing: border-box;
  }

  .clarification-card.answered {
    border-color: var(--glass-border);
    opacity: 0.72;
  }

  .clarification-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .clarification-badge {
    font-size: 0.72rem;
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--accent);
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.14);
    border: 1px solid rgba(var(--accent-rgb, 29, 185, 84), 0.3);
    border-radius: 999px;
    padding: 2px 8px;
  }

  .clarification-answered {
    font-size: 0.72rem;
    color: var(--text-muted);
  }

  .clarification-reason {
    font-size: 0.8rem;
    color: var(--text-secondary);
    line-height: 1.35;
  }

  .clarification-options {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .clarification-option {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 3px;
    padding: 8px 10px;
    border-radius: 8px;
    border: 1px solid var(--glass-border-strong);
    background: rgba(255, 255, 255, 0.04);
    color: var(--text-h);
    font: inherit;
    font-size: 0.84rem;
    text-align: left;
    cursor: pointer;
    transition: background 0.15s ease, border-color 0.15s ease, transform 0.12s ease;
  }

  .clarification-option.recommended {
    border-color: rgba(var(--accent-rgb, 29, 185, 84), 0.5);
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.1);
  }

  .clarification-option:hover:not(:disabled) {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.18);
    border-color: var(--accent);
    transform: translateY(-1px);
  }

  .clarification-option:disabled {
    cursor: default;
  }

  .clarification-option-top {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .clarification-option-label {
    font-weight: 600;
  }

  .clarification-rec-pill {
    flex-shrink: 0;
    font-size: 0.7rem;
    font-weight: 600;
    color: #06130b;
    background: var(--accent);
    border-radius: 999px;
    padding: 1px 7px;
  }

  .clarification-option-desc {
    font-size: 0.78rem;
    color: var(--text-secondary);
    line-height: 1.3;
  }

  .clarification-footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding-top: 2px;
  }

  .clarification-quick-rec {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.18);
    border: 1px solid rgba(var(--accent-rgb, 29, 185, 84), 0.4);
    color: var(--accent);
    padding: 4px 10px;
    border-radius: 999px;
    font: inherit;
    font-size: 0.78rem;
    font-weight: 600;
    cursor: pointer;
    transition: background 0.15s ease;
  }

  .clarification-quick-rec:hover {
    background: rgba(var(--accent-rgb, 29, 185, 84), 0.28);
  }

  .clarification-hint {
    font-size: 0.75rem;
    color: var(--text-muted);
  }

  .chat-input-wrapper {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .chat-input-wrapper textarea {
    flex: 1;
    padding: 9px 14px;
    border-radius: 20px;
    border: 1px solid var(--glass-border);
    background: var(--glass-bg);
    color: var(--text-h);
    font-size: 0.9em;
    box-sizing: border-box;
    outline: none;
    resize: none;
    min-height: 40px;
    max-height: 150px;
    font-family: inherit;
    line-height: 20px;
    overflow-y: auto;
    transition: border-color 0.2s, box-shadow 0.2s;
  }

  .chat-input-wrapper textarea:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px var(--accent-soft);
  }

  .send-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: 50%;
    border: none;
    background: var(--accent);
    color: #000;
    cursor: pointer;
    flex-shrink: 0;
    transition: all 0.2s ease;
  }

  .send-btn:hover:not(:disabled) {
    transform: scale(1.1);
    box-shadow: 0 0 12px var(--accent-glow);
  }

  .send-btn:disabled {
    opacity: 0.3;
    cursor: not-allowed;
  }

  .system-one-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    float: right;
    margin: -4px -8px 6px 10px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.3px;
    padding: 2px 6px;
    border-radius: 4px;
    color: #69db7c;
    background: rgba(105, 219, 124, 0.12);
    text-transform: uppercase;
  }
</style>
