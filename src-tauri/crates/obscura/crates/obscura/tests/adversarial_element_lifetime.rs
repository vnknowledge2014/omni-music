//! Adversarial stress test for Element lifetime safety (G10) and attribute escaping.

use obscura::Browser;

#[tokio::test]
async fn test_adversarial_element_lifetime_and_attribute_escaping() {
    let browser = Browser::new().expect("create browser");
    let mut page = browser.new_page().await.expect("new page");

    // Load HTML with an element having diverse attributes
    let html = r#"<!DOCTYPE html>
    <html>
    <body>
        <div id="target" class="foo bar" data-attr="clean_value" data-quotes="val'with&quot;quotes">
            <span>Child text</span>
        </div>
    </body>
    </html>"#;

    let data_url = format!("data:text/html,{}", html);
    page.goto(&data_url).await.expect("navigate to data url");

    // 1. Query element
    {
        let mut element = page.query_selector("#target").expect("element found");
        assert_eq!(element.attribute("id"), Some("target".to_string()));
        assert_eq!(element.attribute("class"), Some("foo bar".to_string()));
        assert_eq!(element.attribute("data-attr"), Some("clean_value".to_string()));

        // 2. Adversarial attribute injections:
        // Inject JS expression breakouts
        let injection_names = [
            r#"'); (function(){ globalThis.__injected = true; })(); ('"#,
            r#"test"; document.title = "hacked"; ""#,
            r#"data-attr" onclick="alert(1)""#,
            r#"invalid\nname"#,
            r#"attr\u{2028}break"#,
            r#"attr'quote"#,
        ];

        for evil_name in injection_names {
            // Must not panic, must not execute injected JS, and returns None or safe result
            let res = element.attribute(evil_name);
            // Element shouldn't have these attributes
            assert_eq!(res, None, "Evil attribute name '{}' should return None", evil_name);
        }

        // Verify injected flag was never set in the JS context
        let val = element.page.evaluate("globalThis.__injected");
        assert!(val.is_null() || val.as_bool() == Some(false), "JS injection must NOT execute");

        // Element text check
        let txt = element.text();
        assert!(txt.contains("Child text"), "Element text should contain child text");
    } // element is dropped here, releasing borrow on page

    // 3. Verify page is usable again after element is dropped
    let content = page.content();
    assert!(content.contains("target"));
}
