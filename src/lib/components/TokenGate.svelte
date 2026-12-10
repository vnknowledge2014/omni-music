<script lang="ts">
  import { setAuthToken, apiBaseUrl } from '../backend'
  import { buildGapRequest, extractGapEnvelopeError } from '../gapClient'
  import { KeyRound, TriangleAlert } from '@lucide/svelte'
  import { i18n } from '../i18n/index.svelte.ts'
  import { sanitizeLocaleHtml } from '../security'

  let { onAuthorised }: { onAuthorised: () => void } = $props()

  let token = $state('')
  let error = $state('')
  let checking = $state(false)

  async function submit(e?: Event) {
    e?.preventDefault()
    const value = token.trim()
    if (!value) {
      error = i18n.t('token_gate.error_empty')
      return
    }
    checking = true
    error = ''
    try {
      // Verify BEFORE storing, so a wrong token cannot leave the app in a
      // half-broken state showing an empty library.
      const gapReq = buildGapRequest('get_playlists')
      const res = await fetch(`${apiBaseUrl()}/graphql?op=get_playlists`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${value}` },
        body: JSON.stringify({
          query: gapReq.query,
          operationName: gapReq.operationName,
          variables: gapReq.variables,
        }),
      })
      if (res.status === 401) {
        error = i18n.t('token_gate.error_invalid')
        return
      }
      if (!res.ok) {
        error = i18n.t('token_gate.error_server', { status: res.status })
        return
      }
      try {
        const envelope = await res.json()
        const gapErr = extractGapEnvelopeError(envelope)
        if (gapErr?.status === 401) {
          error = i18n.t('token_gate.error_invalid')
          return
        }
      } catch {
        /* ignore parse fallback when status was already 200 */
      }
      setAuthToken(value)
      onAuthorised()
    } catch (err) {
      error = i18n.t('token_gate.error_connect', { error: String(err) })
    } finally {
      checking = false
    }
  }
</script>

<div class="gate">
  <div class="card">
    <div class="icon"><KeyRound size={28} /></div>
    <h1>{i18n.t('token_gate.title')}</h1>
    <p class="lead">
      {i18n.t('token_gate.lead')}
    </p>

    <form onsubmit={submit}>
      <input
        type="password"
        bind:value={token}
        placeholder={i18n.t('token_gate.placeholder')}
        autocomplete="off"
        spellcheck="false"
      />
      <button type="submit" disabled={checking}>
        {checking ? i18n.t('token_gate.checking') : i18n.t('token_gate.connect')}
      </button>
    </form>

    {#if error}
      <p class="error"><TriangleAlert size={15} /> {error}</p>
    {/if}

    <div class="how">
      <h2>{i18n.t('token_gate.where_title')}</h2>
      <ol>
        <li>{@html sanitizeLocaleHtml(i18n.t('token_gate.step_1'))}</li>
        <li>{@html sanitizeLocaleHtml(i18n.t('token_gate.step_2'))}</li>
      </ol>
      <p class="alt">{i18n.t('token_gate.terminal_hint')}</p>
      <code>cat "$HOME/Library/Application Support/com.omnimusic.desktop/server_token"</code>
    </div>
  </div>
</div>

<style>
  .gate {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    padding: 24px;
    background: var(--bg-gradient);
    z-index: 10001;
    overflow: auto;
  }
  .card {
    width: min(560px, 100%);
    padding: 32px;
    border-radius: 18px;
    background: var(--surface-modal);
    border: 1px solid var(--glass-border-strong);
    backdrop-filter: blur(24px) saturate(140%);
    -webkit-backdrop-filter: blur(24px) saturate(140%);
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
  }
  .icon {
    width: 48px;
    height: 48px;
    border-radius: 14px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--accent);
    margin-bottom: 14px;
  }
  h1 {
    margin: 0 0 8px;
    font-size: 24px;
    font-weight: 800;
    letter-spacing: -0.03em;
    color: var(--text-h);
  }
  .lead {
    margin: 0 0 20px;
    color: var(--text-secondary);
    font-size: 14px;
    line-height: 1.55;
  }
  form {
    display: flex;
    gap: 10px;
    flex-wrap: wrap;
  }
  input {
    flex: 1 1 220px;
    padding: 11px 16px;
    border-radius: 999px;
    border: 1px solid var(--glass-border-strong);
    background: var(--surface-input);
    color: var(--text-h);
    font-family: inherit;
    font-size: 14px;
    outline: none;
    transition: border-color 0.2s ease, box-shadow 0.2s ease;
  }
  input:focus {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px rgba(var(--accent-rgb), 0.16);
  }
  button {
    flex: 0 0 auto;
    padding: 11px 22px;
    border: none;
    border-radius: 999px;
    background: var(--accent);
    color: #06130b;
    font-weight: 700;
    font-size: 14px;
    cursor: pointer;
    white-space: nowrap;
    box-shadow: var(--shadow-soft);
    transition: background 0.2s ease, transform 0.2s ease;
  }

  @media (max-width: 480px) {
    .gate {
      padding: 14px;
    }

    .card {
      padding: 22px 18px;
    }

    form button {
      flex: 1 1 auto;
    }
  }
  button:hover:not(:disabled) {
    background: var(--accent-bright);
    transform: translateY(-1px);
  }
  button:disabled { opacity: 0.6; cursor: default; }
  .error {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 12px 0 0;
    color: #ff6b6b;
    font-size: 13px;
  }
  .how {
    margin-top: 28px;
    padding-top: 20px;
    border-top: 1px solid var(--glass-border);
  }
  .how h2 { font-size: 14px; margin: 0 0 10px; color: var(--text-h); }
  .how ol { margin: 0 0 14px; padding-left: 20px; color: var(--text-secondary); line-height: 1.8; font-size: 13.5px; }
  .alt { margin: 0 0 8px; font-size: 13px; color: var(--text-muted); }
  code {
    display: block;
    padding: 10px 12px;
    border-radius: 8px;
    background: rgba(0, 0, 0, 0.45);
    border: 1px solid var(--glass-border);
    font-size: 12px;
    overflow-x: auto;
    white-space: nowrap;
  }
</style>
