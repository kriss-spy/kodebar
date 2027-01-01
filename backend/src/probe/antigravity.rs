//! Native Antigravity quota summary Probe. Shared credentials remain read-only.
//!
//! Protocol reference: CodexBar's AntigravityRemoteUsageFetcher and
//! AntigravityQuotaSummaryParser. Do not use Gemini CLI's retired quota route.
use super::ProbeError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value as BusValue};

const BASE: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPayload {
    #[serde(rename = "type")]
    kind: String,
    usage_percentage: f64,
    quota_groups: Vec<QuotaGroup>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct QuotaGroup {
    label: String,
    windows: BTreeMap<String, QuotaWindow>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
struct QuotaWindow {
    label: String,
    usage_percent: f64,
    reset_at: Option<String>,
}

impl AntigravityPayload {
    pub fn empty() -> Self {
        Self {
            kind: "quota-based".into(),
            usage_percentage: 0.0,
            quota_groups: vec![],
        }
    }
}

pub trait AntigravityClient {
    fn post(
        &self,
        method: &str,
        token: &str,
        account_track: Option<&str>,
        body: &Value,
    ) -> Result<Value, ProbeError>;
}

pub struct ReqwestAntigravityClient(reqwest::blocking::Client);

impl ReqwestAntigravityClient {
    pub fn new() -> Result<Self, ProbeError> {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        };
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            // Older Hub versions can omit Gemini quota windows from the summary.
            .user_agent(format!("antigravity/hub/2.24.0 linux/{arch}"))
            .build()
            .map(Self)
            .map_err(|_| ProbeError::Io("failed to build Antigravity HTTP client".into()))
    }
}

fn response(response: reqwest::blocking::Response) -> Result<Value, ProbeError> {
    match response.status().as_u16() {
        200 => response
            .json()
            .map_err(|_| ProbeError::Parse("invalid Antigravity response".into())),
        401 => Err(ProbeError::InvalidCredentials(
            "Antigravity session expired; sign in with agy".into(),
        )),
        403 => Err(ProbeError::Unsupported(
            "Antigravity quota access denied; check your account eligibility in Antigravity".into(),
        )),
        429 => Err(ProbeError::RateLimited),
        status => Err(ProbeError::Http {
            status,
            body: String::new(),
        }),
    }
}

impl AntigravityClient for ReqwestAntigravityClient {
    fn post(
        &self,
        method: &str,
        token: &str,
        account_track: Option<&str>,
        body: &Value,
    ) -> Result<Value, ProbeError> {
        let mut request = self
            .0
            .post(format!("{BASE}{method}"))
            .bearer_auth(token)
            .json(body);
        if let Some(track) = account_track {
            request = request.header("X-Aicode-Account-Track", track);
        }
        response(
            super::transport::send_read(request)
                .map_err(|_| ProbeError::Io("Antigravity quota request failed".into()))?,
        )
    }
}

type KeyringItems = (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>);

#[derive(Debug, Clone)]
struct LoadedCredentials {
    value: Value,
    unified: bool,
}

impl LoadedCredentials {
    fn is_unified(&self) -> bool {
        self.unified
            || self
                .value
                .get("unified")
                .and_then(Value::as_bool)
                .unwrap_or(false)
    }
}

fn find_session(
    mut search: impl FnMut(&str) -> Result<KeyringItems, ProbeError>,
) -> Result<Option<(Vec<OwnedObjectPath>, bool)>, ProbeError> {
    // Check legacy first, then unified; unified sessions require X-Aicode-Account-Track.
    for (username, unified) in [("antigravity", false), ("antigravity-unified", true)] {
        let (unlocked, locked) = search(username)?;
        if !locked.is_empty() {
            return Err(ProbeError::Io(
                "Antigravity keyring is locked; unlock your desktop wallet".into(),
            ));
        }
        if !unlocked.is_empty() {
            return Ok(Some((unlocked, unified)));
        }
    }
    Ok(None)
}

/// Read only unlocked items. Never prompt, unlock, or change the user's keyring.
fn keyring_credentials() -> Result<Option<LoadedCredentials>, ProbeError> {
    let connection = zbus::blocking::Connection::session().map_err(|_| {
        ProbeError::KeyringUnavailable("could not reach Antigravity keyring".into())
    })?;
    let service = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.secrets",
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
    )
    .map_err(|_| ProbeError::KeyringUnavailable("could not access Antigravity keyring".into()))?;
    let Some((unlocked, unified)) = find_session(|username| {
        let attrs = HashMap::from([("service", "gemini"), ("username", username)]);
        service.call("SearchItems", &(attrs,)).map_err(|_| {
            ProbeError::KeyringUnavailable("could not search Antigravity keyring".into())
        })
    })?
    else {
        return Ok(None);
    };
    if unlocked.len() != 1 {
        return Err(ProbeError::Io(
            "multiple Antigravity keyring sessions found; select an account in agy".into(),
        ));
    }
    let (_, session): (OwnedValue, OwnedObjectPath) = service
        .call("OpenSession", &("plain", BusValue::from("")))
        .map_err(|_| ProbeError::Io("could not open Antigravity keyring session".into()))?;
    let result = (|| {
        let item = zbus::blocking::Proxy::new(
            &connection,
            "org.freedesktop.secrets",
            unlocked[0].as_str(),
            "org.freedesktop.Secret.Item",
        )
        .map_err(|_| ProbeError::Io("could not read Antigravity keyring item".into()))?;
        let (_, _, bytes, _): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) = item
            .call("GetSecret", &(&session,))
            .map_err(|_| ProbeError::Io("could not read Antigravity keyring secret".into()))?;
        serde_json::from_slice(&bytes)
            .map(|value| Some(LoadedCredentials { value, unified }))
            .map_err(|_| ProbeError::Parse("invalid Antigravity keyring credentials".into()))
    })();
    if let Ok(proxy) = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.secrets",
        session.as_str(),
        "org.freedesktop.Secret.Session",
    ) {
        let _: Result<(), _> = proxy.call("Close", &());
    }
    result
}

fn file_credentials(home: &Path) -> Result<LoadedCredentials, ProbeError> {
    let dir = home.join(".gemini/antigravity-cli");
    for (filename, unified) in [
        ("antigravity-oauth-token", false),
        ("antigravity-oauth-token-unified", true),
    ] {
        let path = dir.join(filename);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let value = serde_json::from_slice(&bytes)
                    .map_err(|_| ProbeError::Parse("invalid Antigravity CLI token file".into()))?;
                return Ok(LoadedCredentials { value, unified });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                return Err(ProbeError::Io(
                    "could not read Antigravity CLI token file".into(),
                ));
            }
        }
    }
    Err(ProbeError::NoCredentials(
        "sign in with agy to configure Antigravity".into(),
    ))
}

const AGY_STRIP_ENV: &[&str] = &[
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "AGY_ACP_FORCE_FILE_TOKEN_STORAGE",
    "ANTIGRAVITY_APP_DATA_DIR",
    "GEMINI_HOME",
];

fn load_credentials() -> Result<LoadedCredentials, ProbeError> {
    match keyring_credentials() {
        Ok(Some(credentials)) => Ok(credentials),
        result @ (Ok(None) | Err(ProbeError::KeyringUnavailable(_))) => {
            let home = std::env::var_os("HOME")
                .ok_or_else(|| ProbeError::NoCredentials("HOME is not set".into()))?;
            match (file_credentials(Path::new(&home)), result) {
                (Err(ProbeError::NoCredentials(_)), Err(error)) => Err(error),
                (file, _) => file,
            }
        }
        Err(error) => Err(error),
    }
}

pub fn run<C: AntigravityClient>(client: &C) -> Result<AntigravityPayload, ProbeError> {
    let Some(agy_bin) = super::cli::find_agy() else {
        return Err(ProbeError::NoCredentials("agy CLI is not installed".into()));
    };
    probe(client, load_credentials, || {
        super::cli::run_refresh(
            &agy_bin,
            &["models"],
            AGY_STRIP_ENV,
            super::cli::CLI_REFRESH_TIMEOUT,
        )
    })
}

fn account_track(credentials: &LoadedCredentials) -> Option<&str> {
    if !credentials.is_unified() {
        return None;
    }
    match credentials
        .value
        .get("auth_method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("consumer") => Some("consumer"),
        Some("enterprise") | Some("business_licensed_enterprise") => {
            Some("business_licensed_enterprise")
        }
        Some("paygo") | Some("business_agent_platform_paygo") => {
            Some("business_agent_platform_paygo")
        }
        Some(other) => Some(other),
    }
}

fn extract_access_token(credentials: &LoadedCredentials) -> (Option<String>, bool) {
    let token = credentials.value.get("token").unwrap_or(&credentials.value);
    let access = token
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let expiry = token
        .get("expiry")
        .and_then(Value::as_str)
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|v| v.timestamp_millis())
        .or_else(|| token.get("expiry_date").and_then(Value::as_i64));
    let expired = expiry.is_some_and(|ms| ms <= chrono::Utc::now().timestamp_millis() + 60_000);
    (access, expired)
}

fn probe<C: AntigravityClient>(
    client: &C,
    mut load: impl FnMut() -> Result<LoadedCredentials, ProbeError>,
    mut refresh_cli: impl FnMut() -> Result<(), ProbeError>,
) -> Result<AntigravityPayload, ProbeError> {
    let mut credentials = load()?;
    let (mut access, mut expired) = extract_access_token(&credentials);
    let mut refreshed = false;
    if access.is_none() || expired {
        refresh_cli()?;
        refreshed = true;
        credentials = load()?;
        (access, expired) = extract_access_token(&credentials);
    }
    let access = match access {
        Some(token) if !expired => token,
        _ => {
            return Err(ProbeError::InvalidCredentials(
                "Antigravity session expired; sign in with agy".into(),
            ));
        }
    };
    let track = account_track(&credentials);
    match probe_with_token(client, &access, track) {
        Err(ProbeError::InvalidCredentials(_)) if !refreshed => {
            refresh_cli()?;
            let credentials = load()?;
            let (access, expired) = extract_access_token(&credentials);
            let access = match access {
                Some(token) if !expired => token,
                _ => {
                    return Err(ProbeError::InvalidCredentials(
                        "Antigravity session expired; sign in with agy".into(),
                    ));
                }
            };
            let track = account_track(&credentials);
            probe_with_token(client, &access, track)
        }
        result => result,
    }
}

fn probe_with_token<C: AntigravityClient>(
    client: &C,
    access: &str,
    account_track: Option<&str>,
) -> Result<AntigravityPayload, ProbeError> {
    let setup = client.post(
        "loadCodeAssist",
        access,
        account_track,
        &json!({"metadata": {
            "ideType": "ANTIGRAVITY", "platform": "PLATFORM_UNSPECIFIED", "pluginType": "GEMINI"
        }}),
    )?;
    let project = setup
        .get("cloudaicompanionProject")
        .and_then(|v| v.as_str().or_else(|| v.get("id").and_then(Value::as_str)));
    let rejected_client = project.is_none()
        && setup.get("currentTier").is_none_or(Value::is_null)
        && setup
            .get("ineligibleTiers")
            .and_then(Value::as_array)
            .is_some_and(|tiers| {
                tiers.iter().any(|tier| {
                    tier.get("reasonCode").and_then(Value::as_str)
                        == Some("GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT")
                })
            });
    if rejected_client {
        return Err(ProbeError::Unsupported(
            "Google does not allow quota access with this Antigravity client.".into(),
        ));
    }
    let body = project
        .map(|p| json!({"project": p}))
        .unwrap_or_else(|| json!({}));
    let summary = client.post("retrieveUserQuotaSummary", access, account_track, &body)?;
    parse_summary(&summary)
}

fn parse_summary(value: &Value) -> Result<AntigravityPayload, ProbeError> {
    let root = value
        .get("response")
        .or_else(|| value.get("summary"))
        .unwrap_or(value);
    let groups = root
        .get("groups")
        .and_then(Value::as_array)
        .ok_or_else(|| ProbeError::Parse("Antigravity response has no quota groups".into()))?;
    let mut payload = AntigravityPayload::empty();
    for group in groups {
        let label = group
            .get("displayName")
            .or_else(|| group.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("Quota");
        let mut windows = BTreeMap::new();
        for bucket in group
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = bucket
                .get("bucketId")
                .or_else(|| bucket.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let fraction = bucket
                .get("remainingFraction")
                .or_else(|| bucket.pointer("/remaining/remainingFraction"))
                .or_else(|| {
                    if bucket.pointer("/remaining/case").and_then(Value::as_str)
                        == Some("remainingFraction")
                    {
                        bucket.pointer("/remaining/value")
                    } else {
                        None
                    }
                })
                .and_then(Value::as_f64);
            let Some(fraction) = fraction.filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
            else {
                continue;
            };
            let usage_percent = (1.0 - fraction) * 100.0;
            payload.usage_percentage = payload.usage_percentage.max(usage_percent);
            let window = QuotaWindow {
                label: bucket
                    .get("displayName")
                    .or_else(|| bucket.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .into(),
                usage_percent,
                reset_at: bucket
                    .get("resetTime")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            // Never let a duplicate bucket conceal the more exhausted window.
            if windows
                .get(id)
                .is_none_or(|prior: &QuotaWindow| prior.usage_percent < usage_percent)
            {
                windows.insert(id.into(), window);
            }
        }
        if !windows.is_empty() {
            payload.quota_groups.push(QuotaGroup {
                label: label.into(),
                windows,
            });
        }
    }
    if payload.quota_groups.is_empty() {
        return Err(ProbeError::Parse(
            "Antigravity returned no measured quota windows".into(),
        ));
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn prefers_quota_compatible_session_and_supports_unified_wallets() {
        for (expected, expected_unified) in [("antigravity", false), ("antigravity-unified", true)]
        {
            let (items, unified) = find_session(|username| {
                if username == expected {
                    Ok((vec![OwnedObjectPath::try_from("/session").unwrap()], vec![]))
                } else {
                    assert_eq!(username, "antigravity");
                    Ok((vec![], vec![]))
                }
            })
            .unwrap()
            .unwrap();
            assert_eq!(items[0].as_str(), "/session");
            assert_eq!(unified, expected_unified);
        }
    }

    fn summary() -> Value {
        json!({"groups": [{"displayName": "Gemini", "buckets": [
            {"bucketId": "session", "displayName": "5-hour", "remainingFraction": 0.75,
             "resetTime": "2026-11-27T18:00:00Z"},
            {"bucketId": "weekly", "displayName": "Weekly", "remaining": {
                "case": "remainingFraction", "value": 0.2}},
            {"bucketId": "disabled", "remainingFraction": 0.0, "disabled": true},
            {"bucketId": "unknown"}, {"bucketId": "invalid", "remainingFraction": 2.0}
        ]}]})
    }

    #[test]
    fn parses_measured_groups_and_uses_worst_window() {
        for body in [
            summary(),
            json!({"response": summary()}),
            json!({"summary": summary()}),
        ] {
            let payload = parse_summary(&body).unwrap();
            assert!((payload.usage_percentage - 80.0).abs() < 0.001);
            let windows = &payload.quota_groups[0].windows;
            assert_eq!(windows.len(), 2);
            assert_eq!(
                windows["session"].reset_at.as_deref(),
                Some("2026-11-27T18:00:00Z")
            );
            let encoded = serde_json::to_value(&payload).unwrap();
            assert_eq!(encoded["type"], "quota-based");
            assert!(encoded.get("quotaGroups").is_some());
        }
    }

    #[test]
    fn unknown_quota_is_never_reported_as_full() {
        for value in [
            json!({}),
            json!({"groups": []}),
            json!({"groups": [{"buckets": [
                {"bucketId": "unknown"}, {"bucketId": "disabled", "remainingFraction": 1.0, "disabled": true}
            ]}]}),
        ] {
            assert!(parse_summary(&value).is_err());
        }
    }

    struct MockCall {
        method: String,
        credential: String,
        track: Option<String>,
        body: Value,
    }

    struct Mock {
        replies: RefCell<VecDeque<Result<Value, ProbeError>>>,
        calls: RefCell<Vec<MockCall>>,
    }

    impl AntigravityClient for Mock {
        fn post(
            &self,
            method: &str,
            token: &str,
            account_track: Option<&str>,
            body: &Value,
        ) -> Result<Value, ProbeError> {
            self.calls.borrow_mut().push(MockCall {
                method: method.into(),
                credential: token.into(),
                track: account_track.map(str::to_owned),
                body: body.clone(),
            });
            self.replies
                .borrow_mut()
                .pop_front()
                .expect("unexpected request")
        }
    }

    #[test]
    fn refreshes_expired_session_via_cli_and_reloads_credentials() {
        let mut loads = VecDeque::from([
            LoadedCredentials {
                value: json!({"token": {"access_token": "expired-test", "expiry": "2020-01-01T00:00:00Z"}}),
                unified: false,
            },
            LoadedCredentials {
                value: json!({"token": {"access_token": "fresh-test", "expiry": "2099-01-01T00:00:00Z"}}),
                unified: false,
            },
        ]);
        let mut refreshes = 0;
        let client = Mock {
            replies: RefCell::new(VecDeque::from([
                Ok(json!({"cloudaicompanionProject": {"id": "test-project"}})),
                Ok(summary()),
            ])),
            calls: RefCell::new(vec![]),
        };
        probe(
            &client,
            || Ok(loads.pop_front().unwrap()),
            || {
                refreshes += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(refreshes, 1);
        let calls = client.calls.borrow();
        assert_eq!(calls[0].method, "loadCodeAssist");
        assert_eq!(calls[0].credential, "fresh-test");
        assert_eq!(calls[0].track, None);
        assert_eq!(calls[1].method, "retrieveUserQuotaSummary");
        assert_eq!(calls[1].track, None);
        assert_eq!(calls[1].body, json!({"project": "test-project"}));
    }

    #[test]
    fn unified_session_refreshes_via_cli_and_sends_account_track_header() {
        let mut loads = VecDeque::from([
            LoadedCredentials {
                value: json!({
                    "token": {"access_token": "expired-test", "expiry": "2020-01-01T00:00:00Z"},
                    "auth_method": "consumer",
                    "unified": true
                }),
                unified: true,
            },
            LoadedCredentials {
                value: json!({
                    "token": {"access_token": "fresh-unified", "expiry": "2099-01-01T00:00:00Z"},
                    "auth_method": "consumer",
                    "unified": true
                }),
                unified: true,
            },
        ]);
        let mut refreshes = 0;
        let client = Mock {
            replies: RefCell::new(VecDeque::from([
                Ok(json!({"cloudaicompanionProject": "aicode-consumers"})),
                Ok(summary()),
            ])),
            calls: RefCell::new(vec![]),
        };
        probe(
            &client,
            || Ok(loads.pop_front().unwrap()),
            || {
                refreshes += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(refreshes, 1);
        let calls = client.calls.borrow();
        assert_eq!(calls[0].method, "loadCodeAssist");
        assert_eq!(calls[0].credential, "fresh-unified");
        assert_eq!(calls[0].track.as_deref(), Some("consumer"));
        assert_eq!(calls[1].method, "retrieveUserQuotaSummary");
        assert_eq!(calls[1].track.as_deref(), Some("consumer"));
        assert_eq!(calls[1].body, json!({"project": "aicode-consumers"}));
    }

    #[test]
    fn client_ineligibility_does_not_trigger_refresh_or_sign_in() {
        let client = Mock {
            replies: RefCell::new(VecDeque::from([Ok(json!({
                "ineligibleTiers": [{"reasonCode": "GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT"}]
            }))])),
            calls: RefCell::new(vec![]),
        };
        let mut refreshes = 0;
        let result = probe(
            &client,
            || {
                Ok(LoadedCredentials {
                    value: json!({"access_token": "test"}),
                    unified: false,
                })
            },
            || {
                refreshes += 1;
                Ok(())
            },
        );
        assert!(matches!(result, Err(ProbeError::Unsupported(_))));
        assert_eq!(refreshes, 0);
        assert_eq!(client.calls.borrow().len(), 1);
    }

    #[test]
    fn retries_rejected_access_token_once_via_cli_and_propagates_rate_limit() {
        let client = Mock {
            replies: RefCell::new(VecDeque::from([
                Err(ProbeError::InvalidCredentials("expired".into())),
                Ok(json!({})),
                Err(ProbeError::RateLimited),
            ])),
            calls: RefCell::new(vec![]),
        };
        let mut refreshes = 0;
        let result = probe(
            &client,
            || {
                Ok(LoadedCredentials {
                    value: json!({"token": {"access_token": "test"}}),
                    unified: false,
                })
            },
            || {
                refreshes += 1;
                Ok(())
            },
        );
        assert!(matches!(result, Err(ProbeError::RateLimited)));
        assert_eq!(refreshes, 1);
    }

    #[test]
    fn reads_cli_file_and_distinguishes_missing_from_malformed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            file_credentials(dir.path()),
            Err(ProbeError::NoCredentials(_))
        ));
        let folder = dir.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("antigravity-oauth-token");
        std::fs::write(&file, "invalid").unwrap();
        assert!(matches!(
            file_credentials(dir.path()),
            Err(ProbeError::Parse(_))
        ));
        std::fs::write(&file, r#"{"token":{"access_token":"test"}}"#).unwrap();
        let loaded = file_credentials(dir.path()).unwrap();
        assert_eq!(loaded.value["token"]["access_token"], "test");
        assert!(!loaded.is_unified());
    }

    #[test]
    fn reads_unified_cli_token_file_when_legacy_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("antigravity-oauth-token-unified");
        std::fs::write(
            &file,
            r#"{"token":{"access_token":"unified-test"},"auth_method":"consumer","unified":true}"#,
        )
        .unwrap();
        let creds = file_credentials(dir.path()).unwrap();
        assert_eq!(creds.value["token"]["access_token"], "unified-test");
        assert!(creds.is_unified());
        assert_eq!(account_track(&creds), Some("consumer"));
    }
}
