use super::*;
use serde_json::json;
use std::io::Write;
use std::net::TcpListener;
use std::thread;

#[test]
fn claude_legacy_and_new_limits_keep_the_correct_allowances() {
    let value = json!({
        "five_hour": {"utilization": 18.4, "resets_at": "2030-01-01T02:00:00+02:00"},
        "seven_day": {"utilization": 100, "resets_at": null},
        "limits": [{"kind":"weekly_all", "percent": 1}]
    });
    let windows = parse_windows(Provider::Claude, &value).unwrap();
    assert_eq!(
        windows["five_hour"],
        Window { remaining_percent: 82, resets_at: Some(1_893_456_000) }
    );
    assert_eq!(windows["weekly"], Window { remaining_percent: 0, resets_at: None });
    let windows = parse_windows(
        Provider::Claude,
        &json!({"limits": [
            {"kind":"session", "percent": 0, "resets_at":"2030-01-01T00:00:00Z"},
            {"kind":"weekly_all", "utilization":36},
            {"kind":"weekly_all", "percent":99, "scope":{"model":{"id":"other"}}}
        ]}),
    )
    .unwrap();
    assert_eq!(windows["five_hour"].remaining_percent, 100);
    assert_eq!(windows["weekly"].remaining_percent, 64);
}

#[test]
fn missing_windows_and_timestamps_stay_unavailable() {
    let windows = parse_windows(
        Provider::Claude,
        &json!({"five_hour":null,"seven_day":{"utilization":3,"resets_at":"bad"}}),
    )
    .unwrap();
    assert!(!windows.contains_key("five_hour"));
    assert_eq!(windows["weekly"].resets_at, None);
    assert!(parse_windows(Provider::Codex, &json!({"rate_limit":null})).unwrap().is_empty());
}

#[test]
fn codex_weekly_can_be_either_window_and_ignores_other_limits() {
    for (weekly, short) in
        [("primary_window", "secondary_window"), ("secondary_window", "primary_window")]
    {
        let value = json!({"rate_limit":{
            weekly: {"used_percent":29,"reset_at":1_893_456_000,"limit_window_seconds":604800},
            short: {"used_percent":90,"reset_at":1_893_456_000,"limit_window_seconds":18000}
        }, "code_review_rate_limit":{"primary_window":{"used_percent":99,"limit_window_seconds":604800}}});
        let windows = parse_windows(Provider::Codex, &value).unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows["weekly"].remaining_percent, 71);
    }
    assert!(parse_windows(Provider::Codex, &json!({"rate_limit":{"primary_window":{"used_percent":42,"limit_window_seconds":2592000}}})).unwrap().is_empty());
}

#[test]
fn bad_usage_does_not_become_a_full_allowance() {
    assert_eq!(window(&json!(140), None).unwrap().remaining_percent, 0);
    assert_eq!(window(&json!(99.6), None).unwrap().remaining_percent, 0);
    for value in [json!(-1), json!(null), json!("42")] {
        assert!(window(&value, None).is_none());
    }
    for value in [json!({}), json!([]), json!({"five_hour":{"utilization":"bad"}})] {
        assert!(parse_windows(Provider::Claude, &value).is_err());
    }
}

#[test]
fn credential_parsing_excludes_api_keys_and_checks_expiry() {
    let credentials = parse_credentials(
        Provider::Claude,
        &json!({"claudeAiOauth":{"accessToken":"test-secret","expiresAt":2000}}),
        1,
    )
    .unwrap();
    assert_eq!(credentials.token, "test-secret");
    assert!(
        parse_credentials(
            Provider::Claude,
            &json!({"claudeAiOauth":{"accessToken":"test-secret","expiresAt":1000}}),
            1
        )
        .is_err()
    );
    assert!(
        parse_credentials(Provider::Codex, &json!({"OPENAI_API_KEY":"test-secret"}), 1).is_err()
    );
    let credentials = parse_credentials(
        Provider::Codex,
        &json!({"tokens":{"access_token":"test-secret","account_id":"account"}}),
        1,
    )
    .unwrap();
    assert_eq!(credentials.account_id.as_deref(), Some("account"));
}

#[test]
fn retry_after_accepts_seconds_and_http_dates() {
    let now = UNIX_EPOCH + Duration::from_secs(1_893_456_000);
    assert_eq!(retry_after("120", now), Some(120));
    let date = httpdate::fmt_http_date(now + Duration::from_secs(60));
    assert_eq!(retry_after(&date, now), Some(60));
    assert_eq!(retry_after(&date, now + Duration::from_millis(500)), Some(60));
    assert_eq!(retry_after("garbage", now), None);
}

fn mock_server(
    status: &str,
    headers: &str,
    body: &str,
    delay: Duration,
) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = Vec::new();
        let mut byte = [0_u8];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        thread::sleep(delay);
        let _ = stream.write_all(response.as_bytes());
        String::from_utf8(request).unwrap()
    });
    (format!("http://{address}/usage"), worker)
}

fn test_credentials() -> Credentials {
    Credentials { token: "test-secret".into(), account_id: Some("test-account".into()) }
}

#[test]
fn requests_use_get_and_provider_headers() {
    for provider in [Provider::Claude, Provider::Codex] {
        let body = match provider {
            Provider::Claude => r#"{"five_hour":{"utilization":18}}"#,
            Provider::Codex => {
                r#"{"rate_limit":{"primary_window":{"used_percent":29,"limit_window_seconds":604800}}}"#
            }
        };
        let (url, server) = mock_server("200 OK", "", body, Duration::ZERO);
        assert!(
            !fetch(provider, &test_credentials(), &url, &agent(REQUEST_TIMEOUT))
                .unwrap()
                .is_empty()
        );
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /usage http/1.1"));
        assert!(request.contains("authorization: bearer test-secret"));
        match provider {
            Provider::Claude => assert!(request.contains("anthropic-beta: oauth-2025-04-20")),
            Provider::Codex => {
                assert!(request.contains("user-agent: codex-cli"));
                assert!(request.contains("chatgpt-account-id: test-account"));
            }
        }
    }
}

#[test]
fn http_errors_are_structured_and_do_not_leak_secrets() {
    for (status, code) in [
        ("401 Unauthorized", "auth_required"),
        ("403 Forbidden", "auth_required"),
        ("429 Too Many Requests", "rate_limited"),
        ("503 Service Unavailable", "service_unavailable"),
    ] {
        let (url, server) =
            mock_server(status, "Retry-After: 120\r\n", "test-secret", Duration::ZERO);
        let error = fetch(Provider::Claude, &test_credentials(), &url, &agent(REQUEST_TIMEOUT))
            .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.retry_after, Some(120));
        assert!(!serde_json::to_string(&error).unwrap().contains("test-secret"));
        server.join().unwrap();
    }
}

#[test]
fn malformed_json_and_redirects_are_not_followed() {
    for (status, headers, body, code) in [
        ("200 OK", "", "bad json", "invalid_response"),
        ("302 Found", "Location: http://127.0.0.1:1/leak\r\n", "", "http_error"),
    ] {
        let (url, server) = mock_server(status, headers, body, Duration::ZERO);
        assert_eq!(
            fetch(Provider::Codex, &test_credentials(), &url, &agent(REQUEST_TIMEOUT))
                .unwrap_err()
                .code,
            code
        );
        server.join().unwrap();
    }
}

#[test]
fn stalled_request_has_a_bounded_deadline() {
    let (url, server) = mock_server("200 OK", "", "{}", Duration::from_millis(250));
    let error =
        fetch(Provider::Claude, &test_credentials(), &url, &agent(Duration::from_millis(50)))
            .unwrap_err();
    assert_eq!(error.code, "timeout");
    server.join().unwrap();
}
