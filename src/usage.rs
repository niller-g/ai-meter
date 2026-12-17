use std::collections::BTreeMap;
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const MAX_BODY: u64 = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const USAGE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";

mod claude_auth;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Claude,
}

impl Provider {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        (value == "claude").then_some(Self::Claude)
    }
}

fn credential_path() -> Option<PathBuf> {
    let base = env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME").filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join(".claude"))
        })?;
    Some(base.join(".credentials.json"))
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct Window {
    remaining_percent: u8,
    resets_at: Option<i64>,
}

type Windows = BTreeMap<&'static str, Window>;

#[derive(Serialize)]
pub(crate) struct Snapshot {
    provider: Provider,
    fetched_at: u64,
    windows: Windows,
    error: Option<UsageError>,
}

// Never include upstream response bodies, headers, credential paths, or tokens in errors.
#[derive(Debug, Serialize)]
pub(crate) struct UsageError {
    code: &'static str,
    message: &'static str,
    retry_after: Option<u64>,
}

impl UsageError {
    fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message, retry_after: None }
    }

    fn invalid_response() -> Self {
        Self::new("invalid_response", "The usage service returned an unexpected response.")
    }

    fn auth() -> Self {
        Self::new("auth_required", "Sign in again through Claude Code, then refresh.")
    }
}

// Intentionally no Debug/Serialize implementation: these values must remain private.
struct Credentials {
    token: String,
}

fn now_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(crate) fn snapshot(provider: Provider) -> Snapshot {
    let result = credential_path().ok_or_else(missing_credentials).and_then(|path| {
        claude_auth::collect(&path, USAGE_ENDPOINT, claude_auth::TOKEN_ENDPOINT, REQUEST_TIMEOUT)
    });
    let (windows, error) = match result {
        Ok(windows) => (windows, None),
        Err(error) => (Windows::new(), Some(error)),
    };
    Snapshot { provider, fetched_at: now_seconds(), windows, error }
}

fn missing_credentials() -> UsageError {
    UsageError::new(
        "missing_credentials",
        "No saved Claude Code login found. Sign in through Claude Code.",
    )
}

fn read_credential_file(path: &Path) -> Result<Value, UsageError> {
    let file = File::open(path).map_err(|_| missing_credentials())?;
    let mut bytes = Vec::new();
    file.take(MAX_BODY + 1).read_to_end(&mut bytes).map_err(|_| missing_credentials())?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(UsageError::auth());
    }
    serde_json::from_slice(&bytes).map_err(|_| UsageError::auth())
}

fn parse_credentials(value: &Value, now: u64) -> Result<Credentials, UsageError> {
    let oauth = &value["claudeAiOauth"];
    if oauth["expiresAt"].as_u64().is_some_and(|expires| expires <= now.saturating_mul(1000)) {
        return Err(UsageError::auth());
    }
    let token = oauth["accessToken"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(UsageError::auth)?;
    Ok(Credentials { token: token.to_owned() })
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into()
}

fn fetch(
    credentials: &Credentials,
    endpoint: &str,
    agent: &ureq::Agent,
) -> Result<Windows, UsageError> {
    let mut response = agent
        .get(endpoint)
        .header("Authorization", &format!("Bearer {}", credentials.token))
        .header("Accept", "application/json")
        .header("anthropic-beta", "oauth-2025-04-20")
        .call()
        .map_err(network_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let mut error = match status {
            401 | 403 => UsageError::auth(),
            429 => UsageError::new("rate_limited", "Usage checks are temporarily rate limited."),
            500..=599 => UsageError::new(
                "service_unavailable",
                "The usage service is temporarily unavailable.",
            ),
            _ => {
                UsageError::new("http_error", "The usage endpoint is unavailable for this account.")
            }
        };
        error.retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| retry_after(h, SystemTime::now()));
        return Err(error);
    }
    let bytes =
        response.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(network_error)?;
    let value = serde_json::from_slice(&bytes).map_err(|_| UsageError::invalid_response())?;
    parse_windows(&value)
}

fn network_error(error: ureq::Error) -> UsageError {
    match error {
        ureq::Error::Timeout(_) => UsageError::new("timeout", "The usage request timed out."),
        _ => UsageError::new("network", "Unable to reach the usage service."),
    }
}

fn retry_after(value: &str, now: SystemTime) -> Option<u64> {
    value.trim().parse().ok().or_else(|| {
        httpdate::parse_http_date(value).ok().map(|date| {
            let duration = date.duration_since(now).unwrap_or_default();
            duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
        })
    })
}

fn window(used: &Value, resets_at: Option<i64>) -> Option<Window> {
    let used = used.as_f64().filter(|v| v.is_finite() && *v >= 0.0)?;
    Some(Window {
        remaining_percent: (100.0 - used.clamp(0.0, 100.0)).round() as u8,
        resets_at: resets_at.filter(|v| *v > 0),
    })
}

fn iso_reset(value: &Value) -> Option<i64> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok().map(|time| time.unix_timestamp())
}

// The Fable weekly allowance is a model-scoped limit for every surface.
fn is_fable(limit: &Value) -> bool {
    match limit["scope_key"].as_str() {
        Some(key) => key == "fable",
        None => {
            limit["scope"]["surface"].is_null()
                && limit["scope"]["model"]["display_name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case("fable"))
        }
    }
}

fn parse_windows(value: &Value) -> Result<Windows, UsageError> {
    let object = value.as_object().ok_or_else(UsageError::invalid_response)?;
    let mut windows = Windows::new();
    if !["five_hour", "seven_day", "limits"].iter().any(|key| object.contains_key(*key)) {
        return Err(UsageError::invalid_response());
    }
    for (key, source) in [("five_hour", "five_hour"), ("weekly", "seven_day")] {
        if let Some(bucket) = value.get(source).filter(|b| !b.is_null()) {
            let parsed = window(&bucket["utilization"], iso_reset(&bucket["resets_at"]))
                .ok_or_else(UsageError::invalid_response)?;
            windows.insert(key, parsed);
        }
    }
    if let Some(limits) = value.get("limits").filter(|v| !v.is_null()) {
        for limit in limits.as_array().ok_or_else(UsageError::invalid_response)? {
            let key = match (limit["kind"].as_str(), limit["scope"].is_null()) {
                (Some("session"), true) => "five_hour",
                (Some("weekly_all"), true) => "weekly",
                (Some("weekly_scoped"), false) if is_fable(limit) => "weekly_fable",
                _ => continue,
            };
            if windows.contains_key(key) {
                continue;
            }
            let used = limit.get("percent").unwrap_or(&limit["utilization"]);
            let parsed = window(used, iso_reset(&limit["resets_at"]))
                .ok_or_else(UsageError::invalid_response)?;
            windows.insert(key, parsed);
        }
    }
    Ok(windows)
}

#[cfg(test)]
mod tests;
