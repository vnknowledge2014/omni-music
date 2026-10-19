<script lang="ts">
  import { setAuthToken, apiBaseUrl } from '../backend'
  import { KeyRound, TriangleAlert } from '@lucide/svelte'

  let { onAuthorised }: { onAuthorised: () => void } = $props()

  let token = $state('')
  let error = $state('')
  let checking = $state(false)

  async function submit(e?: Event) {
    e?.preventDefault()
    const value = token.trim()
    if (!value) {
      error = 'Hãy dán token vào ô bên trên.'
      return
    }
    checking = true
    error = ''
    try {
      // Verify BEFORE storing, so a wrong token cannot leave the app in a
      // half-broken state showing an empty library.
      const res = await fetch(`${apiBaseUrl()}/api/command/get_playlists`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${value}` },
        body: '{}',
      })
      if (res.status === 401) {
        error = 'Token không đúng. Kiểm tra lại rồi thử tiếp.'
        return
      }
      if (!res.ok) {
        error = `Máy chủ trả về lỗi ${res.status}.`
        return
      }
      setAuthToken(value)
      onAuthorised()
    } catch (err) {
      error = `Không kết nối được tới ứng dụng desktop: ${err}`
    } finally {
      checking = false
    }
  }
</script>

<div class="gate">
  <div class="card">
    <div class="icon"><KeyRound size={28} /></div>
    <h1>Cần token để kết nối</h1>
    <p class="lead">
      Bản web lấy dữ liệu từ ứng dụng Omni Music đang chạy trên máy bạn. Vì cổng này có
      thể sửa và xoá thư viện, mỗi trình duyệt cần một token.
    </p>

    <form onsubmit={submit}>
      <input
        type="password"
        bind:value={token}
        placeholder="Dán token vào đây"
        autocomplete="off"
        spellcheck="false"
      />
      <button type="submit" disabled={checking}>
        {checking ? 'Đang kiểm tra…' : 'Kết nối'}
      </button>
    </form>

    {#if error}
      <p class="error"><TriangleAlert size={15} /> {error}</p>
    {/if}

    <div class="how">
      <h2>Lấy token ở đâu?</h2>
      <ol>
        <li>Mở ứng dụng <strong>Omni Music</strong> trên máy tính.</li>
        <li>Vào <strong>Cài đặt → Bản web</strong>, bấm <strong>Mở trong trình duyệt</strong>.</li>
      </ol>
      <p class="alt">Hoặc chạy lệnh sau trong Terminal rồi dán kết quả:</p>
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
    background: #121214;
    z-index: 10001;
    overflow: auto;
  }
  .card {
    width: min(560px, 100%);
    padding: 32px;
    border-radius: 16px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--glass-border);
  }
  .icon { color: var(--accent); margin-bottom: 12px; }
  h1 { margin: 0 0 8px; font-size: 22px; }
  .lead { margin: 0 0 20px; color: var(--text-secondary); line-height: 1.55; }
  form { display: flex; gap: 8px; }
  input {
    flex: 1;
    padding: 11px 14px;
    border-radius: 8px;
    border: 1px solid var(--glass-border);
    background: rgba(0, 0, 0, 0.35);
    color: inherit;
    font-family: inherit;
  }
  button {
    padding: 11px 20px;
    border: none;
    border-radius: 8px;
    background: var(--accent);
    color: #000;
    font-weight: 700;
    cursor: pointer;
    white-space: nowrap;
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
  .how h2 { font-size: 14px; margin: 0 0 10px; }
  .how ol { margin: 0 0 14px; padding-left: 20px; color: var(--text-secondary); line-height: 1.8; }
  .alt { margin: 0 0 8px; font-size: 13px; color: var(--text-muted); }
  code {
    display: block;
    padding: 10px 12px;
    border-radius: 6px;
    background: rgba(0, 0, 0, 0.45);
    font-size: 12px;
    overflow-x: auto;
    white-space: nowrap;
  }
</style>
