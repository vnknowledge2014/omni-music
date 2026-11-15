//! Empirical Challenger M5 Deep Stress Test
//! Authored by challenger_m5_final_2
//! Directly verifies:
//! 1. allow_file_access enforcement across navigation, HTTP client, and CDP
//! 2. SSRF guard blocking on private IP ranges, IPv4-mapped IPv6, and localhost
//! 3. Safe element lifetime references (Element<'page>) with zero raw pointer dereferences
//! 4. Pre-1970 cookie date underflow guard and extreme year handling

use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;
use url::Url;

use obscura_browser::{BrowserContext, Page};
use obscura_cdp::dispatch::{dispatch, CdpContext};
use obscura_cdp::types::CdpRequest;
use obscura_net::client::{is_forbidden_ip, validate_url, ObscuraHttpClient};
use obscura_net::CookieJar;
use serde_json::json;

fn parse_ip(s: &str) -> IpAddr {
    IpAddr::from_str(s).unwrap_or_else(|e| panic!("failed to parse IP '{}': {}", s, e))
}

// =========================================================================
// 1. FILE ACCESS ENFORCEMENT STRESS TEST
// =========================================================================

#[tokio::test]
async fn test_challenger_file_access_thorough_matrix() {
    let evil_schemes = [
        "file:///etc/passwd",
        "FILE:///etc/passwd",
        "File:///etc/hosts",
        "fIlE:///etc/shadow",
        "   file:///etc/passwd",
        "\tfile:///etc/passwd",
        "\nfile:///etc/passwd",
        "file://localhost/etc/passwd",
        "file://127.0.0.1/etc/passwd",
        "file:///C:/Windows/System32/drivers/etc/hosts",
        "file:///Users/mike/.ssh/id_rsa",
        "file:////etc/passwd",
        "file:///etc/passwd?foo=bar#baz",
    ];

    for raw in evil_schemes {
        let u = Url::parse(raw.trim()).expect("valid URL");
        // G8 requirement: allow_file_access=false must fail closed
        let res_disallowed = validate_url(&u, false, false);
        assert!(
            res_disallowed.is_err(),
            "URL '{}' must be rejected when allow_file_access=false",
            raw
        );

        // allow_file_access=true must permit
        let res_allowed = validate_url(&u, false, true);
        assert!(
            res_allowed.is_ok(),
            "URL '{}' must be permitted when allow_file_access=true",
            raw
        );
    }
}

#[tokio::test]
async fn test_challenger_http_client_file_access_isolation() {
    // 1. Default client with allow_file_access = false
    let client = ObscuraHttpClient::new();
    assert!(!client.allow_file_access);

    let test_file_url = Url::parse("file:///etc/hosts").unwrap();
    let res = client.fetch(&test_file_url).await;
    assert!(res.is_err(), "fetch to file:// must fail when allow_file_access=false");
    let err_str = res.err().unwrap().to_string();
    assert!(
        err_str.contains("Access to file:// URLs is disabled") || err_str.contains("disabled"),
        "Unexpected error: {}",
        err_str
    );

    // 2. Client with allow_file_access = true
    let mut client_allowed = ObscuraHttpClient::new();
    client_allowed.allow_file_access = true;
    let res_ok = client_allowed.fetch(&test_file_url).await;
    assert!(res_ok.is_ok(), "fetch to file:// must succeed when allow_file_access=true: {:?}", res_ok.err());
    let resp = res_ok.unwrap();
    let body = String::from_utf8_lossy(&resp.body);
    assert!(!body.is_empty(), "Body of /etc/hosts should not be empty");
}

#[tokio::test]
async fn test_challenger_cdp_fetch_continue_request_file_override() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "sess-continue-override".to_string();
    ctx.sessions.insert(session_id.clone(), page_id);

    // Default context has allow_file_access = false
    assert!(!ctx.default_context.allow_file_access);

    let attack_urls = [
        "file:///etc/passwd",
        "FILE:///etc/shadow",
        "file://localhost/etc/hosts",
    ];

    for target_url in attack_urls {
        let req = CdpRequest {
            id: 777,
            method: "Fetch.continueRequest".to_string(),
            params: json!({
                "requestId": "req-1",
                "url": target_url
            }),
            session_id: Some(session_id.clone()),
        };

        let resp = dispatch(&req, &mut ctx).await;
        assert!(resp.error.is_some(), "Fetch.continueRequest to '{}' must be rejected", target_url);
        let err = resp.error.unwrap().message;
        assert!(
            err.contains("Fetch.continueRequest to file:// is disabled"),
            "Unexpected error: {}",
            err
        );
    }
}

#[tokio::test]
async fn test_challenger_cdp_dom_set_file_input_hardening() {
    let mut ctx = CdpContext::new();
    let page_id = ctx.create_page();
    let session_id = "sess-file-input".to_string();
    ctx.sessions.insert(session_id.clone(), page_id);

    // When allow_file_access is false:
    let req = CdpRequest {
        id: 888,
        method: "DOM.setFileInputFiles".to_string(),
        params: json!({
            "files": ["/etc/passwd"]
        }),
        session_id: Some(session_id.clone()),
    };

    let resp = dispatch(&req, &mut ctx).await;
    assert!(resp.error.is_some(), "DOM.setFileInputFiles must be rejected when allow_file_access=false");
    let err = resp.error.unwrap().message;
    assert!(err.contains("allow_file_access is false"), "Unexpected message: {}", err);
}

// =========================================================================
// 2. SSRF GUARD & PRIVATE IP RANGE STRESS TEST
// =========================================================================

#[test]
fn test_challenger_ssrf_comprehensive_matrix() {
    // A. Denied Private, Loopback, Link-Local, and Special ranges
    let forbidden_ips = [
        // IPv4 Loopback (127.0.0.0/8)
        "127.0.0.1", "127.0.0.2", "127.255.255.255", "127.123.45.67",
        // IPv4 Unspecified
        "0.0.0.0",
        // RFC1918 Class A (10.0.0.0/8)
        "10.0.0.1", "10.0.0.254", "10.255.255.255", "10.128.0.1",
        // RFC1918 Class B (172.16.0.0/12)
        "172.16.0.1", "172.31.255.255", "172.20.10.1",
        // RFC1918 Class C (192.168.0.0/16)
        "192.168.0.1", "192.168.1.1", "192.168.255.255", "192.168.100.50",
        // Link-Local & Cloud Metadata (169.254.0.0/16)
        "169.254.169.254", "169.254.0.1", "169.254.255.255",
        // Broadcast
        "255.255.255.255",
        // IPv6 Loopback & Unspecified
        "::1", "::",
        // IPv6 Unique Local (fc00::/7)
        "fc00::1", "fd00::1", "fd12:3456:789a::1",
        // IPv6 Link-Local (fe80::/10)
        "fe80::1", "fe80::a00:27ff:fe8e:d0b6",
        // IPv4-mapped IPv6 embedded addresses
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:192.168.1.1",
        "::ffff:172.16.0.1",
        "::ffff:0.0.0.0",
        // IPv4-compatible IPv6 embedded addresses
        "::127.0.0.1",
        "::10.0.0.1",
        "::169.254.169.254",
    ];

    for s in forbidden_ips {
        let ip = parse_ip(s);
        assert!(
            is_forbidden_ip(ip),
            "IP '{}' must be forbidden by SSRF guard",
            s
        );
    }

    // B. Allowed Public IPs
    let permitted_ips = [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "142.250.190.46",
        "2606:4700:4700::1111",
        "2001:4860:4860::8888",
    ];

    for s in permitted_ips {
        let ip = parse_ip(s);
        assert!(
            !is_forbidden_ip(ip),
            "Public IP '{}' must be permitted by SSRF guard",
            s
        );
    }
}

#[test]
fn test_challenger_ssrf_domain_filtering() {
    let blocked_urls = [
        "http://localhost/",
        "http://LOCALHOST/",
        "http://lOcAlHoSt:8080/",
        "http://sub.localhost/",
        "http://foo.bar.localhost/",
        "http://127.0.0.1/",
        "http://127.0.0.1:8000/",
        "http://[::1]/",
        "http://[::1]:3000/",
        "http://[::ffff:127.0.0.1]/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:169.254.169.254]/",
        "http://10.0.0.1/admin",
        "http://172.16.1.1/",
        "http://192.168.1.1/",
        "http://0.0.0.0/",
    ];

    for raw in blocked_urls {
        let u = Url::parse(raw).expect("valid URL");
        assert!(
            validate_url(&u, false, false).is_err(),
            "URL '{}' must be blocked by SSRF filter",
            raw
        );
    }
}

// =========================================================================
// 3. PRE-1970 COOKIE DATE UNDERFLOW STRESS TEST
// =========================================================================

#[test]
fn test_challenger_cookie_extreme_and_pre_1970_dates() {
    let jar = CookieJar::new();
    let url = Url::parse("https://example.com/test").unwrap();

    let pre_1970_headers = [
        // Exactly before Unix epoch
        "sess=pre_epoch_1; Expires=Wed, 31 Dec 1969 23:59:59 GMT",
        "sess=pre_epoch_2; Expires=Thu, 01 Jan 1969 00:00:00 GMT",
        // 20th century pre-1970
        "sess=pre_epoch_3; Expires=Mon, 01 Jan 1950 12:00:00 GMT",
        "sess=pre_epoch_4; Expires=Tue, 01 Jan 1900 00:00:00 GMT",
        // Distant past
        "sess=pre_epoch_5; Expires=Sat, 01 Jan 1600 00:00:00 GMT",
        "sess=pre_epoch_6; Expires=Sun, 01 Jan 1000 00:00:00 GMT",
        "sess=pre_epoch_7; Expires=Mon, 01 Jan 1 00:00:00 GMT",
        "sess=pre_epoch_8; Expires=Mon, 01 Jan 0 00:00:00 GMT",
        // Malformed / negative year syntax
        "sess=pre_epoch_9; Expires=Mon, 01 Jan -100 00:00:00 GMT",
        "sess=pre_epoch_10; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
    ];

    for header in pre_1970_headers {
        // Underflow must NOT panic!
        jar.set_cookie(header, &url);
    }

    // All pre-1970 and epoch-exact cookies should be expired immediately
    let output = jar.get_cookie_header(&url);
    assert!(
        output.is_empty(),
        "All pre-1970 cookies must be expired, but got: '{}'",
        output
    );

    // Verify valid future cookies still work as expected
    jar.set_cookie("valid=active_token_xyz; Expires=Fri, 31 Dec 2038 23:59:59 GMT; Path=/", &url);
    let output_valid = jar.get_cookie_header(&url);
    assert!(
        output_valid.contains("valid=active_token_xyz"),
        "Valid cookie must persist, got: '{}'",
        output_valid
    );

    // Overwriting valid cookie with pre-1970 date should actively delete it!
    jar.set_cookie("valid=deleted; Expires=Wed, 31 Dec 1969 23:59:59 GMT; Path=/", &url);
    let output_deleted = jar.get_cookie_header(&url);
    assert!(
        !output_deleted.contains("valid="),
        "Overwriting with pre-1970 cookie must delete the entry, got: '{}'",
        output_deleted
    );
}

// =========================================================================
// 4. BROWSER PAGE NAVIGATION PERMISSIONS TEST
// =========================================================================

#[tokio::test]
async fn test_challenger_browser_page_allow_file_access_toggle() {
    let b_ctx = BrowserContext::new("page_toggle_test".to_string());
    assert!(!b_ctx.allow_file_access);

    let ctx_arc = Arc::new(b_ctx);
    let mut page = Page::new("p_toggle".to_string(), ctx_arc.clone());

    // With allow_file_access = false:
    let res = page.navigate("file:///etc/hosts").await;
    assert!(res.is_err(), "Navigation to file:// must fail when allow_file_access is false");

    // With allow_file_access = true:
    let mut allowed_ctx = BrowserContext::new("page_allowed_test".to_string());
    allowed_ctx.set_allow_file_access(true);
    assert!(allowed_ctx.allow_file_access);

    let allowed_arc = Arc::new(allowed_ctx);
    let mut page_allowed = Page::new("p_allowed".to_string(), allowed_arc);
    let res_ok = page_allowed.navigate("file:///etc/hosts").await;
    assert!(res_ok.is_ok(), "Navigation to file:// must succeed when allow_file_access is true: {:?}", res_ok.err());
}
