use super::super::now_seconds;
use super::{CLIENT_ID, collect};
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const UNUSED_ENDPOINT: &str = "http://127.0.0.1:1/unexpected";
const USAGE: &str = r#"{"five_hour":{"utilization":18},"seven_day":{"utilization":36}}"#;
const REFRESH: &str = r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600,"scope":"user:profile user:inference","refresh_token_expires_in":86400}"#;

struct Fixture {
    directory: PathBuf,
    path: PathBuf,
}

impl Fixture {
    fn new(expired: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = env::temp_dir().join(format!(
            "ai-meter-auth-test-{}-{}-{}",
            std::process::id(),
            now_seconds(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join(".credentials.json");
        let fixture = Self { directory, path };
        fixture.write(&json!({
            "claudeAiOauth": {
                "accessToken": "old-access",
                "refreshToken": "old-refresh",
                "expiresAt": if expired { 1 } else { (now_seconds() + 3600) * 1000 },
                "scopes": ["user:profile", "user:inference"],
                "subscriptionType": "max",
                "rateLimitTier": "default_claude_max_20x"
            },
            "mcpOAuth": {"example": {"accessToken": "unrelated-secret"}},
            "futureField": [1, 2, 3]
        }));
        fixture
    }

    fn write(&self, value: &Value) {
        fs::write(&self.path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn read(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.path).unwrap()).unwrap()
    }

    fn locks_released(&self) {
        assert!(!self.directory.join(".oauth_refresh.lock").exists());
        assert!(!self.directory.join(".storage-write.lock").exists());
        assert!(!self.directory.with_extension("lock").exists());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
        let _ = fs::remove_dir(self.directory.with_extension("lock"));
    }
}

struct Request {
    headers: String,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> Request {
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut bytes = Vec::new();
    let mut byte = [0_u8];
    while !bytes.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
    }
    let headers = String::from_utf8(bytes).unwrap();
    let length = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    Request { headers, body }
}

fn server(
    responses: Vec<(&'static str, &'static str, &'static str)>,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    server_with(responses, |_| {})
}

fn server_with(
    responses: Vec<(&'static str, &'static str, &'static str)>,
    mut before_response: impl FnMut(usize) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/test", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, headers, body) in responses {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "expected HTTP request did not arrive");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            };
            requests.push(read_request(&mut stream));
            before_response(requests.len() - 1);
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        requests
    });
    (endpoint, worker)
}

#[test]
fn expired_login_refreshes_and_saves_rotated_tokens_before_reading_usage() {
    let fixture = Fixture::new(true);
    let before = fixture.read();
    let started = now_seconds() * 1000;
    let (token_url, token_server) = server(vec![("200 OK", "", REFRESH)]);
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);

    let windows = collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap();
    assert_eq!(windows["five_hour"].remaining_percent, 82);
    assert_eq!(windows["weekly"].remaining_percent, 64);
    let requests = token_server.join().unwrap();
    assert!(requests[0].headers.starts_with("POST /test HTTP/1.1"));
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["grant_type"], "refresh_token");
    assert_eq!(body["refresh_token"], "old-refresh");
    assert_eq!(body["client_id"], CLIENT_ID);
    assert_eq!(body["scope"], "user:profile user:inference");
    let requests = usage_server.join().unwrap();
    assert!(requests[0].headers.to_ascii_lowercase().contains("authorization: bearer new-access"));
    assert!(!requests[0].headers.contains("new-refresh"));

    let after = fixture.read();
    let oauth = &after["claudeAiOauth"];
    assert_eq!(oauth["accessToken"], "new-access");
    assert_eq!(oauth["refreshToken"], "new-refresh");
    assert_eq!(oauth["scopes"], json!(["user:profile", "user:inference"]));
    assert!(oauth["expiresAt"].as_u64().unwrap() >= started + 3_600_000);
    assert!(oauth["refreshTokenExpiresAt"].as_u64().unwrap() >= started + 86_400_000);
    assert_eq!(oauth["subscriptionType"], before["claudeAiOauth"]["subscriptionType"]);
    assert_eq!(oauth["rateLimitTier"], before["claudeAiOauth"]["rateLimitTier"]);
    assert_eq!(after["mcpOAuth"], before["mcpOAuth"]);
    assert_eq!(after["futureField"], before["futureField"]);
    assert_eq!(fs::metadata(&fixture.path).unwrap().permissions().mode() & 0o777, 0o600);
    fixture.locks_released();

    // A new collector process should reuse the saved access token without another refresh.
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, UNUSED_ENDPOINT, Duration::from_secs(3)).unwrap();
    usage_server.join().unwrap();
}

#[test]
fn fresh_login_does_not_contact_refresh_service_or_rewrite_credentials() {
    let fixture = Fixture::new(false);
    let before = fs::read(&fixture.path).unwrap();
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, UNUSED_ENDPOINT, Duration::from_secs(3)).unwrap();
    let requests = usage_server.join().unwrap();
    assert!(requests[0].headers.to_ascii_lowercase().contains("authorization: bearer old-access"));
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    fixture.locks_released();
}

#[test]
fn rejected_access_token_is_refreshed_once_and_usage_is_retried() {
    let fixture = Fixture::new(false);
    let (token_url, token_server) = server(vec![("200 OK", "", REFRESH)]);
    let (usage_url, usage_server) =
        server(vec![("401 Unauthorized", "", "old-access"), ("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap();
    token_server.join().unwrap();
    let requests = usage_server.join().unwrap();
    assert!(requests[0].headers.to_ascii_lowercase().contains("authorization: bearer old-access"));
    assert!(requests[1].headers.to_ascii_lowercase().contains("authorization: bearer new-access"));
    fixture.locks_released();
}

#[test]
fn rejected_refreshed_token_does_not_trigger_another_rotation() {
    let fixture = Fixture::new(true);
    let (token_url, token_server) = server(vec![("200 OK", "", REFRESH)]);
    let (usage_url, usage_server) = server(vec![("401 Unauthorized", "", "new-access")]);
    let error = collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap_err();
    assert_eq!(error.code, "auth_required");
    assert!(!serde_json::to_string(&error).unwrap().contains("new-access"));
    token_server.join().unwrap();
    usage_server.join().unwrap();
    fixture.locks_released();
}

#[test]
fn usage_rate_limit_does_not_rotate_tokens() {
    let fixture = Fixture::new(false);
    let before = fs::read(&fixture.path).unwrap();
    let (usage_url, usage_server) =
        server(vec![("429 Too Many Requests", "Retry-After: 120\r\n", "old-access")]);
    let error =
        collect(&fixture.path, &usage_url, UNUSED_ENDPOINT, Duration::from_secs(3)).unwrap_err();
    assert_eq!(error.code, "rate_limited");
    assert_eq!(error.retry_after, Some(120));
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    usage_server.join().unwrap();
}

#[test]
fn rejected_refresh_preserves_saved_login_and_does_not_expose_secrets() {
    for (status, expected) in [
        ("400 Bad Request", "auth_required"),
        ("401 Unauthorized", "auth_required"),
        ("429 Too Many Requests", "rate_limited"),
        ("503 Service Unavailable", "service_unavailable"),
    ] {
        let fixture = Fixture::new(true);
        let before = fs::read(&fixture.path).unwrap();
        let (token_url, token_server) =
            server(vec![(status, "Retry-After: 120\r\n", "old-refresh old-access")]);
        let error = collect(&fixture.path, UNUSED_ENDPOINT, &token_url, Duration::from_secs(3))
            .unwrap_err();
        assert_eq!(error.code, expected);
        assert_eq!(error.retry_after, Some(120));
        let serialized = serde_json::to_string(&error).unwrap();
        assert!(!serialized.contains("old-refresh"));
        assert!(!serialized.contains("old-access"));
        assert_eq!(fs::read(&fixture.path).unwrap(), before);
        fixture.locks_released();
        token_server.join().unwrap();
    }
}

#[test]
fn malformed_refresh_response_never_replaces_the_saved_login() {
    for body in [
        "not json",
        r#"{"access_token":"new-access"}"#,
        r#"{"access_token":"","expires_in":3600}"#,
        r#"{"access_token":"new-access","expires_in":0}"#,
        r#"{"access_token":"new-access","expires_in":-1}"#,
        r#"{"access_token":"new-access","expires_in":18446744073709551615}"#,
    ] {
        let fixture = Fixture::new(true);
        let before = fs::read(&fixture.path).unwrap();
        let (token_url, token_server) = server(vec![("200 OK", "", body)]);
        let error = collect(&fixture.path, UNUSED_ENDPOINT, &token_url, Duration::from_secs(3))
            .unwrap_err();
        assert_eq!(error.code, "invalid_response");
        assert_eq!(fs::read(&fixture.path).unwrap(), before);
        fixture.locks_released();
        token_server.join().unwrap();
    }
}

#[test]
fn absent_rotated_refresh_token_keeps_the_previous_refresh_token() {
    let fixture = Fixture::new(true);
    let (token_url, token_server) =
        server(vec![("200 OK", "", r#"{"access_token":"new-access","expires_in":3600}"#)]);
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap();
    assert_eq!(fixture.read()["claudeAiOauth"]["refreshToken"], "old-refresh");
    token_server.join().unwrap();
    usage_server.join().unwrap();
}

#[test]
fn expired_login_without_refresh_token_requires_login_without_changing_the_file() {
    let fixture = Fixture::new(true);
    let mut value = fixture.read();
    value["claudeAiOauth"].as_object_mut().unwrap().remove("refreshToken");
    fixture.write(&value);
    let before = fs::read(&fixture.path).unwrap();
    let error = collect(&fixture.path, UNUSED_ENDPOINT, UNUSED_ENDPOINT, Duration::from_secs(3))
        .unwrap_err();
    assert_eq!(error.code, "auth_required");
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    fixture.locks_released();
}

#[test]
fn refresh_redirects_are_not_followed() {
    let fixture = Fixture::new(true);
    let before = fs::read(&fixture.path).unwrap();
    let (token_url, token_server) =
        server(vec![("307 Temporary Redirect", "Location: http://127.0.0.1:1/leak\r\n", "")]);
    let error =
        collect(&fixture.path, UNUSED_ENDPOINT, &token_url, Duration::from_secs(3)).unwrap_err();
    assert_eq!(error.code, "http_error");
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    fixture.locks_released();
    token_server.join().unwrap();
}

#[test]
fn active_cli_refresh_lock_is_respected_and_wait_is_bounded() {
    let fixture = Fixture::new(true);
    let before = fs::read(&fixture.path).unwrap();
    let lock = fixture.directory.join(".oauth_refresh.lock");
    fs::create_dir(&lock).unwrap();
    let started = Instant::now();
    assert!(
        collect(&fixture.path, UNUSED_ENDPOINT, UNUSED_ENDPOINT, Duration::from_millis(80))
            .is_err()
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(lock.is_dir(), "must not remove another process's lock");
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
}

#[test]
fn contended_storage_lock_does_not_consume_the_refresh_token() {
    let fixture = Fixture::new(true);
    let before = fs::read(&fixture.path).unwrap();
    let lock = fixture.directory.join(".storage-write.lock");
    fs::create_dir(&lock).unwrap();
    // Bind without accepting: any refresh request would then time out rather
    // than silently succeeding, and remain visible in the accept queue below.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let token_url = format!("http://{}/test", listener.local_addr().unwrap());
    let error =
        collect(&fixture.path, UNUSED_ENDPOINT, &token_url, Duration::from_millis(80)).unwrap_err();
    assert_eq!(error.code, "credentials_busy");
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(lock.is_dir());
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    fs::remove_dir(lock).unwrap();
    fixture.locks_released();
}

#[test]
fn concurrent_collectors_share_one_rotation_and_both_get_usage() {
    let fixture = Fixture::new(true);
    let (token_url, token_server) = server_with(vec![("200 OK", "", REFRESH)], |_| {
        thread::sleep(Duration::from_millis(80));
    });
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE), ("200 OK", "", USAGE)]);
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap()
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap()["five_hour"].remaining_percent, 82);
        }
    });
    assert_eq!(token_server.join().unwrap().len(), 1);
    for request in usage_server.join().unwrap() {
        assert!(request.headers.to_ascii_lowercase().contains("authorization: bearer new-access"));
    }
    assert_eq!(fixture.read()["claudeAiOauth"]["refreshToken"], "new-refresh");
    fixture.locks_released();
}

#[test]
fn a_new_login_during_refresh_is_not_overwritten() {
    let fixture = Fixture::new(true);
    let mut newer = fixture.read();
    newer["claudeAiOauth"]["accessToken"] = "other-account-access".into();
    newer["claudeAiOauth"]["refreshToken"] = "other-account-refresh".into();
    newer["claudeAiOauth"]["expiresAt"] = ((now_seconds() + 3600) * 1000).into();
    let path = fixture.path.clone();
    let saved = newer.clone();
    let (token_url, token_server) = server_with(vec![("200 OK", "", REFRESH)], move |_| {
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    });
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap();
    assert_eq!(fixture.read(), newer);
    let requests = usage_server.join().unwrap();
    assert!(
        requests[0]
            .headers
            .to_ascii_lowercase()
            .contains("authorization: bearer other-account-access")
    );
    token_server.join().unwrap();
    fixture.locks_released();
}

#[test]
fn stale_cli_locks_from_a_previous_boot_are_recovered() {
    let fixture = Fixture::new(true);
    for lock in [
        fixture.directory.join(".oauth_refresh.lock"),
        fixture.directory.with_extension("lock"),
        fixture.directory.join(".storage-write.lock"),
    ] {
        fs::create_dir(&lock).unwrap();
        fs::File::open(lock)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(61))
            .unwrap();
    }
    let (token_url, token_server) = server(vec![("200 OK", "", REFRESH)]);
    let (usage_url, usage_server) = server(vec![("200 OK", "", USAGE)]);
    collect(&fixture.path, &usage_url, &token_url, Duration::from_secs(3)).unwrap();
    token_server.join().unwrap();
    usage_server.join().unwrap();
    fixture.locks_released();
}
