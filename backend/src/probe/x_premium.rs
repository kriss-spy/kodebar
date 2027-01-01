//! Shared X subscription usage through the Grok CLI billing API.
use std::collections::BTreeMap;
use std::path::PathBuf;

use super::ProbeError;
use chrono::DateTime;
use serde::{Deserialize, Serialize};

const USAGE_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XPremiumPayload {
    #[serde(rename = "type")]
    kind: String,
    windows: BTreeMap<String, Window>,
    products: Vec<Product>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    usage_percent: f64,
    reset_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product {
    product: String,
    usage_percent: f64,
}

impl XPremiumPayload {
    pub fn empty() -> Self {
        Self {
            kind: "quota-based".into(),
            windows: BTreeMap::new(),
            products: vec![],
        }
    }
}

#[derive(Deserialize)]
struct Billing {
    config: Credits,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credits {
    credit_usage_percent: f64,
    current_period: Period,
    #[serde(default)]
    product_usage: Vec<Product>,
}
#[derive(Deserialize)]
struct Period {
    start: String,
    end: String,
    #[serde(rename = "type")]
    kind: String,
}

pub fn parse_usage(body: &str) -> Result<XPremiumPayload, ProbeError> {
    let invalid = || ProbeError::Parse("X Premium billing response is invalid".into());
    let billing: Billing = serde_json::from_str(body).map_err(|_| invalid())?;
    let config = billing.config;
    let start =
        DateTime::parse_from_rfc3339(&config.current_period.start).map_err(|_| invalid())?;
    let end = DateTime::parse_from_rfc3339(&config.current_period.end).map_err(|_| invalid())?;
    if config.current_period.kind != "USAGE_PERIOD_TYPE_WEEKLY"
        || end <= start
        || !config.credit_usage_percent.is_finite()
        || config.credit_usage_percent < 0.0
    {
        return Err(invalid());
    }
    let mut payload = XPremiumPayload::empty();
    payload.windows.insert(
        "weekly".into(),
        Window {
            usage_percent: config.credit_usage_percent.min(100.0),
            reset_at: config.current_period.end,
        },
    );
    // Breakdown entries are shares of the same quota, never separate limits.
    let mut seen = std::collections::BTreeSet::new();
    let valid = config.product_usage.iter().all(|p| {
        p.usage_percent.is_finite() && p.usage_percent >= 0.0 && seen.insert(p.product.clone())
    });
    let sum: f64 = config.product_usage.iter().map(|p| p.usage_percent).sum();
    if valid && (sum - config.credit_usage_percent).abs() <= 1.0 {
        payload.products = config
            .product_usage
            .into_iter()
            .map(|mut p| {
                p.product = match p.product.as_str() {
                    "GrokBot" => "grok-bot",
                    "GrokChat" => "grok-chat",
                    "Cursor" => "cursor",
                    other => other,
                }
                .to_owned();
                p
            })
            .collect();
    }
    Ok(payload)
}

fn auth_path() -> Result<PathBuf, ProbeError> {
    let root = std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".grok"))
        })
        .ok_or_else(|| ProbeError::Io("cannot locate Grok credentials".into()))?;
    Ok(root.join("auth.json"))
}

#[derive(Deserialize)]
struct Credentials {
    key: String,
    expires_at: Option<String>,
}

struct TokenState {
    token: String,
    expired: bool,
}

fn read_token_state(path: &std::path::Path) -> Result<TokenState, ProbeError> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ProbeError::NoCredentials("Run grok login to connect X Premium".into())
        } else {
            ProbeError::Io("cannot inspect Grok credentials".into())
        }
    })?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
        return Err(ProbeError::Io(
            "Grok auth.json must have 0600 permissions".into(),
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|_| ProbeError::Io("cannot read Grok credentials".into()))?;
    let mut entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(&text)
        .map_err(|_| ProbeError::Parse("invalid Grok credential file".into()))?;
    entries.retain(|scope, _| scope.starts_with("https://auth.x.ai::"));
    if entries.len() != 1 {
        return Err(ProbeError::InvalidCredentials(
            "Grok login must contain one OIDC account; run grok login".into(),
        ));
    }
    let credentials: Credentials = serde_json::from_value(entries.into_values().next().unwrap())
        .map_err(|_| ProbeError::Parse("invalid Grok login credentials".into()))?;
    if credentials.key.trim().is_empty() {
        return Err(ProbeError::InvalidCredentials(
            "Grok access token is empty; run grok login".into(),
        ));
    }
    let expired = match credentials.expires_at {
        Some(expiry) => {
            let expiry = DateTime::parse_from_rfc3339(&expiry)
                .map_err(|_| ProbeError::Parse("invalid Grok token expiry".into()))?;
            expiry <= chrono::Utc::now() + chrono::Duration::seconds(60)
        }
        None => false,
    };
    Ok(TokenState {
        token: credentials.key,
        expired,
    })
}

#[derive(Clone, Debug)]
struct BillingResponse {
    status: u16,
    body: String,
}

trait XPremiumClient {
    fn get_billing(&self, token: &str) -> Result<BillingResponse, ProbeError>;
}

struct ReqwestXPremiumClient(reqwest::blocking::Client);

impl ReqwestXPremiumClient {
    fn new() -> Result<Self, ProbeError> {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map(Self)
            .map_err(|_| ProbeError::Io("cannot create X Premium client".into()))
    }
}

impl XPremiumClient for ReqwestXPremiumClient {
    fn get_billing(&self, token: &str) -> Result<BillingResponse, ProbeError> {
        let response = super::transport::send_read(
            self.0
                .get(USAGE_URL)
                .bearer_auth(token)
                .header("x-xai-token-auth", "xai-grok-cli")
                .header(reqwest::header::ACCEPT, "application/json"),
        )
        .map_err(|_| ProbeError::Io("X Premium billing request failed".into()))?;
        let status = response.status().as_u16();
        let body = if status == 200 {
            response
                .text()
                .map_err(|_| ProbeError::Parse("cannot read X Premium billing response".into()))?
        } else {
            String::new()
        };
        Ok(BillingResponse { status, body })
    }
}

fn probe_with_refresh<C: XPremiumClient>(
    client: &C,
    path: &std::path::Path,
    mut refresh_cli: impl FnMut() -> Result<(), ProbeError>,
) -> Result<XPremiumPayload, ProbeError> {
    let mut state = read_token_state(path)?;
    let mut refreshed = false;
    if state.expired {
        refresh_cli()?;
        refreshed = true;
        state = read_token_state(path)?;
        if state.expired {
            return Err(ProbeError::InvalidCredentials(
                "Grok access token expired; run grok login".into(),
            ));
        }
    }
    let response = client.get_billing(&state.token)?;
    let response = if response.status == 401 && !refreshed {
        refresh_cli()?;
        let fresh = read_token_state(path)?;
        if fresh.expired {
            return Err(ProbeError::InvalidCredentials(
                "Grok access token expired; run grok login".into(),
            ));
        }
        client.get_billing(&fresh.token)?
    } else {
        response
    };
    match response.status {
        200 => parse_usage(&response.body),
        401 => Err(ProbeError::InvalidCredentials(
            "Grok login was rejected; run grok login".into(),
        )),
        403 => Err(ProbeError::Unsupported(
            "Grok billing access denied for this account".into(),
        )),
        429 => Err(ProbeError::RateLimited),
        status => Err(ProbeError::Http {
            status,
            body: String::new(),
        }),
    }
}

pub fn run() -> Result<XPremiumPayload, ProbeError> {
    let Some(grok_bin) = super::cli::find_grok() else {
        return Err(ProbeError::NoCredentials(
            "grok CLI is not installed".into(),
        ));
    };
    let client = ReqwestXPremiumClient::new()?;
    let path = auth_path()?;
    probe_with_refresh(&client, &path, || {
        super::cli::run_refresh(&grok_bin, &["models"], &[], super::cli::CLI_REFRESH_TIMEOUT)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    const FIXTURE: &str = r#"{"config":{"creditUsagePercent":6.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-11-24T12:48:28.973+00:00","end":"2026-12-01T12:48:28.973+00:00"},"productUsage":[{"product":"GrokBot","usagePercent":5},{"product":"GrokChat","usagePercent":1}]}}"#;

    struct MockClient {
        replies: RefCell<VecDeque<BillingResponse>>,
        tokens: RefCell<Vec<String>>,
    }

    impl XPremiumClient for MockClient {
        fn get_billing(&self, token: &str) -> Result<BillingResponse, ProbeError> {
            self.tokens.borrow_mut().push(token.into());
            Ok(self
                .replies
                .borrow_mut()
                .pop_front()
                .expect("unexpected billing request"))
        }
    }

    fn write_auth(path: &std::path::Path, token: &str, expires_at: &str) {
        use std::os::unix::fs::PermissionsExt;
        let contents = format!(
            r#"{{"https://auth.x.ai::test":{{"key":"{token}","expires_at":"{expires_at}"}}}}"#
        );
        std::fs::write(path, contents).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn reads_published_shared_quota_and_product_shares() {
        let payload = parse_usage(FIXTURE).unwrap();
        assert_eq!(payload.windows["weekly"].usage_percent, 6.0);
        assert_eq!(payload.products[0].product, "grok-bot");
        assert_eq!(payload.products[1].usage_percent, 1.0);
    }
    #[test]
    fn missing_quota_is_not_inferred_from_money_or_reset_time() {
        for body in [
            "{}".to_owned(),
            FIXTURE.replace("\"creditUsagePercent\":6.0,", ""),
            FIXTURE.replace("2026-12-01", "2026-11-01"),
        ] {
            assert!(parse_usage(&body).is_err());
        }
    }
    #[test]
    fn unrelated_breakdown_does_not_override_shared_quota() {
        let payload =
            parse_usage(&FIXTURE.replace("\"usagePercent\":5", "\"usagePercent\":50")).unwrap();
        assert_eq!(payload.windows["weekly"].usage_percent, 6.0);
        assert!(payload.products.is_empty());
    }
    #[test]
    fn reads_existing_grok_login_without_writing_it() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("auth.json");
        let contents = r#"{"https://auth.x.ai::test":{"key":"test-token","expires_at":"2099-01-01T00:00:00Z"}}"#;
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let state = read_token_state(&path).unwrap();
        assert_eq!(state.token, "test-token");
        assert!(!state.expired);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_token_state(&path).is_err());
    }

    #[test]
    fn refreshes_expired_token_via_cli_and_re_reads_auth_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("auth.json");
        write_auth(&path, "expired-token", "2020-01-01T00:00:00Z");
        let client = MockClient {
            replies: RefCell::new(VecDeque::from([BillingResponse {
                status: 200,
                body: FIXTURE.into(),
            }])),
            tokens: RefCell::new(vec![]),
        };
        let mut refreshes = 0;
        let payload = probe_with_refresh(&client, &path, || {
            refreshes += 1;
            write_auth(&path, "fresh-token", "2099-01-01T00:00:00Z");
            Ok(())
        })
        .unwrap();
        assert_eq!(refreshes, 1);
        assert_eq!(client.tokens.borrow().as_slice(), ["fresh-token"]);
        assert_eq!(payload.windows["weekly"].usage_percent, 6.0);
    }

    #[test]
    fn retries_401_once_after_cli_refresh() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("auth.json");
        write_auth(&path, "stale-token", "2099-01-01T00:00:00Z");
        let client = MockClient {
            replies: RefCell::new(VecDeque::from([
                BillingResponse {
                    status: 401,
                    body: String::new(),
                },
                BillingResponse {
                    status: 200,
                    body: FIXTURE.into(),
                },
            ])),
            tokens: RefCell::new(vec![]),
        };
        let mut refreshes = 0;
        let payload = probe_with_refresh(&client, &path, || {
            refreshes += 1;
            write_auth(&path, "fresh-token", "2099-01-01T00:00:00Z");
            Ok(())
        })
        .unwrap();
        assert_eq!(refreshes, 1);
        assert_eq!(
            client.tokens.borrow().as_slice(),
            ["stale-token", "fresh-token"]
        );
        assert_eq!(payload.windows["weekly"].usage_percent, 6.0);
    }
}
