(() => {
  const I18N = {
    en: {
      "skip": "Skip to main content",
      "nav.film": "Film",
      "nav.demo": "Demo",
      "nav.dsp": "DSP",
      "nav.arch": "Architecture",
      "nav.install": "Install",
      "nav.rooms": "Rooms",
      "hero.eyebrow": "Omni Ecosystem Demo · Infinite Agent Labs — Non-Commercial Showcase",
      "hero.title": "Sound that stays yours.",
      "hero.sub": "A non-commercial demonstration music hub for the Omni Ecosystem by Infinite Agent Labs — showcasing macOS, Linux, NixOS, and Windows playback with 10-band Rust DSP, synchronized Listening Rooms, and a Cedar-guarded GAP v2.2.0 AI Librarian.",
      "hero.watch": "Watch Keynote Film",
      "hero.cta": "Download v0.1.0",
      "hero.pause": "Pause",
      "hero.play": "Play",
      "hero.sound": "Play with sound (0:27)",
      "demo.title": "See every feature work.",
      "demo.sub": "Three guided 10-second chapters recorded against the real Svelte 5 interface of Omni Music.",
      "demo.c1Title": "Dual-Channel 10-Band DSP",
      "demo.c1Desc": "Switch isolated Personal and Room sinks and apply Harman AutoEQ with anti-clipping pre-gain.",
      "demo.c2Title": "Listening Rooms & Café QR",
      "demo.c2Desc": "Scan the live QR code, queue guest song requests, and lock devices via Web PLL sync.",
      "demo.c3Title": "GAP v2.2.0 AI Librarian",
      "demo.c3Desc": "System-1 routing, Cedar RBAC verification, Ed25519 receipt sealing, and Cordis tag undo.",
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
      "feat.5Title": "PAKE v2 & Audio Mic ID",
      "feat.5Fact": "Zero-cleartext Crockford pairing, guest QR rooms, and mic identification.",
      "stats.title": "How many listeners in your room?",
      "stats.label": "Connected listeners (LAN or Tunnel)",
      "stats.formula": "Calculated at 0.65 KB/s per listener for 1s SSE room-state metadata sync and heartbeats; audio streams separately with a 1 MiB ranged relay cap.",
      "faq.title": "Common questions",
      "faq.q1": "Does Omni Music work offline without cloud accounts?",
      "faq.a1": "Yes. Local playback, 10-band Rust DSP, SQLite FTS5 search, 7 self-hosted fonts, and listening rooms over your home LAN work offline with no account or telemetry.",
      "faq.q2": "How do I install and run Omni Music on NixOS?",
      "faq.a2a": "Run the AppImage release via ",
      "faq.a2b": " (enable ",
      "faq.a2c": "), or build from source using the repo's ",
      "faq.a2d": " with ",
      "faq.a2e": ". On Wayland or NVIDIA, prepend ",
      "faq.q3": "How does an AI agent control Omni Music safely?",
      "faq.a3": "Every internal and external call passes through 7 Native Graph Connectors (148 typed GAP-QL ops) checked by default-deny Cedar policy, TransportOrigin provenance, Rule-of-Two taint tracking, and Ed25519 approval for destructive actions.",
      "faq.q4": "Can café guests join a Listening Room without installing an app?",
      "faq.a4": "Yes. Guests scan a rotatable QR code on desktop or TV screens to open the web client over LAN or Cloudflare Tunnel, request songs, upvote the queue, and hear synchronized playback via the 3-zone Web PLL drift controller.",
      "faq.q5": "Which AI models are supported for the Librarian and System-1?",
      "faq.a5": "System-2 connects to local Ollama, OpenAI-compatible gateways, or native Anthropic endpoints. Optional System-1 (Laya ONNX on port 8788, Gemini Decision, or Jev) handles fast intent routing in milliseconds.",
      "faq.q6": "Is there a CLI or MCP server for external agents?",
      "faq.a6a": "Yes. Omni Music exposes 5 fixed GAP meta-tools over HTTP /mcp and NGC-over-UDS at ",
      "faq.a6b": ", alongside the companion OmniMusicCLI with 22 subcommands and stdio MCP bridging.",
      "faq.q7": "What happens if the AI edits song tags I wanted to keep?",
      "faq.a7a": "Before mutating physical ID3, Vorbis, or MP4 tags, Omni Music snapshots original metadata via lofty into ",
      "faq.a7b": " so Cordis Undo restores both SQLite rows and audio files on disk.",
      "faq.q8": "What is the test coverage and license?",
      "faq.a8": "Omni Music is a non-commercial Omni Ecosystem demonstration project by Infinite Agent Labs licensed under PolyForm-Noncommercial-1.0.0 (not for commercial or production use; any future official release would use paid, commercially licensed data channels). Verified with 540 Rust library tests, 59 Vitest suites (773 tests), and 889 symmetric en/vi/zh locale keys.",
      "cta.title": "Own every track.",
      "cta.sub": "Pick macOS, Linux, NixOS, or Windows to generate your local setup command, or open the checklist for AppImage and Wayland notes.",
      "cta.dialogTitle": "Start Omni Music",
      "cta.hint": "Lowercase letters, numbers, or hyphens (up to 24 chars).",
      "cta.deviceLabel": "Room or device name",
      "cta.noteMacos": "Builds and ad-hoc signs /Applications/Omni Music.app on Apple Silicon or Intel macOS.",
      "cta.noteLinux": "Produces .deb and .AppImage bundles on Ubuntu 24.04 / Debian / Fedora.",
      "cta.noteNixos": "Uses the repo's flake.nix devShell (WebKitGTK, ALSA, D-Bus, ffmpeg, yt-dlp). Or run a release with appimage-run.",
      "cta.noteWindows": "Builds .msi and NSIS .exe installers on Windows x64.",
      "cta.copy": "Copy command",
      "cta.guide": "Setup & NixOS guide",
      "cta.copied": "Command copied to clipboard.",
      "cta.copyFail": "Select and copy the command above manually.",
      "cinema.title": "Omni Music Keynote Film (0:27)",
      "foot.product": "Product",
      "foot.dsp": "Dual-Channel DSP",
      "foot.docs": "Docs",
      "foot.releases": "Releases",
      "foot.source": "Source",
      "foot.disclaimer": "Disclaimer",
      "foot.endpoint": "Default local hub:",
      "foot.uds": "Local UDS peer:",
      "foot.version": "Current build:",
      "foot.top": "Back to top",
      "legal.title": "Demo Notice, Non-Commercial Scope & Disclaimer",
      "legal.intro": "Omni Music is a technical demonstration showcase of the Omni Ecosystem, developed by Infinite Agent Labs. It is licensed strictly under PolyForm-Noncommercial-1.0.0 for personal research, evaluation, education, and non-commercial demonstration only.",
      "legal.p1": "No commercial or production use: commercial operation, production deployment, hosted services, monetization, or competing directly with official music/streaming platforms is strictly prohibited.",
      "legal.p2": "Future official product commitment: if Omni Music ever becomes an official commercial or production release, Infinite Agent Labs will exclusively use official paid, commercially licensed APIs and data channels.",
      "legal.p3": "Brand reservation: all rights to \"Omni Music\", \"Omni\", and \"Infinite Agent Labs\" are reserved. No trademark license is granted by LICENSE. Independent demo; not affiliated with or endorsed by Spotify, YouTube, Apple Music, Shazam, or other third-party brands.",
      "legal.p4": "Liability disclaimer: provided \"AS IS\" without warranty or liability of any kind. Infinite Agent Labs disclaims responsibility for damages, copyright claims, or third-party Terms of Service violations arising from use or unauthorized commercial/production deployment.",
      "legal.link": "Read full bilingual DISCLAIMER.md on GitHub",
      "guide.title": "Local & NixOS setup checklist",
      "guide.s1": "Install Node.js 22+, Rust 1.98.1+, ffmpeg, and yt-dlp.",
      "guide.s2a": "Run",
      "guide.s2b": "and verify with",
      "guide.s3a": "NixOS (source): enter",
      "guide.s3b": "using",
      "guide.s3c": "or run a release via",
      "guide.s4a": "NixOS (AppImage): set",
      "guide.s4b": "and use",
      "guide.s4c": "on Wayland or NVIDIA.",
      "guide.s5": "Optional: connect Ollama or an OpenAI-compatible gateway in Settings, and enable System-1 Laya ONNX when ready.",
      "guide.releases": "Open GitHub Releases",
      "guide.close": "Close"
    },
    vi: {
      "skip": "Chuyển đến nội dung chính",
      "nav.film": "Phim",
      "nav.demo": "Demo",
      "nav.dsp": "DSP",
      "nav.arch": "Kiến trúc",
      "nav.install": "Cài đặt",
      "nav.rooms": "Phòng nghe",
      "hero.eyebrow": "Sản phẩm Demo Hệ sinh thái Omni · Infinite Agent Labs — Phi thương mại",
      "hero.title": "Âm nhạc thuộc về bạn.",
      "hero.sub": "Sản phẩm trình diễn phi thương mại thuộc hệ sinh thái Omni do Infinite Agent Labs phát triển — minh họa trình phát nhạc macOS, Linux, NixOS, Windows với Rust DSP 10 băng tần, Phòng nghe đồng bộ và AI Librarian theo chuẩn GAP v2.2.0.",
      "hero.watch": "Xem Keynote Film",
      "hero.cta": "Tải v0.1.0",
      "hero.pause": "Tạm dừng",
      "hero.play": "Tiếp tục",
      "hero.sound": "Phát có âm thanh (0:27)",
      "demo.title": "Xem từng tính năng chạy thật.",
      "demo.sub": "Ba chương hướng dẫn dài 10 giây quay trực tiếp trên giao diện Svelte 5 thật của Omni Music.",
      "demo.c1Title": "DSP 10 băng tần hai kênh",
      "demo.c1Desc": "Chuyển đổi kênh Cá nhân/Phòng nghe độc lập và bật Harman AutoEQ kèm pre-gain chống méo.",
      "demo.c2Title": "Phòng nghe & QR quán cà phê",
      "demo.c2Desc": "Quét mã QR trực tiếp, nhận bài khách đề xuất và khóa pha các thiết bị bằng Web PLL.",
      "demo.c3Title": "AI Librarian GAP v2.2.0",
      "demo.c3Desc": "Định tuyến System-1, kiểm duyệt Cedar RBAC, ký biên lai Ed25519 và hoàn tác thẻ Cordis.",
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
      "faq.q2": "Cài đặt và chạy Omni Music trên NixOS như thế nào?",
      "faq.a2a": "Chạy bản phát hành AppImage qua ",
      "faq.a2b": " (bật ",
      "faq.a2c": "), hoặc build từ mã nguồn bằng ",
      "faq.a2d": " với ",
      "faq.a2e": ". Trên Wayland hoặc NVIDIA, thêm ",
      "faq.q3": "AI agent điều khiển Omni Music an toàn bằng cách nào?",
      "faq.a3": "Mọi lệnh nội bộ và từ xa đều đi qua 7 Native Graph Connectors (148 thao tác GAP-QL định kiểu) được bảo vệ bởi Cedar mặc định từ chối, kiểm tra TransportOrigin, Rule-of-Two và duyệt Ed25519.",
      "faq.q4": "Khách quán cà phê có cần cài app để vào Phòng nghe không?",
      "faq.a4": "Không. Khách chỉ cần quét mã QR trên màn hình Desktop hoặc TV để mở trình web qua LAN/Cloudflare Tunnel, đề xuất bài hát, bình chọn và nghe đồng bộ bằng Web PLL 3 vùng.",
      "faq.q5": "Hỗ trợ những mô hình AI nào cho Librarian và System-1?",
      "faq.a5": "System-2 hỗ trợ Ollama cục bộ, gateway tương thích OpenAI và API Anthropic gốc. System-1 tùy chọn (Laya ONNX cổng 8788, Gemini Decision, Jev) phân luồng lệnh nhanh trong mili-giây.",
      "faq.q6": "Có CLI hay máy chủ MCP cho agent bên ngoài không?",
      "faq.a6a": "Có. Ứng dụng mở 5 meta-tool GAP cố định qua HTTP /mcp và NGC-over-UDS tại ",
      "faq.a6b": ", đi kèm OmniMusicCLI với 22 lệnh con và MCP stdio.",
      "faq.q7": "Nếu AI sửa nhầm thông tin thẻ bài hát thì sao?",
      "faq.a7a": "Trước khi ghi vào thẻ ID3, Vorbis hay MP4 trên ổ đĩa, Omni Music sao lưu dữ liệu gốc vào ",
      "faq.a7b": " để Cordis hoàn tác cả SQLite lẫn tệp nhạc.",
      "faq.q8": "Độ phủ kiểm thử và giấy phép ra sao?",
      "faq.a8": "Omni Music là sản phẩm demo phi thương mại thuộc hệ sinh thái Omni của Infinite Agent Labs, cấp phép theo PolyForm-Noncommercial-1.0.0 (cấm dùng thương mại/production; nếu phát hành chính thức trong tương lai sẽ dùng kênh dữ liệu trả phí có bản quyền). Đã kiểm chứng với 540 bài test Rust, 59 bộ test Vitest (773 test) và 889 khóa ngôn ngữ đối xứng en/vi/zh.",
      "cta.title": "Làm chủ từng bài hát.",
      "cta.sub": "Chọn macOS, Linux, NixOS hoặc Windows để tạo lệnh cài đặt cục bộ, hoặc mở hướng dẫn chi tiết cho AppImage và Wayland.",
      "cta.dialogTitle": "Khởi động Omni Music",
      "cta.hint": "Chữ thường, số hoặc dấu gạch nối (tối đa 24 ký tự).",
      "cta.deviceLabel": "Tên phòng hoặc thiết bị",
      "cta.noteMacos": "Đóng gói và ký ad-hoc /Applications/Omni Music.app cho cả Apple Silicon và Intel.",
      "cta.noteLinux": "Xuất gói .deb và .AppImage trên Ubuntu 24.04 / Debian / Fedora.",
      "cta.noteNixos": "Dùng devShell trong flake.nix (đủ WebKitGTK, ALSA, D-Bus, ffmpeg, yt-dlp) hoặc chạy bản release bằng appimage-run.",
      "cta.noteWindows": "Xuất bộ cài .msi và NSIS .exe cho Windows x64.",
      "cta.copy": "Sao chép lệnh",
      "cta.guide": "Hướng dẫn cài & NixOS",
      "cta.copied": "Đã sao chép lệnh vào clipboard.",
      "cta.copyFail": "Hãy chọn và sao chép dòng lệnh phía trên thủ công.",
      "cinema.title": "Omni Music Keynote Film (0:27)",
      "foot.product": "Sản phẩm",
      "foot.dsp": "DSP hai kênh",
      "foot.docs": "Tài liệu",
      "foot.releases": "Phát hành",
      "foot.source": "Mã nguồn",
      "foot.disclaimer": "Từ chối trách nhiệm",
      "foot.endpoint": "Hub cục bộ mặc định:",
      "foot.uds": "Peer UDS cục bộ:",
      "foot.version": "Bản hiện tại:",
      "foot.top": "Lên đầu trang",
      "legal.title": "Thông báo Demo, Phạm vi Phi thương mại & Từ chối Trách nhiệm",
      "legal.intro": "Omni Music là sản phẩm demo thuộc hệ sinh thái Omni, do Infinite Agent Labs phát triển. Mã nguồn được cấp phép nghiêm ngặt theo PolyForm-Noncommercial-1.0.0 chỉ cho nghiên cứu, học tập, đánh giá kỹ thuật và trình diễn phi thương mại.",
      "legal.p1": "Nghiêm cấm thương mại & production: không được sử dụng cho mục đích thương mại, triển khai production, vận hành dịch vụ thu phí hay kinh doanh nhằm cạnh tranh trực tiếp với các nền tảng âm nhạc/streaming chính thức.",
      "legal.p2": "Cam kết kênh dữ liệu trả phí: nếu trở thành sản phẩm chính thức trong tương lai, Infinite Agent Labs sẽ sử dụng hoàn toàn các kênh dữ liệu và API trả phí có bản quyền chính thức.",
      "legal.p3": "Bảo lưu thương hiệu: toàn bộ quyền đối với tên \"Omni Music\", \"Omni\" và \"Infinite Agent Labs\" được bảo lưu; LICENSE không cấp quyền sử dụng nhãn hiệu. Dự án demo độc lập, không liên kết hay đại diện cho Spotify, YouTube, Apple Music, Shazam hoặc các thương hiệu bên thứ ba khác.",
      "legal.p4": "Miễn trừ trách nhiệm: phần mềm được cung cấp nguyên trạng (\"AS IS\"), không kèm bảo hành. Infinite Agent Labs miễn trừ mọi trách nhiệm đối với thiệt hại, tranh chấp bản quyền hoặc vi phạm điều khoản bên thứ ba phát sinh từ việc sử dụng hay triển khai trái phép.",
      "legal.link": "Đọc toàn văn DISCLAIMER.md (EN/VI) trên GitHub",
      "guide.title": "Checklist cài đặt cục bộ & NixOS",
      "guide.s1": "Cài Node.js 22+, Rust 1.98.1+, ffmpeg và yt-dlp.",
      "guide.s2a": "Chạy",
      "guide.s2b": "rồi kiểm chứng bằng",
      "guide.s3a": "NixOS (mã nguồn): chạy",
      "guide.s3b": "từ",
      "guide.s3c": "hoặc chạy bản phát hành qua",
      "guide.s4a": "NixOS (AppImage): bật",
      "guide.s4b": "và thêm",
      "guide.s4c": "trên Wayland hoặc NVIDIA.",
      "guide.s5": "Tùy chọn: kết nối Ollama hoặc gateway OpenAI trong Cài đặt, bật System-1 Laya ONNX khi cần.",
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

  const EQ_KEY = { flat: "eq.readoutFlat", vocal: "eq.readoutVocal", bass: "eq.readoutBass", studio: "eq.readoutStudio" };
  const OS_NOTE_KEY = { macos: "cta.noteMacos", linux: "cta.noteLinux", nixos: "cta.noteNixos", windows: "cta.noteWindows" };

  let currentLang = document.documentElement.lang === "vi" ? "vi" : "en";
  let currentPreset = "flat";
  let currentChannel = "personal";
  let currentOs = "macos";
  const reducedMotion = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  const t = (key) => (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;

  function applyLang(lang) {
    currentLang = lang === "vi" ? "vi" : "en";
    document.documentElement.lang = currentLang;
    try { localStorage.setItem("omni-lang", currentLang); } catch (_) {}

    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (key) el.textContent = t(key);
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
    updateHeroVideoButton();
    updateThemeAria();
    updateOsNote();
  }

  function updateThemeAria() {
    const themeBtn = document.getElementById("theme-toggle");
    if (!themeBtn) return;
    const isDark = document.documentElement.dataset.theme !== "light";
    themeBtn.setAttribute(
      "aria-label",
      currentLang === "vi"
        ? (isDark ? "Chuyển sang giao diện sáng" : "Chuyển sang giao diện tối")
        : (isDark ? "Switch to light theme" : "Switch to dark theme")
    );
  }

  const themeBtn = document.getElementById("theme-toggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const next = document.documentElement.dataset.theme === "light" ? "dark" : "light";
      document.documentElement.dataset.theme = next;
      try { localStorage.setItem("omni-theme", next); } catch (_) {}
      updateThemeAria();
    });
  }

  const langBtn = document.getElementById("lang-toggle");
  if (langBtn) {
    langBtn.addEventListener("click", () => applyLang(currentLang === "en" ? "vi" : "en"));
  }

  // Hero commercial video controls (WCAG 2.2.2) + full-screen sound modal
  const heroVideo = document.getElementById("hero-video");
  const heroToggle = document.getElementById("hero-video-toggle");
  const heroLabel = document.getElementById("hero-video-label");
  const heroSr = document.getElementById("hero-video-sr");
  const cinemaDialog = document.getElementById("cinema-dialog");
  const cinemaVideo = document.getElementById("cinema-video");
  const openCinemaBtn = document.getElementById("open-cinema");
  const soundOpenBtn = document.getElementById("hero-sound-open");
  const closeCinemaBtn = document.getElementById("close-cinema");

  function updateHeroVideoButton() {
    if (!heroVideo || !heroToggle || !heroLabel) return;
    const paused = heroVideo.paused;
    heroToggle.classList.toggle("is-paused", paused);
    heroLabel.textContent = paused ? t("hero.play") : t("hero.pause");
    if (heroSr) heroSr.textContent = currentLang === "vi" ? " video giới thiệu" : " keynote video";
  }

  if (heroVideo && reducedMotion) {
    heroVideo.removeAttribute("autoplay");
    heroVideo.pause();
  }

  if (heroVideo && heroToggle) {
    heroToggle.addEventListener("click", () => {
      if (heroVideo.paused) {
        heroVideo.play().catch(() => {});
      } else {
        heroVideo.pause();
      }
      updateHeroVideoButton();
    });
    heroVideo.addEventListener("play", updateHeroVideoButton);
    heroVideo.addEventListener("pause", updateHeroVideoButton);
  }

  function openCinema() {
    if (!cinemaDialog || typeof cinemaDialog.showModal !== "function") return;
    if (heroVideo) heroVideo.pause();
    cinemaDialog.showModal();
    if (cinemaVideo) {
      cinemaVideo.muted = false;
      cinemaVideo.currentTime = 0;
      cinemaVideo.play().catch(() => {});
    }
  }

  if (openCinemaBtn) openCinemaBtn.addEventListener("click", openCinema);
  if (soundOpenBtn) soundOpenBtn.addEventListener("click", openCinema);
  if (closeCinemaBtn && cinemaDialog) {
    closeCinemaBtn.addEventListener("click", () => cinemaDialog.close());
  }
  if (cinemaDialog && cinemaVideo) {
    cinemaDialog.addEventListener("close", () => {
      cinemaVideo.pause();
      if (heroVideo && !reducedMotion) heroVideo.play().catch(() => {});
    });
  }

  // 3-Chapter feature demo player
  const demoVideo = document.getElementById("demo-video");
  const chapterBtns = Array.from(document.querySelectorAll(".chapter-btn"));

  function setActiveChapter(idx) {
    chapterBtns.forEach((btn, i) => {
      const on = i === idx;
      btn.classList.toggle("is-active", on);
      btn.setAttribute("aria-selected", on ? "true" : "false");
    });
  }

  chapterBtns.forEach((btn, idx) => {
    btn.addEventListener("click", () => {
      const sec = Number(btn.getAttribute("data-chapter-time")) || 0;
      setActiveChapter(idx);
      if (demoVideo) {
        demoVideo.currentTime = sec;
        demoVideo.play().catch(() => {});
      }
    });
  });

  if (demoVideo) {
    demoVideo.addEventListener("timeupdate", () => {
      const cur = demoVideo.currentTime || 0;
      const idx = cur >= 20 ? 2 : cur >= 10 ? 1 : 0;
      setActiveChapter(idx);
    });
  }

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
      showcaseTitle.textContent = currentChannel === "room" ? t("showcase.titleRoom") : t("showcase.titlePersonal");
    }
    if (showcaseDesc) {
      showcaseDesc.textContent = currentChannel === "room" ? t("showcase.descRoom") : t("showcase.descPersonal");
    }
    document.querySelectorAll(".channel-option").forEach((opt) => {
      opt.classList.toggle("is-on", opt.getAttribute("data-opt") === currentChannel);
    });
    if (channelSwitch) {
      channelSwitch.setAttribute(
        "aria-label",
        currentLang === "vi" ? "Cá nhân / Phòng nghe: Chuyển nguồn phát" : "Personal / Room: Toggle playback source"
      );
    }
  }

  function updatePresetUI(preset) {
    currentPreset = EQ_PRESETS[preset] ? preset : "flat";
    const gains = EQ_PRESETS[currentPreset];
    eqFills.forEach((fill, idx) => fill.style.setProperty("--gain", String(gains[idx] ?? 0.5)));
    presetBtns.forEach((btn) => {
      const active = btn.getAttribute("data-preset") === currentPreset;
      btn.classList.toggle("is-selected", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    });
    if (eqSummary) eqSummary.textContent = t(EQ_KEY[currentPreset]);
  }

  if (channelSwitch) {
    channelSwitch.addEventListener("click", () => {
      currentChannel = currentChannel === "personal" ? "room" : "personal";
      updateChannelUI();
    });
  }
  presetBtns.forEach((btn) => btn.addEventListener("click", () => updatePresetUI(btn.getAttribute("data-preset") || "flat")));

  // Bandwidth slider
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

  // 4-Platform command generator (macOS, Linux, NixOS, Windows)
  const deviceInput = document.getElementById("device-name");
  const osBtns = Array.from(document.querySelectorAll(".os-btn"));
  const installCmd = document.getElementById("install-cmd");
  const osNote = document.getElementById("os-note");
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

  function updateOsNote() {
    if (osNote) osNote.textContent = t(OS_NOTE_KEY[currentOs] || "cta.noteMacos");
  }

  function updateInstallCommand() {
    if (!installCmd) return;
    const slug = sanitizeRoomSlug(deviceInput ? deviceInput.value : "cosmos-station");
    if (currentOs === "macos") {
      installCmd.textContent = `OMNI_ROOM="${slug}" ./install.sh --build`;
    } else if (currentOs === "linux") {
      installCmd.textContent = `OMNI_ROOM="${slug}" npm run tauri build -- --bundles deb,appimage`;
    } else if (currentOs === "nixos") {
      installCmd.textContent = `OMNI_ROOM="${slug}" nix develop --command env WEBKIT_DISABLE_DMABUF_RENDERER=1 npm run tauri dev`;
    } else {
      installCmd.textContent = `$env:OMNI_ROOM="${slug}"; npm run tauri build -- --bundles msi,nsis`;
    }
    updateOsNote();
  }

  osBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      currentOs = btn.getAttribute("data-os") || "macos";
      osBtns.forEach((b) => b.classList.toggle("is-selected", b === btn));
      updateInstallCommand();
    });
  });
  if (deviceInput) deviceInput.addEventListener("input", updateInstallCommand);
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

  // Batched scroll reveals (no forced reflow)
  const revealItems = Array.from(document.querySelectorAll("[data-reveal]"));
  if (!reducedMotion && "IntersectionObserver" in window && revealItems.length) {
    const viewportH = window.innerHeight || 900;
    const initiallyVisible = revealItems.map((el) => el.getBoundingClientRect().top < viewportH * 1.05);
    revealItems.forEach((el, idx) => {
      el.style.setProperty("--delay", `${(idx % 4) * 65}ms`);
      if (initiallyVisible[idx]) el.classList.add("is-visible");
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
      { threshold: 0.1 }
    );
    revealItems.forEach((el) => {
      if (!el.classList.contains("is-visible")) io.observe(el);
    });
  }

  // Initialize taste-skill GSAP ScrollTrigger + Lenis scenes when loaded
  if (window.Stage && typeof window.Stage.init === "function") {
    window.Stage.smooth();
    window.Stage.init();
  }

  applyLang(currentLang);
})();
