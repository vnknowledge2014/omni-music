//! Adversarial stress tests for Obscura embedded browser:
//! Validates that `setTimeout`, `op_sleep`, DOM operations, and microtasks
//! under `debug_assertions` do NOT trigger deno_core reentrancy panics or SIGABRT.

#![allow(clippy::assertions_on_constants, clippy::bool_assert_comparison)]

use base64::Engine as _;

fn make_data_url(html: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(html.as_bytes());
    format!("data:text/html;base64,{}", encoded)
}

fn json_to_u64(v: &serde_json::Value) -> u64 {
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).unwrap_or(0)
}

#[tokio::test]
async fn test_debug_assertions_active() {
    assert!(
        cfg!(debug_assertions),
        "Adversarial verification MUST be conducted with debug_assertions enabled"
    );
}

#[tokio::test]
async fn test_stress_concurrent_timers_burst() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    // 50 concurrent timers with varying delays and DOM writes
    let html = r#"
        <!DOCTYPE html>
        <html>
        <head>
            <script>
                window.results = [];
                window.timerCount = 50;
                for (let i = 0; i < window.timerCount; i++) {
                    const delay = (i % 5) * 2; // 0, 2, 4, 6, 8 ms
                    setTimeout(() => {
                        window.results.push(i);
                        const c = document.getElementById('container');
                        if (c) {
                            const p = document.createElement('p');
                            p.textContent = 'Timer ' + i;
                            c.appendChild(p);
                        }
                    }, delay);
                }
            </script>
        </head>
        <body>
            <div id="container"></div>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok(), "Navigation should succeed: {:?}", nav);

    page.settle(300).await;

    let res_count = page.evaluate("window.results.length");
    assert_eq!(
        json_to_u64(&res_count),
        50,
        "All 50 concurrent timers must fire without dropping or crashing"
    );

    let p_count = page.evaluate("document.querySelectorAll('#container p').length");
    assert_eq!(
        json_to_u64(&p_count),
        50,
        "All 50 DOM elements must be appended by timer callbacks"
    );
}

#[tokio::test]
async fn test_stress_nested_set_timeout_inside_dom_events() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    // Deep nested cascading timers triggered by DOM events
    let html = r#"
        <!DOCTYPE html>
        <html>
        <body>
            <div id="node-0" class="step">Root</div>
            <script>
                window.cascadeDepth = 0;
                function triggerStep(depth) {
                    if (depth >= 5) return;
                    window.cascadeDepth = depth + 1;

                    // Trigger DOM mutation
                    const container = document.body;
                    const next = document.createElement('div');
                    next.id = 'node-' + (depth + 1);
                    next.className = 'step';
                    next.textContent = 'Depth ' + (depth + 1);
                    container.appendChild(next);

                    // Add listener to next element
                    next.addEventListener('custom-step', function(e) {
                        // Inside DOM event listener, schedule nested setTimeout (op_sleep)
                        setTimeout(function() {
                            triggerStep(depth + 1);
                        }, 2);
                    });

                    // Dispatch custom event to next element, re-entering event dispatcher
                    setTimeout(function() {
                        const ev = new Event('custom-step', { bubbles: true });
                        next.dispatchEvent(ev);
                    }, 2);
                }

                // Start cascade
                triggerStep(0);
            </script>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok(), "Navigation should succeed: {:?}", nav);

    page.settle(400).await;

    let final_depth = page.evaluate("window.cascadeDepth");
    assert_eq!(
        json_to_u64(&final_depth),
        5,
        "Cascade must successfully complete all 5 depths"
    );

    let step_count = page.evaluate("document.querySelectorAll('.step').length");
    assert_eq!(
        json_to_u64(&step_count),
        6, // Root + 5 created nodes
        "All 6 step nodes must exist in the DOM"
    );
}

#[tokio::test]
async fn test_stress_microtasks_interleaving_with_timers() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    // Microtasks (Promise.resolve().then and queueMicrotask) interleaved with setTimeout
    let html = r#"
        <!DOCTYPE html>
        <html>
        <body>
            <div id="status">Ready</div>
            <script>
                window.microtaskEvents = [];
                for (let i = 0; i < 20; i++) {
                    Promise.resolve().then(() => {
                        window.microtaskEvents.push('p-start-' + i);
                        const s = document.getElementById('status');
                        if (s) s.textContent = 'p-' + i;
                        setTimeout(() => {
                            window.microtaskEvents.push('t-' + i);
                            queueMicrotask(() => {
                                window.microtaskEvents.push('qm-' + i);
                                const el = document.getElementById('status');
                                if (el) el.setAttribute('data-last', 'qm-' + i);
                            });
                        }, 1);
                    });
                }
            </script>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok(), "Navigation should succeed");

    page.settle(300).await;

    let events_count = page.evaluate("window.microtaskEvents.length");
    assert_eq!(
        json_to_u64(&events_count),
        60, // 20 'p-start', 20 't', 20 'qm'
        "All 60 microtask & timer lifecycle events must fire"
    );
}

#[tokio::test]
async fn test_stress_timer_cancellation_and_intervals() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    let html = r#"
        <!DOCTYPE html>
        <html>
        <body>
            <script>
                window.firedTimeouts = 0;
                window.intervalTicks = 0;

                // Schedule 20 timers, cancel 10 immediately
                const ids = [];
                for (let i = 0; i < 20; i++) {
                    const id = setTimeout(() => {
                        window.firedTimeouts++;
                    }, 5);
                    ids.push(id);
                }
                for (let i = 0; i < 10; i++) {
                    clearTimeout(ids[i]);
                }

                // Schedule an interval that clears itself after 5 ticks
                const intervalId = setInterval(() => {
                    window.intervalTicks++;
                    if (window.intervalTicks >= 5) {
                        clearInterval(intervalId);
                    }
                }, 3);
            </script>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok());

    page.settle(300).await;

    let fired = page.evaluate("window.firedTimeouts");
    assert_eq!(
        json_to_u64(&fired),
        10,
        "Exactly 10 uncancelled timers should fire"
    );

    let ticks = page.evaluate("window.intervalTicks");
    assert_eq!(
        json_to_u64(&ticks),
        5,
        "Interval should execute exactly 5 ticks and clear without error"
    );
}

#[tokio::test]
async fn test_stress_mixed_ops_inside_timer_callbacks() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    let html = r#"
        <!DOCTYPE html>
        <html>
        <body>
            <div id="output">Initial</div>
            <script>
                window.mixedOpsSuccess = false;
                setTimeout(() => {
                    // Non-reentrant op: console.log (op_console_msg)
                    console.log("Timer callback executing mixed ops");

                    // Non-reentrant op: document.cookie (op_set_cookie & op_get_cookies)
                    document.cookie = "test_key=test_val; path=/";
                    const cookieVal = document.cookie;

                    // Non-reentrant op: crypto.getRandomValues (op_random_bytes)
                    const buf = new Uint8Array(8);
                    crypto.getRandomValues(buf);

                    // Reentrant op: DOM mutation (op_dom)
                    const el = document.getElementById('output');
                    el.textContent = 'Done: ' + buf[0] + ' cookie: ' + cookieVal;

                    // Another nested timer
                    setTimeout(() => {
                        window.mixedOpsSuccess = true;
                    }, 2);
                }, 2);
            </script>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok());

    page.settle(200).await;

    let success = page.evaluate("window.mixedOpsSuccess");
    assert_eq!(
        success.as_bool().unwrap_or(false),
        true,
        "Mixed ops inside timer callbacks must execute successfully"
    );
}

#[tokio::test]
async fn test_web_search_page_simulation_under_debug_assertions() {
    assert!(cfg!(debug_assertions));
    let browser = obscura::Browser::builder()
        .stealth(true)
        .build()
        .expect("Browser builder should succeed");
    let mut page = browser.new_page().await.expect("New page should succeed");

    // Realistic search results page simulation with Google-like DOM and async scripts
    let html = r#"
        <!DOCTYPE html>
        <html>
        <head>
            <title>Search Results</title>
            <script>
                window.dynamicLoaded = false;
                // Google/Bing-style deferred telemetry and UI enhancement
                setTimeout(function() {
                    var el = document.createElement('div');
                    el.className = 'g';
                    el.innerHTML = '<div class="tF2Cxc"><div class="yuRUbf"><a href="https://example.com/song"><h3>Deferred Result Title</h3></a></div><div class="VwiC3b">Snippet for deferred song</div></div>';
                    document.getElementById('rso').appendChild(el);
                    window.dynamicLoaded = true;
                }, 10);
            </script>
        </head>
        <body>
            <div id="search">
                <div id="rso">
                    <div class="g">
                        <div class="tF2Cxc">
                            <div class="yuRUbf">
                                <a href="https://example.com/item1">
                                    <h3>Initial Result 1</h3>
                                </a>
                            </div>
                            <div class="VwiC3b">Snippet for initial result 1</div>
                        </div>
                    </div>
                </div>
            </div>
            <script>
                // Additional nested timer during DOMContentLoaded
                document.addEventListener('DOMContentLoaded', function() {
                    setTimeout(function() {
                        var first = document.querySelector('h3');
                        if (first) first.setAttribute('data-inspected', 'true');
                    }, 5);
                });
            </script>
        </body>
        </html>
    "#;

    let nav = page.goto(&make_data_url(html)).await;
    assert!(nav.is_ok(), "Navigation to simulated search page must succeed");

    // Wait for deferred result
    page.settle(300).await;

    let dynamic_loaded = page.evaluate("window.dynamicLoaded");
    assert_eq!(
        dynamic_loaded.as_bool().unwrap_or(false),
        true,
        "Deferred search element script must execute cleanly"
    );

    let h3_count = page.evaluate("document.querySelectorAll('h3').length");
    assert_eq!(
        json_to_u64(&h3_count),
        2,
        "Both initial and deferred search result headings must be present"
    );
}
