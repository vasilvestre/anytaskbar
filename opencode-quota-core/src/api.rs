//! OpenCode Go usage API client.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;

pub const USAGE_URL: &str = "https://opencode.ai/inference/go/v1/usage";
pub const USER_AGENT: &str = "opencode-go-quota/0.1";

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Usage {
    pub rolling: Meter,
    pub weekly: Meter,
    pub monthly: Meter,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    pub status: String,
    pub percent: u8,
    pub resets_at: String,
}

impl Meter {
    /// Used share is capped to 0..=100 for display; the API documents a whole number.
    pub fn used(&self) -> u8 {
        self.percent.min(100)
    }

    pub fn remaining(&self) -> u8 {
        100u8.saturating_sub(self.used())
    }

    pub fn rate_limited(&self) -> bool {
        self.status == "rate-limited"
    }

    pub fn resets_at(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.resets_at)
            .ok()
            .map(|d| d.with_timezone(&Utc))
    }

    /// Seconds until the meter resets. Negative when the reset time has passed.
    pub fn reset_in_secs(&self) -> Option<i64> {
        self.resets_at().map(|at| (at - Utc::now()).num_seconds())
    }
}

#[derive(Deserialize)]
struct Envelope {
    usage: Usage,
}

/// Why a usage request failed. Callers format the text in their own language.
#[derive(Debug, Clone, PartialEq)]
pub enum FetchError {
    /// The request failed.
    Network(String),
    /// Reading the response body failed.
    Body(String),
    /// HTTP 401.
    Refused,
    /// HTTP 403.
    NoSubscription,
    /// Any other HTTP status.
    UnexpectedStatus(u16),
    BadJson(String),
}

/// Fetch the current Go allowance meters. The key must be the personal or service account Go key.
pub fn fetch(key: &str) -> Result<Usage, FetchError> {
    fetch_from(USAGE_URL, key)
}

fn fetch_from(url: &str, key: &str) -> Result<Usage, FetchError> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        // Without this, ureq 3 turns 4xx and 5xx into a transport error and the status
        // variants below would never be returned.
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .header("Authorization", format!("Bearer {key}"))
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|err| FetchError::Network(err.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| FetchError::Body(err.to_string()))?;
    if status != 200 {
        return Err(match status {
            401 => FetchError::Refused,
            403 => FetchError::NoSubscription,
            code => FetchError::UnexpectedStatus(code),
        });
    }
    let envelope: Envelope =
        serde_json::from_str(&body).map_err(|err| FetchError::BadJson(err.to_string()))?;
    Ok(envelope.usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    const OK_BODY: &str = r#"{"usage":{
        "rolling":{"status":"ok","percent":12,"resetsAt":"2026-12-21T23:49:34.000Z"},
        "weekly":{"status":"ok","percent":63,"resetsAt":"2026-12-28T12:00:00.000Z"},
        "monthly":{"status":"rate-limited","percent":120,"resetsAt":"2027-01-01T00:00:00.000Z"}
    }}"#;

    /// Serves one HTTP response on localhost and returns the request URL.
    fn serve_once(status: u16, body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        });
        format!("http://{addr}/usage")
    }

    #[test]
    fn parses_a_successful_response() {
        let url = serve_once(200, OK_BODY);
        let usage = fetch_from(&url, "key").unwrap();
        assert_eq!(usage.rolling.used(), 12);
        assert_eq!(usage.weekly.used(), 63);
        assert_eq!(usage.monthly.used(), 100);
        assert!(usage.monthly.rate_limited());
        assert!(!usage.rolling.rate_limited());
        assert!(usage.rolling.resets_at().is_some());
    }

    #[test]
    fn maps_http_statuses_to_error_variants() {
        assert_eq!(
            fetch_from(&serve_once(401, r#"{"type":"error"}"#), "key"),
            Err(FetchError::Refused)
        );
        assert_eq!(
            fetch_from(&serve_once(403, r#"{"type":"error"}"#), "key"),
            Err(FetchError::NoSubscription)
        );
        assert_eq!(
            fetch_from(&serve_once(500, "{}"), "key"),
            Err(FetchError::UnexpectedStatus(500))
        );
    }

    #[test]
    fn reports_bad_json_and_network_errors() {
        assert!(matches!(
            fetch_from(&serve_once(200, "not json"), "key"),
            Err(FetchError::BadJson(_))
        ));
        let url = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            format!("http://{addr}/usage")
        };
        assert!(matches!(
            fetch_from(&url, "key"),
            Err(FetchError::Network(_))
        ));
    }

    #[test]
    fn used_is_capped_at_hundred() {
        let meter = Meter {
            status: "ok".into(),
            percent: 120,
            resets_at: String::new(),
        };
        assert_eq!(meter.used(), 100);
        assert_eq!(meter.remaining(), 0);
    }

    #[test]
    fn rate_limited_matches_the_status_string() {
        let mut meter = Meter {
            status: "rate-limited".into(),
            percent: 100,
            resets_at: String::new(),
        };
        assert!(meter.rate_limited());
        meter.status = "ok".into();
        assert!(!meter.rate_limited());
    }

    #[test]
    fn reset_in_secs_follows_the_reset_time() {
        let future = Meter {
            status: "ok".into(),
            percent: 1,
            resets_at: (Utc::now() + chrono::Duration::seconds(60)).to_rfc3339(),
        };
        let secs = future.reset_in_secs().unwrap();
        assert!((55..=61).contains(&secs), "unexpected reset delay: {secs}");
        let past = Meter {
            status: "ok".into(),
            percent: 1,
            resets_at: (Utc::now() - chrono::Duration::seconds(60)).to_rfc3339(),
        };
        assert!(past.reset_in_secs().unwrap() < 0);
        assert_eq!(
            Meter {
                status: "ok".into(),
                percent: 1,
                resets_at: String::new()
            }
            .reset_in_secs(),
            None
        );
    }
}
