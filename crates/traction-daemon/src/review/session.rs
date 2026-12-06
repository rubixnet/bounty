//! Review sessions (spec Q13, addition 4): a one-time 128-bit code, asked for
//! over the bus with the bearer token, is redeemed once (within
//! [`REVIEW_CODE_TTL`]) for a session cookie valid [`REVIEW_SESSION_TTL`].
//!
//! Only secrets and expiry times are held, never frames. Both lists are
//! capped, oldest dropped first, and expired entries are pruned on every
//! call. Secrets are compared in constant time.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;

/// How long a one-time code may wait to be redeemed.
pub const REVIEW_CODE_TTL: Duration = Duration::from_secs(60);
/// How long a session cookie stays valid.
pub const REVIEW_SESSION_TTL: Duration = Duration::from_secs(30 * 60);
/// Codes (and sessions) held at once; a new one beyond this drops the
/// oldest.
const MAX_HELD: usize = 8;
/// 128 bits.
const SECRET_LEN: usize = 16;

/// `/submit` session tuning. Production uses the defaults; tests shorten
/// them to see expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReviewSettings {
    /// Test-only override of [`REVIEW_CODE_TTL`].
    pub code_ttl: Duration,
    /// Test-only override of [`REVIEW_SESSION_TTL`].
    pub session_ttl: Duration,
}

impl Default for ReviewSettings {
    fn default() -> Self {
        Self {
            code_ttl: REVIEW_CODE_TTL,
            session_ttl: REVIEW_SESSION_TTL,
        }
    }
}

struct Grant {
    secret: [u8; SECRET_LEN],
    project_id: String,
    expires: Instant,
}

#[derive(Default)]
struct Held {
    codes: Vec<Grant>,
    sessions: Vec<Grant>,
}

/// The one-time codes and live sessions.
pub struct Sessions {
    settings: ReviewSettings,
    held: Mutex<Held>,
}

/// A redeemed code: the cookie value and how long it lives.
#[derive(Debug, PartialEq, Eq)]
pub struct Session {
    pub cookie: String,
    pub max_age: Duration,
}

impl Sessions {
    pub fn new(settings: ReviewSettings) -> Self {
        Self {
            settings,
            held: Mutex::new(Held::default()),
        }
    }

    /// A fresh one-time code (32 lowercase hex) for `project_id`. `None`
    /// when the OS has no randomness to give.
    pub fn issue_code(&self, project_id: &str, now: Instant) -> Option<String> {
        let secret = random()?;
        let mut held = self.lock();
        prune(&mut held.codes, now);
        hold(
            &mut held.codes,
            Grant {
                secret,
                project_id: project_id.to_owned(),
                expires: now + self.settings.code_ttl,
            },
        );
        Some(hex(&secret))
    }

    /// Swaps an unexpired code for a new session; the code is gone after
    /// this, whatever the outcome.
    pub fn redeem(&self, code: &str, now: Instant) -> Option<Session> {
        let presented = parse(code)?;
        let mut held = self.lock();
        prune(&mut held.codes, now);
        let at = held
            .codes
            .iter()
            .position(|g| bool::from(g.secret.ct_eq(&presented)))?;
        let code = held.codes.remove(at);
        let secret = random()?;
        prune(&mut held.sessions, now);
        hold(
            &mut held.sessions,
            Grant {
                secret,
                project_id: code.project_id,
                expires: now + self.settings.session_ttl,
            },
        );
        Some(Session {
            cookie: hex(&secret),
            max_age: self.settings.session_ttl,
        })
    }

    /// The Project of the live session whose cookie value is `cookie`.
    pub fn project(&self, cookie: &str, now: Instant) -> Option<String> {
        let presented = parse(cookie)?;
        let mut held = self.lock();
        prune(&mut held.sessions, now);
        held.sessions
            .iter()
            .find(|g| bool::from(g.secret.ct_eq(&presented)))
            .map(|g| g.project_id.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn prune(grants: &mut Vec<Grant>, now: Instant) {
    grants.retain(|g| now < g.expires);
}

fn hold(grants: &mut Vec<Grant>, grant: Grant) {
    if grants.len() >= MAX_HELD {
        grants.remove(0);
    }
    grants.push(grant);
}

fn random() -> Option<[u8; SECRET_LEN]> {
    let mut secret = [0u8; SECRET_LEN];
    getrandom::fill(&mut secret).ok()?;
    Some(secret)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exactly 32 lowercase hex digits.
fn parse(text: &str) -> Option<[u8; SECRET_LEN]> {
    if text.len() != 2 * SECRET_LEN
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0u8; SECRET_LEN];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "dir:alpha";

    #[test]
    fn a_code_redeems_once_within_its_lifetime() {
        let sessions = Sessions::new(ReviewSettings::default());
        let t0 = Instant::now();
        let code = sessions.issue_code(P, t0).unwrap();
        let session = sessions
            .redeem(&code, t0 + Duration::from_secs(59))
            .unwrap();
        assert_eq!(session.max_age, Duration::from_secs(1800));
        assert_ne!(session.cookie, code);
        assert_eq!(sessions.redeem(&code, t0 + Duration::from_secs(59)), None);
    }

    #[test]
    fn a_code_expires_after_60_seconds() {
        let sessions = Sessions::new(ReviewSettings::default());
        let t0 = Instant::now();
        let code = sessions.issue_code(P, t0).unwrap();
        assert_eq!(sessions.redeem(&code, t0 + Duration::from_secs(60)), None);
    }

    #[test]
    fn a_session_lasts_30_minutes_and_names_its_project() {
        let sessions = Sessions::new(ReviewSettings::default());
        let t0 = Instant::now();
        let code = sessions.issue_code(P, t0).unwrap();
        let cookie = sessions.redeem(&code, t0).unwrap().cookie;
        let almost = t0 + Duration::from_secs(30 * 60 - 1);
        assert_eq!(sessions.project(&cookie, almost).as_deref(), Some(P));
        assert_eq!(
            sessions.project(&cookie, t0 + Duration::from_secs(30 * 60)),
            None
        );
        // Pruned for good, even when asked with an earlier clock.
        assert_eq!(sessions.project(&cookie, t0), None);
    }

    #[test]
    fn a_code_is_not_a_cookie_and_malformed_values_are_refused() {
        let sessions = Sessions::new(ReviewSettings::default());
        let t0 = Instant::now();
        let code = sessions.issue_code(P, t0).unwrap();
        assert_eq!(sessions.project(&code, t0), None);
        for bad in ["", "zz", &code.to_uppercase(), &format!("{code}0")] {
            assert_eq!(sessions.redeem(bad, t0), None, "{bad:?}");
        }
        assert!(sessions.redeem(&code, t0).is_some(), "still redeemable");
    }

    #[test]
    fn at_most_a_few_codes_are_held() {
        let sessions = Sessions::new(ReviewSettings::default());
        let t0 = Instant::now();
        let first = sessions.issue_code(P, t0).unwrap();
        for _ in 0..MAX_HELD {
            sessions.issue_code(P, t0).unwrap();
        }
        assert_eq!(sessions.redeem(&first, t0), None, "the oldest was dropped");
    }
}
