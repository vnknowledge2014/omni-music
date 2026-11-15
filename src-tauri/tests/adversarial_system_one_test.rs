//! Adversarial Empirical Test Suite for System-1 Vietnamese Word Boundary & Intent Routing
//! Milestone 3 (Flaw #7)

use app_lib::system_one::{is_word_boundary_match, route_agent_intent};


#[test]
fn test_lyrics_false_positives_tra_loi() {
    // 1. Empirically test phrases with "trả lời", "câu trả lời", "xin trả lời" — verify they NEVER trigger lyrics.
    let test_cases = [
        "Hãy trả lời câu hỏi của tôi",
        "Tôi cần một câu trả lời chính xác",
        "Xin trả lời giúp tôi câu hỏi này",
        "trả lời",
        "câu trả lời",
        "xin trả lời",
        "Trả lời ngay đi",
        "Đưa ra câu trả lời cho tôi",
        "tra loi cau hoi",
        "xin tra loi toi",
        "TRẢ LỜI NGAY",
        "CÂU TRẢ LỜI LÀ GÌ",
        "XIN TRẢ LỜI",
        "Câu trả lời:",
        "Xin trả lời!",
        "trả lời?",
        "trả lời.",
    ];

    for phrase in test_cases {
        let route = route_agent_intent(phrase, None);
        assert_ne!(
            route.primary_intent, "lyrics",
            "FAILED: Phrase '{}' falsely routed to 'lyrics'! (route: {:?})",
            phrase, route.primary_intent
        );
        assert!(
            !is_word_boundary_match(phrase, "lời"),
            "FAILED: is_word_boundary_match('{}', 'lời') returned true!",
            phrase
        );
    }
}

#[test]
fn test_lyrics_true_positives() {
    // 2. Empirically test phrases with "lời bài hát", "tìm lời", "xem lời" — verify they DO trigger lyrics.
    let test_cases = [
        ("Cho tôi xem lời bài hát này", "lyrics"),
        ("Lời bài hát Em Của Ngày Hôm Qua", "lyrics"),
        ("Tìm lời bài này", "lyrics"),
        ("xem lời", "lyrics"),
        ("tìm lời", "lyrics"),
        ("lời bài hát", "lyrics"),
        ("Hiện lời bài hát", "lyrics"),
        ("Bật lời karaoke", "lyrics"),
        ("LỜI BÀI HÁT NÀY", "lyrics"),
        ("TÌM LỜI BÀI HÁT", "lyrics"),
        ("XEM LỜI", "lyrics"),
        ("Xem lời bài hát này giúp tôi", "lyrics"),
    ];

    for (phrase, expected_intent) in test_cases {
        let route = route_agent_intent(phrase, None);
        assert_eq!(
            route.primary_intent, expected_intent,
            "FAILED: Phrase '{}' expected '{}', but got '{}' (probabilities: {:?})",
            phrase, expected_intent, route.primary_intent, route.probabilities
        );
        assert!(
            is_word_boundary_match(phrase, "lời") || is_word_boundary_match(phrase, "lời bài hát"),
            "FAILED: neither 'lời' nor 'lời bài hát' matched for '{}'",
            phrase
        );
    }
}

#[test]
fn test_memory_nhac_nho_and_nho_ra() {
    // 3a. Empirically test "nhắc nhở" and "nhớ ra" — verify they do NOT route to device_settings (memory)
    let non_memory_cases = [
        "Bạn hãy nhắc nhở tôi sau 5 phút",
        "nhắc nhở",
        "Tôi vừa nhớ ra việc này",
        "nhớ ra",
        "Tôi vừa mới nhớ ra một chuyện",
        "Có cần nhắc nhở gì không",
        "NHẮC NHỞ TÔI",
        "TÔI NHỚ RA RỒI",
        "nhớ ra một bài hát",
    ];

    for phrase in non_memory_cases {
        let route = route_agent_intent(phrase, None);
        assert_ne!(
            route.primary_intent, "device_settings",
            "FAILED: Non-memory phrase '{}' falsely routed to 'device_settings'! (probabilities: {:?})",
            phrase, route.probabilities
        );
        assert!(
            !is_word_boundary_match(phrase, "nhớ"),
            "FAILED: is_word_boundary_match('{}', 'nhớ') returned true!",
            phrase
        );
    }
}

#[test]
fn test_memory_standalone_nho_positive() {
    // 3b. Standalone "nhớ rằng tôi thích jazz" SHOULD route to device_settings (memory)
    let memory_cases = [
        "nhớ rằng tôi thích jazz",
        "Hãy nhớ rằng tôi thích nghe nhạc jazz",
        "nhớ sở thích của tôi nhé",
    ];

    for phrase in memory_cases {
        let route = route_agent_intent(phrase, None);
        assert_eq!(
            route.primary_intent, "device_settings",
            "FAILED: Memory phrase '{}' expected 'device_settings', got '{}'",
            phrase, route.primary_intent
        );
        assert!(
            is_word_boundary_match(phrase, "nhớ"),
            "FAILED: is_word_boundary_match('{}', 'nhớ') returned false for valid memory phrase",
            phrase
        );
    }
}

#[test]
fn test_adversarial_goi_nho_empirical_behavior() {
    // 1. Empirically verify Bug #1 resolution ("gợi nhớ"):
    // - "Bài hát này gợi nhớ kỷ niệm xưa"
    // - "Nhạc này gợi nhớ về tuổi thơ"
    // - "goi nho" without diacritics
    // Verify none of these route to device_settings or trigger positive match for "nhớ".
    let cases = [
        "Bài hát này gợi nhớ kỷ niệm xưa",
        "Nhạc này gợi nhớ về tuổi thơ",
        "goi nho",
        "gợi nhớ",
        "goi nhớ",
        "gợi nho",
        "Bài hát này gợi nhớ",
        "Nhạc này goi nho kỷ niệm",
    ];

    for phrase in cases {
        let matches_nho = is_word_boundary_match(phrase, "nhớ");
        let route = route_agent_intent(phrase, None);

        println!(
            "TEST BUG1: phrase='{}' -> is_word_boundary_match('nhớ')={}, primary_intent='{}'",
            phrase, matches_nho, route.primary_intent
        );

        assert!(
            !matches_nho,
            "FAILED: is_word_boundary_match('{}', 'nhớ') returned true!",
            phrase
        );
        assert_ne!(
            route.primary_intent, "device_settings",
            "FAILED: Phrase '{}' falsely routed to 'device_settings'! (route: {:?})",
            phrase, route.primary_intent
        );
    }
}

#[test]
fn test_adversarial_multi_clause_collateral_damage_empirical_behavior() {
    // 2. Empirically verify Bug #2 resolution (multi-clause suppression):
    // - "Trả lời giúp tôi xem lời của bài này" -> MUST route to lyrics
    // - "Xin trả lời câu này và cho tôi xem lời bài hát" -> MUST route to lyrics
    // - "Nhắc nhở xong thì nhớ rằng tôi thích jazz" -> MUST route to device_settings (for the second valid "nhớ")

    let phrase1 = "Trả lời giúp tôi xem lời của bài này";
    let matches_loi1 = is_word_boundary_match(phrase1, "lời");
    let route1 = route_agent_intent(phrase1, None);
    println!("TEST BUG2: phrase='{}' -> matches_loi={}, primary_intent='{}'", phrase1, matches_loi1, route1.primary_intent);
    assert!(matches_loi1, "FAILED: 'lời' was suppressed in '{}'", phrase1);
    assert_eq!(route1.primary_intent, "lyrics", "FAILED: '{}' did not route to lyrics", phrase1);

    let phrase2 = "Xin trả lời câu này và cho tôi xem lời bài hát";
    let matches_loi2 = is_word_boundary_match(phrase2, "lời");
    let route2 = route_agent_intent(phrase2, None);
    println!("TEST BUG2: phrase='{}' -> matches_loi={}, primary_intent='{}'", phrase2, matches_loi2, route2.primary_intent);
    assert!(matches_loi2, "FAILED: 'lời' was suppressed in '{}'", phrase2);
    assert_eq!(route2.primary_intent, "lyrics", "FAILED: '{}' did not route to lyrics", phrase2);

    let phrase3 = "Nhắc nhở xong thì nhớ rằng tôi thích jazz";
    let matches_nho3 = is_word_boundary_match(phrase3, "nhớ");
    let route3 = route_agent_intent(phrase3, None);
    println!("TEST BUG2: phrase='{}' -> matches_nho={}, primary_intent='{}'", phrase3, matches_nho3, route3.primary_intent);
    assert!(matches_nho3, "FAILED: 'nhớ' was suppressed in '{}'", phrase3);
    assert_eq!(route3.primary_intent, "device_settings", "FAILED: '{}' did not route to device_settings", phrase3);
}

#[test]
fn test_false_positive_controls_empirical() {
    // 3. Test false positive controls:
    // - "Hãy trả lời câu hỏi của tôi" -> MUST NOT route to lyrics
    // - "Bạn hãy nhắc nhở tôi sau 5 phút" -> MUST NOT route to device_settings

    let phrase_loi = "Hãy trả lời câu hỏi của tôi";
    let matches_loi = is_word_boundary_match(phrase_loi, "lời");
    let route_loi = route_agent_intent(phrase_loi, None);
    println!("TEST FP: phrase='{}' -> matches_loi={}, primary_intent='{}'", phrase_loi, matches_loi, route_loi.primary_intent);
    assert!(!matches_loi, "FAILED: 'lời' falsely matched in '{}'", phrase_loi);
    assert_ne!(route_loi.primary_intent, "lyrics", "FAILED: '{}' falsely routed to lyrics", phrase_loi);

    let phrase_nho = "Bạn hãy nhắc nhở tôi sau 5 phút";
    let matches_nho = is_word_boundary_match(phrase_nho, "nhớ");
    let route_nho = route_agent_intent(phrase_nho, None);
    println!("TEST FP: phrase='{}' -> matches_nho={}, primary_intent='{}'", phrase_nho, matches_nho, route_nho.primary_intent);
    assert!(!matches_nho, "FAILED: 'nhớ' falsely matched in '{}'", phrase_nho);
    assert_ne!(route_nho.primary_intent, "device_settings", "FAILED: '{}' falsely routed to device_settings", phrase_nho);
}

