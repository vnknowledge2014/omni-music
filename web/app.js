(() => {
  const I18N = {
    en: {
      "skip": "Skip to main content",
      "hero.title": "Sound that stays yours.",
      "hero.sub": "A local-first desktop and LAN music hub with 10-band Rust DSP, synchronized Listening Rooms, and a Cedar-guarded Graph Agent Protocol v2.2.0 AI Librarian.",
      "hero.cta": "Download v0.1.0",
      "hero.secondary": "Try live DSP",
      "hero.pause": "Pause",
      "hero.play": "Play",
      "nav.arch": "Architecture",
      "nav.features": "Capabilities",
      "nav.rooms": "Rooms",
      "nav.faq": "FAQ",
      "showcase.titlePersonal": "Play personal audio",
      "showcase.titleRoom": "Sync room audio",
      "showcase.descPersonal": "Switch between isolated Personal and Room sinks on the dedicated Dual-Channel Rust DSP thread, or audition a 10-band Biquad IIR curve below.",
      "showcase.descRoom": "In Room mode, the server ticker drives a 3-zone Web PLL drift controller across LAN browsers and Cloudflare Tunnel guests without touching your personal queue.",
      "showcase.personal": "Personal",
      "showcase.room": "Room",
      "eq.flat": "Reference",
      "eq.vocal": "Vocal",
      "eq.bass": "Warm Bass",
      "eq.studio": "AutoEQ",
      "eq.readoutFlat": "Active preset: Reference (0.0 dB anti-clipping pre-gain across 10 bands).",
      "eq.readoutVocal": "Active preset: Vocal (-2.0 dB pre-gain, presence lift at 1-4 kHz).",
      "eq.readoutBass": "Active preset: Warm Bass (-3.5 dB pre-gain, low shelf boost at 31-125 Hz).",
      "eq.readoutStudio": "Active preset: AutoEQ (-2.5 dB pre-gain, balanced Harman target curve).",
      "how.title": "How a track moves",
      "how.card1Title": "Request queued",
      "how.card1Meta": "Desktop, Mobile QR, or AI",
      "how.step1": "First it enters through one typed GAP-QL door.",
      "how.card2Title": "Cedar evaluated",
      "how.card2Meta": "Origin + Rule-of-Two checked",
      "how.step2": "Then Cedar checks scope and provenance before execution.",
      "how.card3Title": "Connector runs",
      "how.card3Meta": "148 typed ops, 0 opaque JSON",
      "how.step3": "Next the Rust sink decodes, equalizes, and caches.",
      "how.card4Title": "Receipt sealed",
      "how.card4Meta": "Ed25519 + SSE room sync",
      "how.step4": "Finally every listener syncs and lossless undo stays ready.",
      "arch.title": "GAP v2.2.0 control plane",
      "arch.subA": "One registered Tauri IPC command (",
      "arch.subB": ") and one Axum port (",
      "arch.subC": ") serve desktop, web, mobile QR, CLI, MCP, and A2A peers over 22 zero-fork vendored crates.",
      "features.title": "Built like audio gear",
      "features.sub": "Five local subsystems designed for low latency, lossless rollback, and zero cloud lock-in.",
      "feat.1Title": "Dual-Channel Rust DSP",
      "feat.1Fact": "10-band Biquad EQ with AutoEQ and 5s CoreAudio idle hibernation.",
      "feat.2Title": "Two-Phase Smart Auto-EQ",
      "feat.2Fact": "Instant System-1 curve lookup refined by cached 70/30 hybrid LLM tuning.",
      "feat.3Title": "Chromaprint Upgrade",
      "feat.3Fact": "Progressive YouTube streaming hot-swaps to matching local lossless files.",
      "feat.4Title": "Cordis Physical Tag Undo",
      "feat.4Fact": "Snapshots original ID3, Vorbis, and MP4 tags before every AI mutation.",
      "feat.5Title": "PAKE v2 & Shazam Mic",
      "feat.5Fact": "Zero-cleartext Crockford pairing, guest QR rooms, and mic identification.",
      "stats.title": "How many listeners in your room?",
      "stats.label": "Connected listeners (LAN or Tunnel)",
      "stats.formula": "Calculated at 0.65 KB/s per listener for 1s SSE room-state metadata sync and heartbeats; audio streams separately with a 1 MiB ranged relay cap.",
      "faq.title": "Common questions",
      "faq.q1": "Does Omni Music work offline without cloud accounts?",
      "faq.a1": "Yes. Local playback, 10-band Rust DSP, SQLite FTS5 search, 7 self-hosted fonts, and listening rooms over your home LAN work offline with no account or telemetry.",
      "faq.q2": "How does an AI agent control Omni Music safely?",
      "faq.a2": "Every internal and external call passes through 7 Native Graph Connectors (148 typed GAP-QL ops) checked by default-deny Cedar policy, TransportOrigin provenance, Rule-of-Two taint tracking, and Ed25519 approval for destructive actions.",
      "faq.q3": "Can café guests join a Listening Room without installing an app?",
      "faq.a3": "Yes. Guests scan a rotatable QR code on desktop or TV screens to open the web client over LAN or Cloudflare Tunnel, request songs, upvote the queue, and hear synchronized playback via the 3-zone Web PLL drift controller.",
      "faq.q4": "Which AI models are supported for the Librarian and System-1?",
      "faq.a4": "System-2 connects to local Ollama, OpenAI-compatible gateways, or native Anthropic endpoints. Optional System-1 (Laya ONNX on port 8788, Gemini Decision, or Jev) handles fast intent routing in milliseconds.",
      "faq.q5": "Is there a CLI or MCP server for external agents?",
      "faq.a5a": "Yes. Omni Music exposes 5 fixed GAP meta-tools over HTTP /mcp and NGC-over-UDS at ",
      "faq.a5b": ", alongside the companion OmniMusicCLI with 22 subcommands and stdio MCP bridging.",
      "faq.q6": "What happens if the AI edits song tags I wanted to keep?",
      "faq.a6a": "Before mutating physical ID3, Vorbis, or MP4 tags, Omni Music snapshots original metadata via lofty into ",
      "faq.a6b": " so Cordis Undo restores both SQLite rows and audio files on disk.",
      "faq.q7": "What is the test coverage and license?",
      "faq.a7": "Omni Music is licensed under AGPL-3.0-only and verified with 540 Rust library tests, 58 Vitest suites (765 tests), and 889 symmetric en/vi/zh locale keys.",
      "cta.title": "Own every track.",
      "cta.sub": "Pick your platform to generate the local install command, or jump straight to GitHub Releases for signed builds.",
      "cta.dialogTitle": "Start Omni Music",
      "cta.hint": "Lowercase letters, numbers, or hyphens (up to 24 chars).",
      "cta.deviceLabel": "Room or device name",
      "cta.copy": "Copy command",
      "cta.guide": "Setup checklist",
      "cta.copied": "Command copied to clipboard.",
      "cta.copyFail": "Select and copy the command above manually.",
      "foot.product": "Product",
      "foot.dsp": "Dual-Channel DSP",
      "foot.docs": "Docs",
      "foot.releases": "Releases",
      "foot.source": "Source",
      "foot.endpoint": "Default local hub:",
      "foot.uds": "Local UDS peer:",
      "foot.version": "Current build:",
      "foot.top": "Back to top",
      "guide.title": "Local setup checklist",
      "guide.s1": "Install Node.js 22+, Rust 1.98.1+, ffmpeg, and yt-dlp.",
      "guide.s2a": "Run",
      "guide.s2b": "and verify with",
      "guide.s3a": "Launch desktop dev mode with",
      "guide.s3b": "or package via",
      "guide.s4": "Optional: connect Ollama or an OpenAI-compatible gateway in Settings, and toggle System-1 Laya ONNX when ready.",
      "guide.releases": "Open GitHub Releases",
      "guide.close": "Close"
    },
    vi: {
      "skip": "Chuyển đến nội dung chính",
      "hero.title": "Âm nhạc thuộc về bạn.",
      "hero.sub": "Trung tâm nhạc local-first cho máy tính và mạng LAN với Rust DSP 10 băng tần, Phòng nghe đồng bộ và AI Librarian theo chuẩn Graph Agent Protocol v2.2.0.",
      "hero.cta": "Tải v0.1.0",
      "hero.secondary": "Thử DSP trực tiếp",
      "hero.pause": "Tạm dừng",
      "hero.play": "Tiếp tục",
      "nav.arch": "Kiến trúc",
      "nav.features": "Tính năng",
      "nav.rooms": "Phòng nghe",
      "nav.faq": "Hỏi đáp",
      "showcase.titlePersonal": "Phát nhạc cá nhân",
      "showcase.titleRoom": "Đồng bộ phòng nghe",
      "showcase.descPersonal": "Chuyển đổi giữa hai kênh âm thanh Cá nhân và Phòng nghe độc lập trên luồng Rust DSP, hoặc thử ngay đường cong Equalizer 10 băng tần bên dưới.",
      "showcase.descRoom": "Ở chế độ Phòng nghe, đồng hồ server điều phối bộ khóa pha Web PLL 3 vùng qua LAN và Cloudflare Tunnel mà không chạm vào hàng đợi cá nhân.",
      "showcase.personal": "Cá nhân",
      "showcase.room": "Phòng nghe",
      "eq.flat": "Tham chiếu",
      "eq.vocal": "Giọng hát",
      "eq.bass": "Âm trầm ấm",
      "eq.studio": "AutoEQ",
      "eq.readoutFlat": "Preset đang bật: Tham chiếu (pre-gain chống méo 0.0 dB trên cả 10 băng tần).",
      "eq.readoutVocal": "Preset đang bật: Giọng hát (pre-gain -2.0 dB, nhấn rõ dải 1-4 kHz).",
      "eq.readoutBass": "Preset đang bật: Âm trầm ấm (pre-gain -3.5 dB, tăng dải trầm 31-125 Hz).",
      "eq.readoutStudio": "Preset đang bật: AutoEQ (pre-gain -2.5 dB, đường cong cân bằng kiểu Harman).",
      "how.title": "Hành trình một bài hát",
      "how.card1Title": "Vào hàng đợi",
      "how.card1Meta": "Desktop, QR di động hoặc AI",
      "how.step1": "Đầu tiên mọi yêu cầu đi qua một cửa GAP-QL định kiểu.",
      "how.card2Title": "Cedar kiểm duyệt",
      "how.card2Meta": "Nguồn gọi + Rule-of-Two",
      "how.step2": "Tiếp theo Cedar kiểm tra quyền và nguồn gốc trước khi chạy.",
      "how.card3Title": "Connector thực thi",
      "how.card3Meta": "148 op định kiểu, 0 JSON mù",
      "how.step3": "Sau đó luồng Rust giải mã, cân EQ và đệm dữ liệu.",
      "how.card4Title": "Biên lai xác thực",
      "how.card4Meta": "Ed25519 + SSE đồng bộ phòng",
      "how.step4": "Cuối cùng mọi thiết bị đồng bộ và sẵn sàng hoàn tác lossless.",
      "arch.title": "Tầng điều khiển GAP v2.2.0",
      "arch.subA": "Một lệnh Tauri IPC duy nhất (",
      "arch.subB": ") và một cổng Axum (",
      "arch.subC": ") phục vụ Desktop, web, QR di động, CLI, MCP và A2A qua 22 crate GAP vendored.",
      "features.title": "Chế tác như thiết bị audio",
      "features.sub": "Năm phân hệ chạy cục bộ hướng tới độ trễ thấp, hoàn tác nguyên gốc và không phụ thuộc đám mây.",
      "feat.1Title": "Rust DSP hai kênh",
      "feat.1Fact": "EQ Biquad 10 băng tần kèm AutoEQ và ngủ đông CoreAudio sau 5 giây.",
      "feat.2Title": "Smart Auto-EQ hai pha",
      "feat.2Fact": "Tra đường cong System-1 tức thì rồi tinh chỉnh hybrid 70/30 qua LLM.",
      "feat.3Title": "Nâng cấp Chromaprint",
      "feat.3Fact": "Luồng YouTube tự chuyển sang bản lossless cục bộ trùng dấu vân tay âm thanh.",
      "feat.4Title": "Cordis hoàn tác thẻ gốc",
      "feat.4Fact": "Lưu ảnh chụp thẻ ID3, Vorbis và MP4 gốc trước mọi thay đổi của AI.",
      "feat.5Title": "PAKE v2 & nhận diện mic",
      "feat.5Fact": "Ghép nối không truyền mã rõ, mã QR phòng nghe và nhận diện nhạc qua mic.",
      "stats.title": "Phòng của bạn có bao nhiêu người nghe?",
      "stats.label": "Người nghe kết nối (LAN hoặc Tunnel)",
      "stats.formula": "Tính theo 0.65 KB/s mỗi người nghe cho gói metadata SSE room-state 1s và heartbeat; luồng âm thanh tách riêng với trần relay 1 MiB theo dải byte.",
      "faq.title": "Câu hỏi thường gặp",
      "faq.q1": "Omni Music có hoạt động ngoại tuyến không cần tài khoản không?",
      "faq.a1": "Có. Phát nhạc cục bộ, Rust DSP 10 băng tần, tìm kiếm SQLite FTS5, 7 font tự lưu trữ và phòng nghe LAN đều chạy ngoại tuyến không thu thập dữ liệu.",
      "faq.q2": "AI agent điều khiển Omni Music an toàn bằng cách nào?",
      "faq.a2": "Mọi lệnh nội bộ và từ xa đều đi qua 7 Native Graph Connectors (148 thao tác GAP-QL định kiểu) được bảo vệ bởi Cedar mặc định từ chối, kiểm tra TransportOrigin, Rule-of-Two và duyệt Ed25519.",
      "faq.q3": "Khách quán cà phê có cần cài app để vào Phòng nghe không?",
      "faq.a3": "Không. Khách chỉ cần quét mã QR trên màn hình Desktop hoặc TV để mở trình web qua LAN/Cloudflare Tunnel, đề xuất bài hát, bình chọn và nghe đồng bộ bằng Web PLL 3 vùng.",
      "faq.q4": "Hỗ trợ những mô hình AI nào cho Librarian và System-1?",
      "faq.a4": "System-2 hỗ trợ Ollama cục bộ, gateway tương thích OpenAI và API Anthropic gốc. System-1 tùy chọn (Laya ONNX cổng 8788, Gemini Decision, Jev) phân luồng lệnh nhanh trong mili-giây.",
      "faq.q5": "Có CLI hay máy chủ MCP cho agent bên ngoài không?",
      "faq.a5a": "Có. Ứng dụng mở 5 meta-tool GAP cố định qua HTTP /mcp và NGC-over-UDS tại ",
      "faq.a5b": ", đi kèm OmniMusicCLI với 22 lệnh con và MCP stdio.",
      "faq.q6": "Nếu AI sửa nhầm thông tin thẻ bài hát thì sao?",
      "faq.a6a": "Trước khi ghi vào thẻ ID3, Vorbis hay MP4 trên ổ đĩa, Omni Music sao lưu dữ liệu gốc vào ",
      "faq.a6b": " để Cordis hoàn tác cả SQLite lẫn tệp nhạc.",
      "faq.q7": "Độ phủ kiểm thử và giấy phép ra sao?",
      "faq.a7": "Phát hành theo giấy phép AGPL-3.0-only, được kiểm chứng bằng 540 bài test Rust, 58 bộ test Vitest (765 test) và 889 khóa ngôn ngữ đối xứng en/vi/zh.",
      "cta.title": "Làm chủ từng bài hát.",
      "cta.sub": "Chọn hệ điều hành để tạo lệnh cài đặt cục bộ, hoặc mở GitHub Releases để tải bản đóng gói.",
      "cta.dialogTitle": "Khởi động Omni Music",
      "cta.hint": "Chữ thường, số hoặc dấu gạch nối (tối đa 24 ký tự).",
      "cta.deviceLabel": "Tên phòng hoặc thiết bị",
      "cta.copy": "Sao chép lệnh",
      "cta.guide": "Danh sách kiểm tra",
      "cta.copied": "Đã sao chép lệnh vào clipboard.",
      "cta.copyFail": "Hãy chọn và sao chép dòng lệnh phía trên thủ công.",
      "foot.product": "Sản phẩm",
      "foot.dsp": "DSP hai kênh",
      "foot.docs": "Tài liệu",
      "foot.releases": "Phát hành",
      "foot.source": "Mã nguồn",
      "foot.endpoint": "Hub cục bộ mặc định:",
      "foot.uds": "Peer UDS cục bộ:",
      "foot.version": "Bản hiện tại:",
      "foot.top": "Lên đầu trang",
      "guide.title": "Checklist cài đặt cục bộ",
      "guide.s1": "Cài Node.js 22+, Rust 1.98.1+, ffmpeg và yt-dlp.",
      "guide.s2a": "Chạy",
      "guide.s2b": "rồi kiểm chứng bằng",
      "guide.s3a": "Chạy chế độ dev bằng",
      "guide.s3b": "hoặc đóng gói bằng",
      "guide.s4": "Tùy chọn: kết nối Ollama hoặc gateway OpenAI trong Cài đặt, bật System-1 Laya ONNX khi cần.",
      "guide.releases": "Mở GitHub Releases",
      "guide.close": "Đóng"
    }
  };

  const EQ_PRESETS = {
    flat: [0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.50],
    vocal: [0.38, 0.42, 0.46, 0.54, 0.68, 0.78, 0.82, 0.66, 0.54, 0.48],
    bass: [0.88, 0.80, 0.68, 0.56, 0.48, 0.46, 0.50, 0.56, 0.60, 0.54],
    studio: [0.72, 0.64, 0.54, 0.48, 0.52, 0.62, 0.74, 0.68, 0.62, 0.56]
  };

  const EQ_KEY = {
    flat: "eq.readoutFlat",
    vocal: "eq.readoutVocal",
    bass: "eq.readoutBass",
    studio: "eq.readoutStudio"
  };

  let currentLang = document.documentElement.lang === "vi" ? "vi" : "en";
  let currentPreset = "flat";
  let currentChannel = "personal";
  let currentOs = "macos";
  let crossfadePaused = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  let slideIdx = 0;
  let slideTimer = null;

  const t = (key) => (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;

  function applyLang(lang) {
    currentLang = lang === "vi" ? "vi" : "en";
    document.documentElement.lang = currentLang;
    try {
      localStorage.setItem("omni-lang", currentLang);
    } catch (_) {}

    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (key) {
        el.textContent = t(key);
      }
    });

    const langLabel = document.getElementById("lang-label");
    const langBtn = document.getElementById("lang-toggle");
    if (langLabel) langLabel.textContent = currentLang === "en" ? "VI" : "EN";
    if (langBtn) {
      langBtn.setAttribute(
        "aria-label",
        currentLang === "en" ? "VI: Switch language to Vietnamese" : "EN: Chuyển ngôn ngữ sang tiếng Anh"
      );
    }
    updateChannelUI();
    updatePresetUI(currentPreset);
    updateCrossfadeLabel();
    updateThemeAria();
  }

  function updateThemeAria() {
    const themeBtn = document.getElementById("theme-toggle");
    if (!themeBtn) return;
    const isDark = document.documentElement.dataset.theme !== "light";
    const label =
      currentLang === "vi"
        ? isDark
          ? "Chuyển sang giao diện sáng"
          : "Chuyển sang giao diện tối"
        : isDark
          ? "Switch to light theme"
          : "Switch to dark theme";
    themeBtn.setAttribute("aria-label", label);
  }

  // Theme toggle
  const themeBtn = document.getElementById("theme-toggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
      document.documentElement.dataset.theme = next;
      try {
        localStorage.setItem("omni-theme", next);
      } catch (_) {}
      updateThemeAria();
    });
  }

  // Language toggle
  const langBtn = document.getElementById("lang-toggle");
  if (langBtn) {
    langBtn.addEventListener("click", () => {
      applyLang(currentLang === "en" ? "vi" : "en");
    });
  }

  // Hero slow crossfade (WCAG 2.2.2 Pause/Play control, paused when hidden)
  const slides = Array.from(document.querySelectorAll(".hero-photo"));
  const cfBtn = document.getElementById("crossfade-toggle");
  const cfLabel = document.getElementById("crossfade-label");

  function updateCrossfadeLabel() {
    if (!cfBtn || !cfLabel) return;
    cfBtn.classList.toggle("is-paused", crossfadePaused);
    cfLabel.textContent = crossfadePaused ? t("hero.play") : t("hero.pause");
    const sr = document.getElementById("crossfade-sr");
    if (sr) {
      sr.textContent = currentLang === "vi" ? " chuyển ảnh nền" : " gallery crossfade";
    }
  }

  function advanceSlide() {
    if (crossfadePaused || document.hidden || slides.length < 2) return;
    slides[slideIdx].classList.remove("is-active");
    slideIdx = (slideIdx + 1) % slides.length;
    slides[slideIdx].classList.add("is-active");
  }

  function startSlideTimer() {
    if (slideTimer) clearInterval(slideTimer);
    if (!crossfadePaused && slides.length > 1) {
      slideTimer = setInterval(advanceSlide, 5500);
    }
  }

  if (cfBtn) {
    cfBtn.addEventListener("click", () => {
      crossfadePaused = !crossfadePaused;
      updateCrossfadeLabel();
      startSlideTimer();
    });
  }

  document.addEventListener("visibilitychange", () => {
    if (document.hidden && slideTimer) {
      clearInterval(slideTimer);
      slideTimer = null;
    } else if (!document.hidden && !crossfadePaused) {
      startSlideTimer();
    }
  });

  // Showcase Dual-Channel switch + 10-band EQ presets
  const showcase = document.getElementById("showcase");
  const channelSwitch = document.getElementById("channel-switch");
  const showcaseTitle = document.getElementById("showcase-title");
  const showcaseDesc = showcase ? showcase.querySelector(".showcase-copy p") : null;
  const eqFills = Array.from(document.querySelectorAll(".dsp-fill"));
  const eqSummary = document.getElementById("eq-summary");
  const presetBtns = Array.from(document.querySelectorAll(".preset-btn"));

  function updateChannelUI() {
    if (!showcase) return;
    showcase.dataset.channel = currentChannel;
    if (showcaseTitle) {
      showcaseTitle.textContent =
        currentChannel === "room" ? t("showcase.titleRoom") : t("showcase.titlePersonal");
    }
    if (showcaseDesc) {
      showcaseDesc.textContent =
        currentChannel === "room" ? t("showcase.descRoom") : t("showcase.descPersonal");
    }
    document.querySelectorAll(".channel-option").forEach((opt) => {
      opt.classList.toggle("is-on", opt.getAttribute("data-opt") === currentChannel);
    });
    if (channelSwitch) {
      channelSwitch.setAttribute(
        "aria-label",
        currentLang === "vi"
          ? "Cá nhân / Phòng nghe: Chuyển nguồn phát"
          : "Personal / Room: Toggle playback source"
      );
    }
  }

  function updatePresetUI(preset) {
    currentPreset = EQ_PRESETS[preset] ? preset : "flat";
    const gains = EQ_PRESETS[currentPreset];
    eqFills.forEach((fill, idx) => {
      fill.style.setProperty("--gain", String(gains[idx] ?? 0.5));
    });
    presetBtns.forEach((btn) => {
      const active = btn.getAttribute("data-preset") === currentPreset;
      btn.classList.toggle("is-selected", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    });
    if (eqSummary) {
      eqSummary.textContent = t(EQ_KEY[currentPreset]);
    }
  }

  if (channelSwitch) {
    channelSwitch.addEventListener("click", () => {
      currentChannel = currentChannel === "personal" ? "room" : "personal";
      updateChannelUI();
    });
  }

  presetBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      updatePresetUI(btn.getAttribute("data-preset") || "flat");
    });
  });

  // Bandwidth slider (0.65 KB/s SSE room-state metadata per listener)
  const slider = document.getElementById("listener-slider");
  const listenerCount = document.getElementById("listener-count");
  const bandwidthValue = document.getElementById("bandwidth-value");

  function updateBandwidth() {
    if (!slider || !listenerCount || !bandwidthValue) return;
    const count = Math.max(1, Math.min(100, Number(slider.value) || 24));
    listenerCount.textContent = String(count);
    bandwidthValue.textContent = (count * 0.65).toFixed(1);
  }

  if (slider) {
    slider.addEventListener("input", updateBandwidth);
    updateBandwidth();
  }

  // Interactive setup command generator
  const deviceInput = document.getElementById("device-name");
  const osBtns = Array.from(document.querySelectorAll(".os-btn"));
  const installCmd = document.getElementById("install-cmd");
  const copyBtn = document.getElementById("copy-cmd");
  const copyStatus = document.getElementById("copy-status");

  function sanitizeRoomSlug(raw) {
    return (raw || "")
      .toLowerCase()
      .replace(/[^a-z0-9-]/g, "-")
      .replace(/-+/g, "-")
      .replace(/^-|-$/g, "")
      .slice(0, 24) || "cosmos-station";
  }

  function updateInstallCommand() {
    if (!installCmd) return;
    const slug = sanitizeRoomSlug(deviceInput ? deviceInput.value : "cosmos-station");
    if (currentOs === "macos") {
      installCmd.textContent = `OMNI_ROOM="${slug}" ./install.sh --build`;
    } else if (currentOs === "linux") {
      installCmd.textContent = `OMNI_ROOM="${slug}" npm run tauri build -- --bundles deb,appimage`;
    } else {
      installCmd.textContent = `$env:OMNI_ROOM="${slug}"; npm run tauri build -- --bundles msi,nsis`;
    }
  }

  osBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      currentOs = btn.getAttribute("data-os") || "macos";
      osBtns.forEach((b) => b.classList.toggle("is-selected", b === btn));
      updateInstallCommand();
    });
  });

  if (deviceInput) {
    deviceInput.addEventListener("input", updateInstallCommand);
  }
  updateInstallCommand();

  if (copyBtn && installCmd && copyStatus) {
    copyBtn.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(installCmd.textContent || "");
        copyStatus.textContent = t("cta.copied");
      } catch (_) {
        copyStatus.textContent = t("cta.copyFail");
      }
    });
  }

  // Native <dialog closedby="any"> checklist
  const guideDialog = document.getElementById("guide-dialog");
  const openGuideBtn = document.getElementById("open-guide");
  const closeGuideBtn = document.getElementById("close-guide");

  if (openGuideBtn && guideDialog && typeof guideDialog.showModal === "function") {
    openGuideBtn.addEventListener("click", () => guideDialog.showModal());
  }
  if (closeGuideBtn && guideDialog) {
    closeGuideBtn.addEventListener("click", () => guideDialog.close());
  }

  // Staggered scroll reveals (never stuck hidden if JS or IO unavailable)
  const revealItems = Array.from(document.querySelectorAll("[data-reveal]"));
  const reducedMotion = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (!reducedMotion && "IntersectionObserver" in window && revealItems.length) {
    const viewportH = window.innerHeight || 900;
    const initiallyVisible = revealItems.map((el) => el.getBoundingClientRect().top < viewportH * 1.05);
    revealItems.forEach((el, idx) => {
      el.style.setProperty("--delay", `${(idx % 4) * 70}ms`);
      if (initiallyVisible[idx]) {
        el.classList.add("is-visible");
      }
    });
    document.documentElement.classList.add("js-anim");
    const io = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            entry.target.classList.add("is-visible");
            io.unobserve(entry.target);
          }
        });
      },
      { threshold: 0.12 }
    );
    revealItems.forEach((el) => {
      if (!el.classList.contains("is-visible")) io.observe(el);
    });
  }

  applyLang(currentLang);
  startSlideTimer();
})();
