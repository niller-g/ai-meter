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

mod claude_auth;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Claude => "https://api.anthropic.com/api/oauth/usage",
            Self::Codex => "https://chatgpt.com/backend-api/wham/usage",
        }
    }

    fn credential_path(self) -> Option<PathBuf> {
        let (variable, directory, filename) = match self {
            Self::Claude => ("CLAUDE_CONFIG_DIR", ".claude", ".credentials.json"),
            Self::Codex => ("CODEX_HOME", ".codex", "auth.json"),
        };
        let base =
            env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| {
                env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|v| PathBuf::from(v).join(directory))
            })?;
        Some(base.join(filename))
    }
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

    fn auth(provider: Provider) -> Self {
        Self::new(
            "auth_required",
            match provider {
                Provider::Claude => "Sign in again through Claude Code, then refresh.",
                Provider::Codex => "Sign in to Codex with your ChatGPT account, then refresh.",
            },
        )
    }
}

// Intentionally no Debug/Serialize implementation: these values must remain private.
struct Credentials {
    token: String,
    account_id: Option<String>,
}

fn now_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(crate) fn snapshot(provider: Provider) -> Snapshot {
    let result =
        provider.credential_path().ok_or_else(missing_credentials).and_then(
            |path| match provider {
                Provider::Claude => claude_auth::collect(
                    &path,
                    provider.endpoint(),
                    claude_auth::TOKEN_ENDPOINT,
                    REQUEST_TIMEOUT,
                ),
                Provider::Codex => {
                    let value = read_credential_file(provider, &path)?;
                    let credentials = parse_credentials(provider, &value, now_seconds())?;
                    fetch(provider, &credentials, provider.endpoint(), &agent(REQUEST_TIMEOUT))
                }
            },
        );
    let (windows, error) = match result {
        Ok(windows) => (windows, None),
        Err(error) => (Windows::new(), Some(error)),
    };
    Snapshot { provider, fetched_at: now_seconds(), windows, error }
}

fn missing_credentials() -> UsageError {
    UsageError::new(
        "missing_credentials",
        "No saved CLI login found. Sign in through the provider CLI.",
    )
}

fn read_credential_file(provider: Provider, path: &Path) -> Result<Value, UsageError> {
    let file = File::open(path).map_err(|_| missing_credentials())?;
    let mut bytes = Vec::new();
    file.take(MAX_BODY + 1).read_to_end(&mut bytes).map_err(|_| missing_credentials())?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(UsageError::auth(provider));
    }
    serde_json::from_slice(&bytes).map_err(|_| UsageError::auth(provider))
}

fn parse_credentials(
    provider: Provider,
    value: &Value,
    now: u64,
) -> Result<Credentials, UsageError> {
    let (token, account_id) = match provider {
        Provider::Claude => {
            let oauth = &value["claudeAiOauth"];
            if oauth["expiresAt"]
                .as_u64()
                .is_some_and(|expires| expires <= now.saturating_mul(1000))
            {
                return Err(UsageError::auth(provider));
            }
            (&oauth["accessToken"], None)
        }
        Provider::Codex => {
            (&value["tokens"]["access_token"], value["tokens"]["account_id"].as_str())
        }
    };
    let token = token
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| UsageError::auth(provider))?;
    Ok(Credentials {
        token: token.to_owned(),
        account_id: account_id.filter(|s| !s.trim().is_empty()).map(str::to_owned),
    })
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
    provider: Provider,
    credentials: &Credentials,
    endpoint: &str,
    agent: &ureq::Agent,
) -> Result<Windows, UsageError> {
    let mut request = agent
        .get(endpoint)
        .header("Authorization", &format!("Bearer {}", credentials.token))
        .header("Accept", "application/json");
    request = match provider {
        Provider::Claude => request.header("anthropic-beta", "oauth-2025-04-20"),
        Provider::Codex => {
            let request = request.header("User-Agent", "codex-cli");
            match &credentials.account_id {
                Some(account) => request.header("ChatGPT-Account-Id", account),
                None => request,
            }
        }
    };
    let mut response = request.call().map_err(network_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let mut error = match status {
            401 | 403 => UsageError::auth(provider),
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
    parse_windows(provider, &value)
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

fn parse_windows(provider: Provider, value: &Value) -> Result<Windows, UsageError> {
    let object = value.as_object().ok_or_else(UsageError::invalid_response)?;
    let mut windows = Windows::new();
    match provider {
        Provider::Claude => {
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
                    if !limit["scope"].is_null() {
                        continue;
                    }
                    let key = match limit["kind"].as_str() {
                        Some("session") => "five_hour",
                        Some("weekly_all") => "weekly",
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
        }
        Provider::Codex => {
            let limits = object.get("rate_limit").ok_or_else(UsageError::invalid_response)?;
            if !limits.is_null() && !limits.is_object() {
                return Err(UsageError::invalid_response());
            }
            for key in ["primary_window", "secondary_window"] {
                let bucket = &limits[key];
                if bucket["limit_window_seconds"].as_i64() != Some(604_800) {
                    continue;
                }
                let parsed = window(&bucket["used_percent"], bucket["reset_at"].as_i64())
                    .ok_or_else(UsageError::invalid_response)?;
                windows.entry("weekly").or_insert(parsed);
            }
        }
    }
    Ok(windows)
}

#[cfg(test)]
mod tests;
