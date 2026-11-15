//! Adversarial empirical challenge test suite for Milestone 3 (challenger_m3_4).
//! Focus: Punctuation edge cases, uppercase Vietnamese diacritics, English keyword boundaries,
//! multi-clause isolation, and latency benchmarks (< 1.0ms).

use app_lib::system_one::{is_word_boundary_match, route_agent_intent};
use std::time::Instant;

#[test]
fn test_adversarial_punctuation_and_casing_edge_cases() {
    // 1. Punctuation edge case: "Trả lời: tìm lời của bài hát này!"
    let prompt_tra_loi_tim_loi = "Trả lời: tìm lời của bài hát này!";
    assert!(
        is_word_boundary_match(prompt_tra_loi_tim_loi, "lời"),
        "The second 'lời' in 'Trả lời: tìm lời của bài hát này!' must match"
    );
    let route1 = route_agent_intent(prompt_tra_loi_tim_loi, None);
    println!(
        "PUNCTUATION 1: '{}' -> primary_intent='{}', conf={}",
        prompt_tra_loi_tim_loi, route1.primary_intent, route1.confidence
    );
    assert_eq!(
        route1.primary_intent, "lyrics",
        "'Trả lời: tìm lời của bài hát này!' must route to lyrics"
    );

    // Negative check: "Trả lời: câu trả lời là gì?" (contains 'lời' only as part of 'trả lời')
    let prompt_only_tra_loi = "Trả lời: câu trả lời là gì?";
    assert!(
        !is_word_boundary_match(prompt_only_tra_loi, "lời"),
        "'Trả lời: câu trả lời là gì?' must not match 'lời'"
    );
    let route_only_tra_loi = route_agent_intent(prompt_only_tra_loi, None);
    assert_ne!(
        route_only_tra_loi.primary_intent, "lyrics",
        "'Trả lời: câu trả lời là gì?' must not route to lyrics"
    );

    // 2. Bracket punctuation edge case: "(lời) bài hát là gì?"
    let bracket_cases = [
        "(lời) bài hát là gì?",
        "[lời] bài hát là gì?",
        "{lời} bài hát là gì?",
        "«lời» bài hát là gì?",
        "“lời” bài hát là gì?",
        "\"lời\" bài hát là gì?",
        "'lời' bài hát là gì?",
    ];
    for p in bracket_cases {
        assert!(
            is_word_boundary_match(p, "lời"),
            "Punctuation bracket '{}' failed to match 'lời'",
            p
        );
        let route = route_agent_intent(p, None);
        println!(
            "BRACKET: '{}' -> primary_intent='{}'",
            p, route.primary_intent
        );
        assert_eq!(
            route.primary_intent, "lyrics",
            "Bracket case '{}' must route to lyrics",
            p
        );
    }

    // 3. Uppercase Vietnamese diacritics: "GỢI NHỚ kỷ niệm"
    let goi_nho_cases = [
        "GỢI NHỚ kỷ niệm",
        "GỢI NHỚ KỶ NIỆM XƯA",
        "Gợi Nhớ Kỷ Niệm",
        "gợi nhớ kỷ niệm",
        "GOI NHO KY NIEM",
        "goi nho ky niem",
        "Bài ca này GỢI NHỚ về một thời",
        "Gợi nhớ: những kỷ niệm đẹp",
    ];
    for p in goi_nho_cases {
        assert!(
            !is_word_boundary_match(p, "nhớ"),
            "Uppercase/diacritic case '{}' must NOT match 'nhớ'",
            p
        );
        let route = route_agent_intent(p, None);
        println!(
            "GOI NHO: '{}' -> primary_intent='{}'",
            p, route.primary_intent
        );
        assert_ne!(
            route.primary_intent, "device_settings",
            "'{}' must NOT route to device_settings",
            p
        );
    }
}

#[test]
fn test_adversarial_english_keyword_boundaries() {
    // 1. "Can you process this request?" (no eq)
    let req_cases = [
        "Can you process this request?",
        "CAN YOU PROCESS THIS REQUEST?",
        "Process this request now!",
        "Handling client requests...",
    ];
    for p in req_cases {
        assert!(
            !is_word_boundary_match(p, "eq"),
            "'{}' must not match 'eq'",
            p
        );
        let route = route_agent_intent(p, None);
        assert_ne!(
            route.primary_intent, "audio_eq",
            "'{}' must not route to audio_eq",
            p
        );
    }

    // 2. "What is the frequency of updates?" (no eq)
    let freq_cases = [
        "What is the frequency of updates?",
        "WHAT IS THE FREQUENCY OF UPDATES?",
        "High-frequency radio waves",
        "audio frequency spectrum",
    ];
    for p in freq_cases {
        assert!(
            !is_word_boundary_match(p, "eq"),
            "'{}' must not match 'eq'",
            p
        );
        let route = route_agent_intent(p, None);
        assert_ne!(
            route.primary_intent, "audio_eq",
            "'{}' must not route to audio_eq",
            p
        );
    }

    // 3. "Show me the data table" (no tab)
    let table_cases = [
        "Show me the data table",
        "SHOW ME THE DATA TABLE",
        "Database table schema",
        "Tablecloth on the table",
    ];
    for p in table_cases {
        assert!(
            !is_word_boundary_match(p, "tab"),
            "'{}' must not match 'tab'",
            p
        );
        let route = route_agent_intent(p, None);
        assert_ne!(
            route.primary_intent, "device_settings",
            "'{}' must not route to device_settings",
            p
        );
    }

    // 4. "Please establish the connection" (no tab)
    let est_cases = [
        "Please establish the connection",
        "PLEASE ESTABLISH THE CONNECTION",
        "Establishing network route",
        "Well-established facts",
    ];
    for p in est_cases {
        assert!(
            !is_word_boundary_match(p, "tab"),
            "'{}' must not match 'tab'",
            p
        );
        let route = route_agent_intent(p, None);
        assert_ne!(
            route.primary_intent, "device_settings",
            "'{}' must not route to device_settings",
            p
        );
    }

    // 5. "Phát bài remix này" (no mix, must route to playback)
    let remix_cases = [
        "Phát bài remix này",
        "PHÁT BÀI REMIX NÀY",
        "phát bài remix này",
        "Play the remix track",
        "premix audio buffer",
    ];
    for p in remix_cases {
        assert!(
            !is_word_boundary_match(p, "mix"),
            "'{}' must not match 'mix'",
            p
        );
        let route = route_agent_intent(p, None);
        assert_ne!(
            route.primary_intent, "web_discovery",
            "'{}' must not route to web_discovery",
            p
        );
    }
    // Specific playback routing check
    let route_remix = route_agent_intent("Phát bài remix này", None);
    assert_eq!(
        route_remix.primary_intent, "playback",
        "'Phát bài remix này' must route to playback"
    );
}

#[test]
fn test_system_one_classification_latency_benchmark() {
    let corpus = [
        "Trả lời: tìm lời của bài hát này!",
        "(lời) bài hát là gì?",
        "GỢI NHỚ kỷ niệm",
        "Can you process this request?",
        "What is the frequency of updates?",
        "Show me the data table",
        "Please establish the connection",
        "Phát bài remix này",
        "Chỉnh EQ tăng bass lên",
        "Mở tab cài đặt",
        "Tìm bài hát Sơn Tùng M-TP",
        "Thêm vào playlist yêu thích",
        "Hát karaoke có lời đồng bộ",
        "Bật nhạc chill thư giãn",
        "Tạm dừng bài hát",
    ];

    let iterations = 20_000;
    let start = Instant::now();

    for i in 0..iterations {
        let prompt = corpus[i % corpus.len()];
        let _ = route_agent_intent(prompt, None);
    }

    let elapsed = start.elapsed();
    let per_op_ms = elapsed.as_secs_f64() * 1000.0 / iterations as f64;

    println!(
        "\n======================================================\n\
         SYSTEM-1 LATENCY BENCHMARK RESULTS:\n\
         Total iterations: {}\n\
         Total time: {:?}\n\
         Average latency per classification: {:.4} ms (budget: < 1.0 ms)\n\
         ======================================================\n",
        iterations, elapsed, per_op_ms
    );

    assert!(
        per_op_ms < 1.0,
        "Classification latency exceeded 1.0ms limit: {:.4}ms",
        per_op_ms
    );
    assert!(
        per_op_ms < 0.5,
        "Target performance is sub-0.5ms, got {:.4}ms",
        per_op_ms
    );
}
