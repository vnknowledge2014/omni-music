<script lang="ts">
  import { deviceId } from '../deviceSync'
  import { call, subscribe } from '../backend'
  import { audioState } from '../audio.svelte.ts';
  import { Sparkles, Info, Activity, Wand2, RefreshCw, Send } from '@lucide/svelte';
  import { i18n } from '../i18n/index.svelte.ts';
  import { marked } from 'marked';
  import DOMPurify from 'dompurify';
  import { onMount, tick, onDestroy } from 'svelte';
  import { sanitizeImageUrl } from '../security';

  let hooksInstalled = false;
  function installSanitizerHooks() {
    if (hooksInstalled) return;
    hooksInstalled = true;

    DOMPurify.addHook('afterSanitizeAttributes', (node: any) => {
      if (node.tagName === 'IMG') {
        const safe = sanitizeImageUrl(node.getAttribute('src') || '');
        if (!safe) {
          node.remove();
          return;
        }
        node.setAttribute('src', safe);
        node.setAttribute('loading', 'lazy');
        node.setAttribute('referrerpolicy', 'no-referrer');
      }
      if (node.tagName === 'A' && node.hasAttribute('href')) {
        node.setAttribute('rel', 'noopener noreferrer');
      }
    });
  }

  function sanitizedMarkdown(content: string): string {
    installSanitizerHooks();
    const raw = marked.parse(content, { breaks: true, gfm: true }) as string;
    return DOMPurify.sanitize(raw, {
      ALLOWED_TAGS: ['p', 'br', 'strong', 'em', 'code', 'pre', 'ul', 'ol', 'li', 'a', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'blockquote', 'span', 'del', 'hr', 'img'],
      ALLOWED_ATTR: ['href', 'target', 'rel', 'class', 'src', 'alt', 'width', 'height', 'loading', 'referrerpolicy'],
    });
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

  let chatMessages: { role: 'user' | 'agent', content: string }[] = $state([]);
  let chatInput = $state('');
  let isChatting = $state(false);
  let sessionId = $state('');
  let paneWidth = $state(360);
  let chatHeight = $state(300);
  let isResizing = false;
  let isResizingVertical = false;
  let chatMessagesEl: HTMLDivElement | undefined = $state();
  let chatInputEl: HTMLTextAreaElement | undefined = $state();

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
    const savedWidth = localStorage.getItem('omni_chat_pane_width');
    if (savedWidth) {
      paneWidth = parseInt(savedWidth);
    }
    const savedHeight = localStorage.getItem('omni_chat_pane_height');
    if (savedHeight) {
      chatHeight = parseInt(savedHeight);
    }
    
    // Check if there is a pending command when mounted
    const processPendingCommand = () => {
      const pending = localStorage.getItem('omni_pending_ai_command');
      if (pending) {
        localStorage.removeItem('omni_pending_ai_command');
        chatInput = pending;
        setTimeout(() => sendChatMessage(), 100);
      }
    };
    processPendingCommand();

    let savedSession = localStorage.getItem('omni_chat_session_id');
    if (!savedSession) {
        savedSession = crypto.randomUUID();
        localStorage.setItem('omni_chat_session_id', savedSession);
    }
    sessionId = savedSession;
    
    call('get_chat_session', { sessionId }).then((history: any) => {
        if (Array.isArray(history)) {
            chatMessages = history.map(h => ({ role: h.role, content: h.content }));
        }
    }).catch(e => {
        console.error('Failed to load chat history:', e);
    });

    const handleVoiceCommand = () => {
      processPendingCommand();
    };
    window.addEventListener('omni-ai-command', handleVoiceCommand);

    // Listen for agent system responses dispatched from audio.svelte.ts singleton.
    // This fires when a background download finishes and the agent auto-responds
    // (e.g. adding tracks to a playlist). Works even if the pane was closed when
    // the download finished, because audio.svelte.ts re-loads chat from DB.
    const handleSystemResponse = (e: Event) => {
      const detail = (e as CustomEvent).detail;
      if (detail && detail.content) {
        chatMessages = [...chatMessages, { role: detail.role || 'agent', content: detail.content }];
      }
    };
    window.addEventListener('omni-agent-system-response', handleSystemResponse);

    // Mirror external A2A / CLI chat turns directly in the Agent UI Chat pane
    const unlistenExternalTurn = subscribe<{
      phase: 'start' | 'complete' | 'error';
      session_id?: string;
      prompt?: string;
      response?: string;
      error?: string;
    }>('agent-external-chat-turn', (event) => {
      const p = event.payload;
      if (!p) return;
      if (p.session_id && p.session_id !== sessionId) {
        sessionId = p.session_id;
        localStorage.setItem('omni_chat_session_id', p.session_id);
      }
      if (p.phase === 'start' && p.prompt) {
        chatMessages = [...chatMessages, { role: 'user', content: p.prompt }];
        isChatting = true;
      } else if (p.phase === 'complete') {
        if (p.response) {
          chatMessages = [...chatMessages, { role: 'agent', content: p.response }];
        }
        isChatting = false;
      } else if (p.phase === 'error') {
        chatMessages = [
          ...chatMessages,
          { role: 'agent', content: 'Error: ' + (p.error || 'Unknown error') },
        ];
        isChatting = false;
      }
    });

    return () => {
      window.removeEventListener('omni-ai-command', handleVoiceCommand);
      window.removeEventListener('omni-agent-system-response', handleSystemResponse);
      unlistenExternalTurn.then((fn) => fn());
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
    
    const model = /* resolved by the backend from shared settings */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
    
    // Prepare context payload (current track)
    let contextPayload = '';
    if (audioState.currentTrack) {
      contextPayload = JSON.stringify({
        id: audioState.currentTrack.id,
        title: audioState.currentTrack.title,
        artist: audioState.currentTrack.artist,
        album: audioState.currentTrack.album,
        duration: audioState.currentTrack.duration,
        isPlaying: audioState.isPlaying,
        currentTime: audioState.currentTime,
        volume: audioState.volume,
        isShuffle: audioState.isShuffle,
        repeatMode: audioState.repeatMode,
        autoEqEnabled: audioState.autoEqEnabled,
      });
    }

    try {
      const result: string = await call('agent_chat', {
        deviceId: deviceId(),
        sessionId: sessionId,
        prompt: msg,
        contextJson: contextPayload,
        agentModel: model,
        apiBaseUrl: apiBaseUrl,
        apiKey: apiKey
      });
      chatMessages = [...chatMessages, { role: 'agent', content: result }];
    } catch (e: any) {
      chatMessages = [...chatMessages, { role: 'agent', content: 'Error: ' + e.toString() }];
    } finally {
      isChatting = false;
    }
  }

  function startResize(e: MouseEvent) {
    isResizing = true;
    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', stopResize);
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
  }

  function handleMouseMove(e: MouseEvent) {
    if (!isResizing) return;
    const newWidth = window.innerWidth - e.clientX;
    paneWidth = Math.max(320, Math.min(newWidth, 800));
  }

  function stopResize() {
    isResizing = false;
    window.removeEventListener('mousemove', handleMouseMove);
    window.removeEventListener('mouseup', stopResize);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    localStorage.setItem('omni_chat_pane_width', paneWidth.toString());
  }

  function startResizeVertical(e: MouseEvent) {
    isResizingVertical = true;
    window.addEventListener('mousemove', handleMouseMoveVertical);
    window.addEventListener('mouseup', stopResizeVertical);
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
    isResizingVertical = false;
    window.removeEventListener('mousemove', handleMouseMoveVertical);
    window.removeEventListener('mouseup', stopResizeVertical);
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    localStorage.setItem('omni_chat_pane_height', chatHeight.toString());
  }

  $effect(() => {
    if (audioState.currentTrack && audioState.currentTrack.id !== currentTrackId) {
      currentTrackId = audioState.currentTrack.id;
      loadAnalysis(audioState.currentTrack.title, audioState.currentTrack.artist);
    } else if (!audioState.currentTrack) {
      currentTrackId = '';
      aiData = null;
      fromCache = false;
    }
  });

  function getCacheKey(trackId: string) {
    return `omni_ai_analysis_${trackId}`;
  }

  async function loadAnalysis(title: string, artist: string) {
    // Check localStorage cache first — require `bpm` from the real DSP analyzer
    // so legacy hallucinated entries (which lacked `bpm`) are refreshed automatically.
    const cached = localStorage.getItem(getCacheKey(currentTrackId));
    if (cached) {
      try {
        const parsed = JSON.parse(cached);
        if (parsed && typeof parsed.bpm === 'number') {
          aiData = parsed;
          fromCache = true;
          errorMsg = '';
          isAnalyzing = false;
          return;
        }
        localStorage.removeItem(getCacheKey(currentTrackId));
      } catch (e) {
        localStorage.removeItem(getCacheKey(currentTrackId));
      }
    }
    
    fromCache = false;
    await analyzeTrack(title, artist);
  }

  async function reAnalyze() {
    if (!audioState.currentTrack) return;
    localStorage.removeItem(getCacheKey(currentTrackId));
    fromCache = false;
    await analyzeTrack(audioState.currentTrack.title, audioState.currentTrack.artist);
  }

  async function analyzeTrack(title: string, artist: string) {
    isAnalyzing = true;
    errorMsg = '';
    aiData = null;
    
    const model = /* resolved by the backend from shared settings */ '';
    const apiKey = /* API key lives in the OS keychain; Rust resolves it. */ '';
    const apiBaseUrl = /* resolved by the backend from shared settings */ '';
    const track = audioState.currentTrack;

    try {
      const result = await call('analyze_track', { 
        title, 
        artist,
        model,
        apiKey,
        apiBaseUrl,
        trackId: track?.id,
        filePath: track?.file_path,
        videoId: track?.video_id,
      });
      aiData = result;
      // Save to localStorage cache
      localStorage.setItem(getCacheKey(currentTrackId), JSON.stringify(result));
      fromCache = false;
    } catch (e: any) {
      errorMsg = e.toString();
    } finally {
      isAnalyzing = false;
    }
  }
</script>

<aside id="tour-omni-pane" class="context-pane" style="width: {paneWidth}px; min-width: {paneWidth}px;">
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="resize-handle" onmousedown={startResize} role="separator" tabindex="-1"></div>

  <div class="pane-content-top">
    <div class="pane-header">
      <h3>{i18n.t('omni_context.title')}</h3>
      <Sparkles size={18} class="ai-icon" />
    </div>

    {#if audioState.currentTrack}
    <div class="track-info fade-in">
      {#if audioState.currentTrack.cover}
        <img src={audioState.currentTrack.cover} alt="Cover" class="large-cover" />
      {:else}
        <div class="cover-placeholder"></div>
      {/if}
      <div class="title-group">
        <h2 class="title">{audioState.currentTrack.title}</h2>
        <p class="artist">{audioState.currentTrack.artist}</p>
      </div>
    </div>

    <div class="ai-cards fade-in">
      {#if isAnalyzing}
        <div class="empty-state" style="padding: 20px 0;">
          <Sparkles size={24} class="ai-icon spin" />
          <p style="margin-top: 10px;">{i18n.t('omni_context.analyzing')}</p>
        </div>
      {:else if errorMsg}
        <div class="empty-state" style="padding: 20px 0;">
          <p class="error" style="color: #ff5555; font-size: 0.9em; text-align: left;">{errorMsg}</p>
        </div>
      {:else if aiData}
        <div class="ai-card highlight">
          <div class="card-title"><Wand2 size={16} class="ai-icon" /> {i18n.t('omni_context.suggestion')}</div>
          <p>{aiData.suggestion}</p>
        </div>
        
        <div class="ai-card">
          <div class="card-title"><Activity size={16} /> {i18n.t('omni_context.vibe_tempo')}</div>
          <p>{aiData.vibe}</p>
        </div>
        
        <div class="ai-card">
          <div class="card-title"><Info size={16} /> {i18n.t('omni_context.sentiment')}</div>
          <p>{aiData.sentiment}</p>
        </div>

        <div class="cache-actions">
          {#if fromCache}
            <span class="cache-badge">✦ {i18n.t('omni_context.cached')}</span>
          {/if}
          <button class="re-analyze-btn" onclick={reAnalyze} title={i18n.t('omni_context.reanalyze')}>
            <RefreshCw size={14} />
            <span>{i18n.t('omni_context.reanalyze')}</span>
          </button>
        </div>
      {:else}
        <div class="empty-state" style="padding: 20px 0;">
          <p style="font-size: 0.9em; color: var(--text-muted);">AI analysis will appear here when a track is playing.</p>
        </div>
      {/if}
    </div>
    {:else}
      <div class="empty-state fade-in">
        <Sparkles size={32} class="ai-icon-large" />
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
    <div class="chat-messages" bind:this={chatMessagesEl}>
      {#each chatMessages as msg}
        {@const parsed = msg.role === 'agent' ? parseSuggestions(msg.content) : { text: msg.content, suggestions: [] }}
        <div class="chat-bubble {msg.role}">
          {@html sanitizedMarkdown(parsed.text)}
          {#if parsed.suggestions.length > 0}
            <div class="chat-suggestions">
              {#each parsed.suggestions as sug}
                <button class="suggestion-chip" onclick={() => { chatInput = sug; sendChatMessage(); }}>{sug}</button>
              {/each}
            </div>
          {/if}
        </div>
      {/each}
      {#if isChatting}
        <div class="chat-bubble agent loading">
          <div class="typing-indicator">
            <span></span><span></span><span></span>
          </div>
          <span class="loading-text">Omni AI is thinking...</span>
        </div>
      {/if}
    </div>
    <div class="chat-input-wrapper">
      <textarea 
        bind:this={chatInputEl}
        bind:value={chatInput} 
        placeholder="Chat with Omni AI... (Shift+Enter for new line)" 
        onkeydown={(e) => { 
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
      <button class="send-btn" onclick={sendChatMessage} disabled={!chatInput.trim() || isChatting} aria-label="Send">
        <Send size={18} />
      </button>
    </div>
  </div>
</aside>

<style>
  .context-pane {
    height: 100%;
    padding: 0;
    box-sizing: border-box;
    border-left: 1px solid var(--glass-border);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: rgba(18, 18, 18, 0.4);
    position: relative;
  }

  .pane-content-top {
    flex: 1;
    overflow-y: auto;
    padding: 24px;
    display: flex;
    flex-direction: column;
    gap: 24px;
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
      z-index: 100;
      background: rgba(18, 18, 20, 0.85);
      backdrop-filter: blur(12px);
      -webkit-backdrop-filter: blur(12px);
      border-left: 1px solid var(--glass-border-strong);
      box-shadow: -10px 0 30px rgba(0, 0, 0, 0.5);
    }
  }

  .pane-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-h);
    flex-shrink: 0;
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
    width: 100%;
    aspect-ratio: 1;
    border-radius: 12px;
    object-fit: cover;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
  }

  .cover-placeholder {
    width: 100%;
    aspect-ratio: 1;
    border-radius: 12px;
    background: var(--glass-raised);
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
    background: rgba(29, 185, 84, 0.1);
    border-color: rgba(29, 185, 84, 0.3);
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
    gap: 12px;
    flex: none; /* Removed flex: 1 to respect explicit height */
    min-height: 150px; /* Lower min-height */
    margin-top: 0; /* Remove auto margin */
    border-top: 1px solid var(--glass-border);
    padding: 16px 24px 24px 24px;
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
    color: #fff;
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

  .chat-input-wrapper {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .chat-input-wrapper textarea {
    flex: 1;
    padding: 10px 14px;
    border-radius: 20px;
    border: 1px solid var(--glass-border);
    background: var(--glass-bg);
    color: var(--text-h);
    font-size: 0.9em;
    box-sizing: border-box;
    outline: none;
    resize: none;
    min-height: 38px;
    max-height: 150px;
    font-family: inherit;
    line-height: 1.4;
    overflow-y: auto;
    transition: border-color 0.2s, box-shadow 0.2s;
  }

  .chat-input-wrapper textarea:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px rgba(255, 0, 127, 0.2);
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
</style>
