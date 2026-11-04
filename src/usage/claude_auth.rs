use super::*;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::thread;
use std::time::Instant;

pub(super) const TOKEN_ENDPOINT: &str = "https://platform.claude.com/v1/oauth/token";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

// Share one deadline across lock waits, renewal, and usage so the GNOME watchdog
// cannot kill the collector halfway through a normal credential renewal.
struct Deadline(Instant);

impl Deadline {
    fn agent(&self) -> Result<ureq::Agent, UsageError> {
        Ok(agent(self.remaining()?))
    }

    fn remaining(&self) -> Result<Duration, UsageError> {
        self.0
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| UsageError::new("timeout", "The usage request timed out."))
    }
}

pub(super) fn collect(
    path: &Path,
    usage_endpoint: &str,
    token_endpoint: &str,
    timeout: Duration,
) -> Result<Windows, UsageError> {
    let deadline = Deadline(Instant::now() + timeout);
    let mut value = read_credential_file(Provider::Claude, path)?;
    let expired = value["claudeAiOauth"]["expiresAt"]
        .as_u64()
        .is_some_and(|expires| expires <= now_seconds().saturating_mul(1000));
    if expired {
        value = renew(path, &value, token_endpoint, &deadline)?;
    }
    let credentials = parse_credentials(Provider::Claude, &value, now_seconds())?;
    let result = fetch(Provider::Claude, &credentials, usage_endpoint, &deadline.agent()?);
    match result {
        Err(error) if error.code == "auth_required" && !expired => {
            // The server may reject a token before its local expiry. Retry once.
            value = renew(path, &value, token_endpoint, &deadline)?;
            let credentials = parse_credentials(Provider::Claude, &value, now_seconds())?;
            fetch(Provider::Claude, &credentials, usage_endpoint, &deadline.agent()?)
        }
        result => result,
    }
}

fn auth_changed(before: &Value, after: &Value) -> bool {
    ["accessToken", "refreshToken", "clientId"]
        .iter()
        .any(|key| before["claudeAiOauth"][key] != after["claudeAiOauth"][key])
}

fn storage_error() -> UsageError {
    UsageError::new("credential_storage", "Unable to update the saved Claude login. Try again.")
}

fn busy_error() -> UsageError {
    UsageError::new("credentials_busy", "Claude is updating its login. Try again shortly.")
}

fn renew(
    path: &Path,
    previous: &Value,
    endpoint: &str,
    deadline: &Deadline,
) -> Result<Value, UsageError> {
    let directory = path.parent().ok_or_else(storage_error)?;
    let directory = fs::canonicalize(directory).map_err(|_| storage_error())?;
    // Claude Code uses proper-lockfile mkdir locks in this order. Keeping the
    // entire refresh under its 60s stale threshold avoids a second token rotation.
    let refresh_lock = Lock::acquire(directory.join(".oauth_refresh.lock"), 60, deadline)?;
    let mut legacy_path = directory.as_os_str().to_owned();
    legacy_path.push(".lock");
    let legacy_lock = Lock::acquire(PathBuf::from(legacy_path), 60, deadline)?;
    // Obtain storage access before consuming a rotating refresh token. The POST
    // is capped below this lock's 15s stale threshold, with time left for saving.
    let storage_lock = Lock::acquire(directory.join(".storage-write.lock"), 15, deadline)?;
    let current = read_credential_file(Provider::Claude, path)?;
    if auth_changed(previous, &current) {
        return Ok(current);
    }
    let oauth = &current["claudeAiOauth"];
    let refresh_token =
        nonempty(&oauth["refreshToken"]).ok_or_else(|| UsageError::auth(Provider::Claude))?;
    let mut body = serde_json::json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": nonempty(&oauth["clientId"]).unwrap_or(CLIENT_ID),
    });
    if let Some(scopes) = oauth["scopes"].as_array() {
        let scopes: Vec<_> = scopes.iter().filter_map(nonempty).collect();
        if !scopes.is_empty() {
            body["scope"] = scopes.join(" ").into();
        }
    }
    let pending = PendingSave::new(path)?;
    let request_timeout = deadline
        .remaining()?
        .checked_sub(Duration::from_millis(500))
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| UsageError::new("timeout", "The usage request timed out."))?
        .min(Duration::from_secs(10));
    refresh_lock.check()?;
    legacy_lock.check()?;
    storage_lock.check()?;
    let mut response =
        agent(request_timeout).post(endpoint).send_json(&body).map_err(network_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let mut error = match status {
            400 | 401 | 403 => UsageError::auth(Provider::Claude),
            429 => {
                UsageError::new("rate_limited", "Claude login renewal is temporarily rate limited.")
            }
            500..=599 => UsageError::new(
                "service_unavailable",
                "The Claude sign-in service is temporarily unavailable.",
            ),
            _ => UsageError::new("http_error", "Unable to renew the Claude login."),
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
    let refreshed: Value =
        serde_json::from_slice(&bytes).map_err(|_| UsageError::invalid_response())?;
    let access = nonempty(&refreshed["access_token"]).ok_or_else(UsageError::invalid_response)?;
    let expires = refreshed["expires_in"]
        .as_u64()
        .filter(|v| *v > 0)
        .and_then(|v| now_seconds().checked_add(v))
        .and_then(|v| v.checked_mul(1000))
        .ok_or_else(UsageError::invalid_response)?;
    let refresh = match refreshed.get("refresh_token") {
        None => refresh_token,
        Some(value) => nonempty(value).ok_or_else(UsageError::invalid_response)?,
    };

    // The storage lock also protects unrelated CLI credential updates. Never
    // restore an old account or overwrite a newer login after the HTTP request.
    let mut latest = read_credential_file(Provider::Claude, path)?;
    if auth_changed(&current, &latest) {
        return Ok(latest);
    }
    refresh_lock.check()?;
    legacy_lock.check()?;
    storage_lock.check()?;
    let saved = latest["claudeAiOauth"].as_object_mut().ok_or_else(storage_error)?;
    saved.insert("accessToken".into(), access.into());
    saved.insert("refreshToken".into(), refresh.into());
    saved.insert("expiresAt".into(), expires.into());
    if let Some(scope) = refreshed["scope"].as_str() {
        saved.insert("scopes".into(), scope.split_whitespace().collect::<Vec<_>>().into());
    }
    if let Some(expires) = refreshed["refresh_token_expires_in"]
        .as_u64()
        .and_then(|v| now_seconds().checked_add(v))
        .and_then(|v| v.checked_mul(1000))
    {
        saved.insert("refreshTokenExpiresAt".into(), expires.into());
    }
    pending.save(&latest)?;
    Ok(latest)
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty())
}

struct Lock {
    path: PathBuf,
    identity: (u64, u64),
}

impl Lock {
    fn acquire(path: PathBuf, stale_seconds: u64, deadline: &Deadline) -> Result<Self, UsageError> {
        loop {
            let remaining = deadline.remaining().map_err(|_| busy_error())?;
            match fs::create_dir(&path) {
                Ok(()) => {
                    let metadata = fs::metadata(&path).map_err(|_| storage_error())?;
                    return Ok(Self { path, identity: (metadata.dev(), metadata.ino()) });
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    // Match proper-lockfile's stale-directory recovery after a crash.
                    if let Ok(metadata) = fs::symlink_metadata(&path) {
                        let stale = metadata.is_dir()
                            && metadata
                                .modified()
                                .ok()
                                .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
                                .is_some_and(|age| age > Duration::from_secs(stale_seconds));
                        // Recheck in case another process replaced or renewed it.
                        if stale
                            && fs::symlink_metadata(&path).ok().is_some_and(|current| {
                                current.dev() == metadata.dev()
                                    && current.ino() == metadata.ino()
                                    && current.modified().ok() == metadata.modified().ok()
                            })
                        {
                            let _ = fs::remove_dir(&path);
                        }
                    }
                    thread::sleep(remaining.min(Duration::from_millis(50)));
                }
                Err(_) => return Err(storage_error()),
            }
        }
    }

    fn check(&self) -> Result<(), UsageError> {
        if fs::metadata(&self.path)
            .ok()
            .is_some_and(|metadata| (metadata.dev(), metadata.ino()) == self.identity)
        {
            Ok(())
        } else {
            Err(busy_error())
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = fs::remove_dir(&self.path);
        }
    }
}

struct PendingSave {
    target: PathBuf,
    temporary: PathBuf,
    file: File,
}

impl PendingSave {
    fn new(path: &Path) -> Result<Self, UsageError> {
        // Keep existing symlinks intact and check write access before rotation.
        let target = fs::canonicalize(path).map_err(|_| storage_error())?;
        let suffix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let temporary =
            target.with_file_name(format!(".credentials.ai-meter-{}-{suffix}", std::process::id()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|_| storage_error())?;
        Ok(Self { target, temporary, file })
    }

    fn save(mut self, value: &Value) -> Result<(), UsageError> {
        serde_json::to_writer(&mut self.file, value).map_err(|_| storage_error())?;
        self.file.flush().and_then(|()| self.file.sync_all()).map_err(|_| storage_error())?;
        fs::rename(&self.temporary, &self.target).map_err(|_| storage_error())
    }
}

impl Drop for PendingSave {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

#[cfg(test)]
mod tests;
