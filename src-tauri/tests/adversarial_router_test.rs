//! Adversarial stress test harness for Milestone 3 (Flaw #7):
//! Word-boundary System-1 intent routing keyword matching.

use app_lib::system_one::{is_word_boundary_match, route_agent_intent};
use std::time::Instant;

#[test]
fn test_adversarial_false_positives_corpus() {
    // 1. Verify words containing "eq" as substring do NOT trigger audio_eq
    let eq_false_positives = [
        "Can you process this request?",
        "Make an API request immediately",
        "What is the frequency of updates?",
        "High frequency trading algorithm",
        "Radio frequency signal detected",
        "Please follow the sequence carefully",
        "DNA sequence analysis completed",
        "Fibonacci sequence in math",
        "All men are created equal in dignity",
        "First among equals in the council",
        "Two values are equal to each other",
        "Heavy construction equipment needed",
        "This is an adequate explanation",
        "Equilibrium has been reached",
    ];

    for prompt in eq_false_positives {
        let route = route_agent_intent(prompt, None);
        assert_ne!(
            route.primary_intent, "audio_eq",
            "Prompt '{prompt}' falsely routed to audio_eq"
        );
        assert!(
            !is_word_boundary_match(prompt, "eq"),
            "Word boundary check falsely matched 'eq' in '{prompt}'"
        );
    }

    // 2. Verify words containing "tab" as substring do NOT trigger device_settings
    let tab_false_positives = [
        "Show me the data table please",
        "Periodic table of elements",
        "Turn the table around",
        "Please establish the connection",
        "Establish a secure tunnel",
        "A well established principle",
        "Market stability is crucial",
        "Unstable radioactive isotope",
        "Tablecloth on the table",
    ];

    for prompt in tab_false_positives {
        let route = route_agent_intent(prompt, None);
        assert_ne!(
            route.primary_intent, "device_settings",
            "Prompt '{prompt}' falsely routed to device_settings"
        );
        assert!(
            !is_word_boundary_match(prompt, "tab"),
            "Word boundary check falsely matched 'tab' in '{prompt}'"
        );
    }

    // 3. Verify words containing "mix" as substring do NOT trigger web_discovery when not intended
    let mix_false_positives = [
        "Phát bài remix này",
        "Play the remix version please",
        "Premix the ingredients",
        "Unmixed audio track",
        "Dynamic mixer console",
    ];

    for prompt in mix_false_positives {
        assert!(
            !is_word_boundary_match(prompt, "mix"),
            "Word boundary check falsely matched 'mix' in '{prompt}'"
        );
    }

    // "Phát bài remix này" should route to playback
    let route_remix_play = route_agent_intent("Phát bài remix này", None);
    assert_eq!(
        route_remix_play.primary_intent, "playback",
        "'Phát bài remix này' must route to playback"
    );

    // 4. Vietnamese compound disambiguation
    let vn_false_positives = [
        ("Hãy trả lời câu hỏi của tôi", "lyrics", "lời"),
        ("Bạn có câu trả lời chưa?", "lyrics", "lời"),
        ("Tra loi giup minh voi", "lyrics", "lời"),
        ("Bạn hãy nhắc nhở tôi sau 5 phút", "device_settings", "nhớ"),
        ("Nhac nho lich hop ngay mai", "device_settings", "nhớ"),
        ("Tôi vừa nhớ ra việc này hôm qua", "device_settings", "nhớ"),
    ];

    for (prompt, forbidden_intent, needle) in vn_false_positives {
        let route = route_agent_intent(prompt, None);
        assert_ne!(
            route.primary_intent, forbidden_intent,
            "Prompt '{prompt}' falsely routed to {forbidden_intent}"
        );
        assert!(
            !is_word_boundary_match(prompt, needle),
            "Word boundary check falsely matched '{needle}' in '{prompt}'"
        );
    }
}

#[test]
fn test_adversarial_true_positives_standalone_and_punctuation() {
    // 1. Audio EQ true positives
    let eq_true_positives = [
        "chỉnh eq",
        "Chỉnh EQ",
        "bật EQ lên",
        "tăng bass bằng EQ",
        "mở (eq) ngay",
        "cần eq, treble quá cao",
        "chỉnh equalizer",
        "autoeq cho tai nghe sony",
        "tăng treble và bass",
    ];

    for prompt in eq_true_positives {
        let route = route_agent_intent(prompt, None);
        assert_eq!(
            route.primary_intent, "audio_eq",
            "Valid EQ prompt '{prompt}' failed to route to audio_eq (got {})",
            route.primary_intent
        );
    }

    // 2. Device Settings true positives
    let settings_true_positives = [
        "bật tab settings",
        "chuyển sang tab khác",
        "mở cài đặt",
        "mở tab",
        "đổi ngôn ngữ sang tiếng Anh",
        "thu nhỏ mini player",
        "ghi nhớ bài này",
        "chuyển nhạc sang máy khác",
    ];

    for prompt in settings_true_positives {
        let route = route_agent_intent(prompt, None);
        assert_eq!(
            route.primary_intent, "device_settings",
            "Valid settings prompt '{prompt}' failed to route to device_settings (got {})",
            route.primary_intent
        );
    }

    // 3. Web Discovery / Mix true positives
    let mix_true_positives = [
        "mix nhạc",
        "mix nhạc chill",
        "Tạo bản mix mới",
        "discovery bài mới",
        "bảng xếp hạng hôm nay",
    ];

    for prompt in mix_true_positives {
        let route = route_agent_intent(prompt, None);
        assert_eq!(
            route.primary_intent, "web_discovery",
            "Valid mix prompt '{prompt}' failed to route to web_discovery (got {})",
            route.primary_intent
        );
    }

    // 4. Lyrics true positives
    let lyrics_true_positives = [
        "xem lời bài hát",
        "bật lyric",
        "lời bài này là gì",
        "đồng bộ lời",
        "hát karaoke",
    ];

    for prompt in lyrics_true_positives {
        let route = route_agent_intent(prompt, None);
        assert_eq!(
            route.primary_intent, "lyrics",
            "Valid lyrics prompt '{prompt}' failed to route to lyrics (got {})",
            route.primary_intent
        );
    }
}

#[test]
fn test_is_word_boundary_match_adversarial_matrix() {
    // Exact word matches with different punctuation marks
    assert!(is_word_boundary_match("eq", "eq"));
    assert!(is_word_boundary_match("EQ", "eq"));
    assert!(is_word_boundary_match("(eq)", "eq"));
    assert!(is_word_boundary_match("[eq]", "eq"));
    assert!(is_word_boundary_match("{eq}", "eq"));
    assert!(is_word_boundary_match("“eq”", "eq"));
    assert!(is_word_boundary_match("‘eq’", "eq"));
    assert!(is_word_boundary_match("«eq»", "eq"));
    assert!(is_word_boundary_match("eq!", "eq"));
    assert!(is_word_boundary_match("eq?", "eq"));
    assert!(is_word_boundary_match("eq.", "eq"));
    assert!(is_word_boundary_match("eq,", "eq"));
    assert!(is_word_boundary_match("eq: 10 bands", "eq"));
    assert!(is_word_boundary_match("bass/eq/treble", "eq"));
    assert!(is_word_boundary_match("bass-eq-treble", "eq"));
    assert!(is_word_boundary_match("bass_eq_treble", "eq")); // '_' is not alphanumeric in Rust char::is_alphanumeric()!

    // Verify char::is_alphanumeric() behavior with underscore
    assert!(!'_'.is_alphanumeric());

    // Boundary rejections (inside alphanumeric tokens)
    assert!(!is_word_boundary_match("request", "eq"));
    assert!(!is_word_boundary_match("frequency", "eq"));
    assert!(!is_word_boundary_match("sequence", "eq"));
    assert!(!is_word_boundary_match("equal", "eq"));
    assert!(!is_word_boundary_match("table", "tab"));
    assert!(!is_word_boundary_match("establish", "tab"));
    assert!(!is_word_boundary_match("remix", "mix"));
    assert!(!is_word_boundary_match("mix123", "mix"));
    assert!(!is_word_boundary_match("123mix", "mix"));
    assert!(!is_word_boundary_match("123eq456", "eq"));

    // Empty or whitespace needle
    assert!(!is_word_boundary_match("hello world", ""));
    assert!(!is_word_boundary_match("hello world", "   "));

    // Multi-word needle trimming
    assert!(is_word_boundary_match("now play track", "play "));
    assert!(!is_word_boundary_match("player is ready", "play "));
}

#[test]
fn test_routing_performance_under_1ms() {
    let test_prompts = [
        "Can you process this request?",
        "chỉnh eq 10 band",
        "bật tab settings",
        "mix nhạc chill",
        "Phát bài remix này",
        "Hãy trả lời câu hỏi của tôi",
        "xem lời bài hát",
    ];

    let start = Instant::now();
    let iterations = 10_000;
    for i in 0..iterations {
        let p = test_prompts[i % test_prompts.len()];
        let _ = route_agent_intent(p, None);
    }
    let elapsed = start.elapsed();
    let per_op = elapsed.as_secs_f64() * 1000.0 / iterations as f64;

    println!(
        "Stress test 10,000 iterations: total {:?}, per routing: {:.4} ms",
        elapsed, per_op
    );
    assert!(
        per_op < 1.0,
        "System-1 routing latency must be < 1ms, got {:.4}ms",
        per_op
    );
}
