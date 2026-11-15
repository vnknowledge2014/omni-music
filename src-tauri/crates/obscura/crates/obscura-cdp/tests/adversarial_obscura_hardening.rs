//! Comprehensive adversarial stress-test suite for Obscura hardening (G8, G9, G10, G11).
//! Tests boundary conditions, bypass attempts, stack safety, lifetime semantics, and fail-closed protections.

use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;
use url::Url;

use obscura_browser::{BrowserContext, Page};
use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use obscura_net::client::{is_forbidden_ip, validate_url};
use serde_json::json;

fn parse_ip(s: &str) -> IpAddr {
    IpAddr::from_str(s).unwrap_or_else(|_| panic!("failed to parse IP: {}", s))
}

// =========================================================================
// G8: ADVERSARIAL FILE ACCESS TESTS
// =========================================================================

#[test]
fn test_adversarial_g8_validate_url_file_blocking() {
    let file_urls = [
        "file:///etc/passwd",
        "file:///etc/shadow",
        "file://localhost/etc/hosts",
        "file://127.0.0.1/etc/passwd",
        "file:///C:/Windows/System32/drivers/etc/hosts",
        "file:///Users/mike/.ssh/id_rsa",
        "file:///nonexistent/path/for/testing",
    ];

    for raw in file_urls {
        let u = Url::parse(raw).expect("valid file URL");
        // Must fail closed when allow_file_access = false
        let res = validate_url(&u, false, false);
        assert!(res.is_err(), "URL {} should be rejected when allow_file_access=false", raw);
        if let Err(e) = res {
            assert!(e.to_string().contains("file:// URLs is disabled"), "Error: {}", e);
        }

        // Must succeed when allow_file_access = true
        assert!(validate_url(&u, false, true).is_ok(), "URL {} should be allowed when allow_file_access=true", raw);
    }
}

#[tokio::test]
async fn test_adversarial_g8_page_navigate_file_blocked() {
    let ctx = Arc::new(BrowserContext::new("g8_test".to_string()));
    assert!(!ctx.allow_file_access, "allow_file_access must default to false");

    let mut page = Page::new("g8_page".to_string(), ctx);
    let nav_result = page.navigate("file:///etc/passwd").await;
    assert!(nav_result.is_err(), "navigate file:// must fail when allow_file_access is false");
    let err_msg = nav_result.err().unwrap().to_string();
    assert!(
        err_msg.contains("Page.navigate to file:// is disabled"),
        "Unexpected error message: {}",
        err_msg
    );
}

#[tokio::test]
async fn test_adversarial_g8_cdp_set_file_input_files_blocked() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "test-session-1".to_string();
    ctx.sessions.insert(session_id.clone(), page_id);

    // Verify default context has allow_file_access = false
    assert!(!ctx.default_context.allow_file_access);

    let req = CdpRequest {
        id: 1,
        method: "DOM.setFileInputFiles".to_string(),
        params: json!({
            "files": ["/etc/passwd", "/etc/hosts"]
        }),
        session_id: Some(session_id),
    };

    let resp = dispatch(&req, &mut ctx).await;
    assert!(resp.error.is_some(), "setFileInputFiles must be rejected when allow_file_access=false");
    let err = resp.error.unwrap().message;
    assert!(
        err.contains("allow_file_access is false"),
        "Unexpected error message: {}",
        err
    );
}

#[tokio::test]
async fn test_adversarial_g8_cdp_page_navigate_file_blocked() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "test-session-nav".to_string();
    ctx.sessions.insert(session_id.clone(), page_id);

    let evil_file_urls = [
        "file:///etc/passwd",
        "FILE:///etc/passwd",
        "File:///etc/shadow",
        "fIlE:///etc/hosts",
        "   file:///etc/passwd",
    ];

    for (idx, raw_url) in evil_file_urls.iter().enumerate() {
        let req = CdpRequest {
            id: (idx + 10) as u64,
            method: "Page.navigate".to_string(),
            params: json!({ "url": raw_url }),
            session_id: Some(session_id.clone()),
        };

        let resp = dispatch(&req, &mut ctx).await;
        assert!(resp.error.is_some(), "Page.navigate to {} must fail when allow_file_access=false", raw_url);
        let err = resp.error.unwrap().message;
        assert!(
            err.contains("file:// is disabled"),
            "Unexpected error message for {}: {}",
            raw_url,
            err
        );
    }
}

// =========================================================================
// G9: ADVERSARIAL SSRF & IP RESTRICTION TESTS
// =========================================================================

#[test]
fn test_adversarial_g9_forbidden_ip_matrix() {
    // 1. Loopback addresses (127.0.0.0/8 block)
    let loopbacks = [
        "127.0.0.1",
        "127.0.0.2",
        "127.1.2.3",
        "127.100.200.254",
        "127.255.255.254",
    ];
    for s in loopbacks {
        assert!(is_forbidden_ip(parse_ip(s)), "Loopback {s} must be forbidden");
    }

    // 2. Unspecified (routes to localhost)
    assert!(is_forbidden_ip(parse_ip("0.0.0.0")), "0.0.0.0 must be forbidden");
    assert!(is_forbidden_ip(parse_ip("::")), ":: must be forbidden");

    // 3. RFC 1918 Private networks (Class A, B, C)
    let private_ips = [
        // Class A: 10.0.0.0/8
        "10.0.0.1", "10.0.0.254", "10.128.0.1", "10.255.255.254",
        // Class B: 172.16.0.0/12
        "172.16.0.1", "172.20.10.5", "172.31.255.254",
        // Class C: 192.168.0.0/16
        "192.168.0.1", "192.168.1.1", "192.168.100.254", "192.168.255.254",
    ];
    for s in private_ips {
        assert!(is_forbidden_ip(parse_ip(s)), "Private IP {s} must be forbidden");
    }

    // 4. Link-local (Cloud metadata & Zeroconf: 169.254.0.0/16)
    let link_locals = [
        "169.254.169.254", // AWS/GCP/Azure metadata
        "169.254.1.1",
        "169.254.254.254",
    ];
    for s in link_locals {
        assert!(is_forbidden_ip(parse_ip(s)), "Link-local {s} must be forbidden");
    }

    // 5. Broadcast & Documentation addresses
    let special_ips = [
        "255.255.255.255", // Broadcast
        "192.0.2.1",       // TEST-NET-1
        "198.51.100.1",    // TEST-NET-2
        "203.0.113.1",     // TEST-NET-3
    ];
    for s in special_ips {
        assert!(is_forbidden_ip(parse_ip(s)), "Special IP {s} must be forbidden");
    }

    // 6. IPv6 Loopback, ULA, and Link-local
    let ipv6_denied = [
        "::1",                          // loopback
        "fc00::1",                      // ULA
        "fc00:1234::1",                 // ULA
        "fd00::1",                      // ULA
        "fd12:3456:789a::1",            // ULA
        "fe80::1",                      // Link-local
        "fe80::1234:5678:9abc:def0",    // Link-local
    ];
    for s in ipv6_denied {
        assert!(is_forbidden_ip(parse_ip(s)), "IPv6 {s} must be forbidden");
    }

    // 7. IPv4-mapped IPv6 addresses (bypass attempts)
    let ipv4_mapped_denied = [
        "::ffff:127.0.0.1",
        "::ffff:127.1.2.3",
        "::ffff:0.0.0.0",
        "::ffff:10.0.0.1",
        "::ffff:172.16.0.1",
        "::ffff:192.168.1.1",
        "::ffff:169.254.169.254",
    ];
    for s in ipv4_mapped_denied {
        assert!(is_forbidden_ip(parse_ip(s)), "IPv4-mapped {s} must be forbidden");
    }

    // 8. Public routable IPs must be allowed
    let public_ips = [
        "1.1.1.1",
        "8.8.8.8",
        "93.184.216.34",
        "104.244.42.1",
        "2606:4700:4700::1111",
        "2001:4860:4860::8888",
    ];
    for s in public_ips {
        assert!(!is_forbidden_ip(parse_ip(s)), "Public IP {s} must be permitted");
    }
}

#[test]
fn test_adversarial_g9_validate_url_ssrf_domains() {
    let ssrf_urls = [
        "http://localhost/",
        "http://localhost:8080/",
        "https://localhost:443/",
        "http://LOCALHOST/",
        "http://sub.localhost/",
        "http://foo.bar.localhost/",
        "http://127.0.0.1/",
        "http://127.0.0.1:3000/",
        "http://[::1]/",
        "http://[::1]:8080/",
        "http://[::ffff:127.0.0.1]/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:169.254.169.254]/",
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
        "http://0.0.0.0/",
        "http://0.0.0.0:8000/",
    ];

    for raw in ssrf_urls {
        let u = Url::parse(raw).expect("valid URL");
        assert!(
            validate_url(&u, false, false).is_err(),
            "SSRF URL {} must be blocked",
            raw
        );
    }

    // Allowed public sites
    let valid_urls = [
        "http://example.com/",
        "https://example.com/api/test",
        "https://www.google.com/search?q=rust",
    ];
    for raw in valid_urls {
        let u = Url::parse(raw).expect("valid URL");
        assert!(
            validate_url(&u, false, false).is_ok(),
            "Public URL {} should be accepted",
            raw
        );
    }
}

// =========================================================================
// G10: ADVERSARIAL JS STRING ESCAPING & CODE INJECTION
// =========================================================================

#[test]
fn test_adversarial_g10_serde_json_escaping_resilience() {
    // Test that malicious strings formatted with serde_json::to_string cannot escape JS string context
    let attack_payloads = [
        r#"test'); (function(){ globalThis.__hacked = true; })(); ('"#,
        r#"foo"; alert(1); ""#,
        r#"hello\nworld"#,
        "newline\nand\r\ncarriage",
        "unicode\u{2028}line\u{2029}separator",
        "null\0byte\0injection",
        r#"\" onclick=\"alert(1)\""#,
        r#"'; process.exit(1); '"#,
        r#"'); document.body.innerHTML = 'pwned'; (('"#,
    ];

    for payload in attack_payloads {
        let escaped = serde_json::to_string(payload).expect("serde_json serialization succeeds");

        // The serialized string MUST start and end with double quotes
        assert!(escaped.starts_with('"') && escaped.ends_with('"'), "Escaped must be quoted: {}", escaped);

        // Raw newlines must be escaped as \n or \r
        assert!(!escaped.contains('\n') && !escaped.contains('\r'), "Raw newlines must not appear in escaped JSON");

        // Null byte must be escaped
        assert!(!escaped.contains('\0'), "Raw null byte must not appear in escaped JSON");

        // When deserialized, it must round-trip exactly to the original payload
        let unescaped: String = serde_json::from_str(&escaped).expect("must deserialize cleanly");
        assert_eq!(unescaped, payload, "Roundtrip integrity preserved");
    }
}

#[tokio::test]
async fn test_adversarial_g10_runtime_remove_binding_escaping() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "test-session-binding".to_string();
    ctx.sessions.insert(session_id.clone(), page_id);

    // Injection attempt in binding name:
    let injection_names = [
        r#"test']; (function(){ globalThis.__evil_binding = true; })(); ['"#,
        r#"foo"; document.title = "hacked"; ""#,
        r#"evil\nname"#,
    ];

    for name in injection_names {
        let req = CdpRequest {
            id: 200,
            method: "Runtime.removeBinding".to_string(),
            params: json!({ "name": name }),
            session_id: Some(session_id.clone()),
        };

        let resp = dispatch(&req, &mut ctx).await;
        assert!(resp.error.is_none(), "removeBinding must not error on weird strings");

        // Verify injected JS was never executed in runtime
        let eval_req = CdpRequest {
            id: 201,
            method: "Runtime.evaluate".to_string(),
            params: json!({ "expression": "globalThis.__evil_binding" }),
            session_id: Some(session_id.clone()),
        };
        let eval_resp = dispatch(&eval_req, &mut ctx).await;
        if let Some(val) = eval_resp.result {
            let res_type = val.get("result").and_then(|r| r.get("type")).and_then(|t| t.as_str());
            let res_val = val.get("result").and_then(|r| r.get("value"));
            assert!(
                res_type == Some("undefined") || res_val.is_none() || res_val == Some(&serde_json::Value::Null),
                "Binding name injection must NOT execute! Got: {:?}",
                val
            );
        }
    }
}

// =========================================================================
// G11: STACK SAFETY, PRE-1970 COOKIES, CDP FRAMING & BOOTSTRAP JS
// =========================================================================

#[test]
fn test_adversarial_g11_extract_text_extreme_dom_depth() {
    // Stress test iterative text extraction with 1,000 levels of nested elements
    let depth = 1000;
    let mut html = String::with_capacity(depth * 30 + 100);
    html.push_str("<!DOCTYPE html><html><body>");
    for i in 0..depth {
        if i % 2 == 0 {
            html.push_str("<div>");
        } else {
            html.push_str("<span>");
        }
    }
    html.push_str("Adversarial Deep Nesting Target");
    for i in (0..depth).rev() {
        if i % 2 == 0 {
            html.push_str("</div>");
        } else {
            html.push_str("</span>");
        }
    }
    html.push_str("</body></html>");

    let dom = obscura_dom::parse_html(&html);
    assert!(dom.len() >= depth, "DOM tree must contain >= 1000 nodes");
    let root = dom.document();
    let text = dom.text_content(root);
    assert!(text.contains("Adversarial Deep Nesting Target"), "Must contain deeply nested text");
}

#[test]
fn test_adversarial_g11_cookie_pre_1970_date_underflow_resilience() {
    // In obscura-net/src/cookies.rs, parse_http_date previously panicked with integer underflow on year < 1970.
    // Test that setting cookies with pre-1970 Expires headers does not panic and expires them safely.
    use obscura_net::CookieJar;

    let jar = CookieJar::new();
    let url = Url::parse("https://example.com/test").unwrap();

    let pre_1970_cookies = [
        "sess=abc; Expires=Sun, 06 Nov 1969 08:49:37 GMT",
        "sess=def; Expires=Mon, 01 Jan 1900 00:00:00 GMT",
        "sess=ghi; Expires=Fri, 01 Jan 1600 00:00:00 GMT",
        "sess=jkl; Expires=Mon, 01 Jan 0 00:00:00 GMT",
    ];

    for cookie_header in pre_1970_cookies {
        // Must NOT panic on pre-1970!
        jar.set_cookie(cookie_header, &url);
    }

    // Because all above cookies expired before 1970, none should be returned in get_cookie_header
    let header = jar.get_cookie_header(&url);
    assert!(header.is_empty(), "Pre-1970 cookies must be expired immediately, got: {}", header);

    // Modern valid cookie must persist
    jar.set_cookie("valid_sess=active123; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/", &url);
    let header = jar.get_cookie_header(&url);
    assert!(header.contains("valid_sess=active123"), "Valid future cookie must persist: {}", header);
}

#[test]
fn test_adversarial_g11_cdp_framing_json_payload_spoofing() {
    // Ensure that payloads containing "Browser.close" inside arguments do NOT trigger Browser.close shutdown.
    let spoof_request_json = r#"{
        "id": 99,
        "method": "Runtime.evaluate",
        "params": {
            "expression": "console.log('Browser.close should not trigger exit')",
            "userGesture": true
        }
    }"#;

    let parsed: Result<CdpRequest, _> = serde_json::from_str(spoof_request_json);
    assert!(parsed.is_ok(), "Valid CDP request must parse");
    let req = parsed.unwrap();
    assert_ne!(req.method, "Browser.close", "Method must be Runtime.evaluate, not Browser.close");
    assert_eq!(req.id, 99);

    // True Browser.close
    let close_request_json = r#"{"id": 100, "method": "Browser.close", "params": {}}"#;
    let parsed_close: CdpRequest = serde_json::from_str(close_request_json).unwrap();
    assert_eq!(parsed_close.method, "Browser.close");
}

#[tokio::test]
async fn test_adversarial_g11_window_bounds_conformance() {
    let mut ctx = CdpContext::new();

    let req = CdpRequest {
        id: 300,
        method: "Browser.getWindowBounds".to_string(),
        params: json!({}),
        session_id: None,
    };

    let resp = dispatch(&req, &mut ctx).await;
    assert!(resp.error.is_none(), "Browser.getWindowBounds must succeed");
    let val = resp.result.expect("must return result");
    let bounds = val.get("bounds").expect("must contain 'bounds'");
    assert_eq!(bounds.get("left").and_then(|v| v.as_i64()), Some(0));
    assert_eq!(bounds.get("top").and_then(|v| v.as_i64()), Some(0));
    assert_eq!(bounds.get("width").and_then(|v| v.as_i64()), Some(1280));
    assert_eq!(bounds.get("height").and_then(|v| v.as_i64()), Some(720));
    assert_eq!(bounds.get("windowState").and_then(|v| v.as_str()), Some("normal"));
}
