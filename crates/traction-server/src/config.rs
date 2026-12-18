//! `traction-server.toml`: one file, seven sections (`[anchor_policy]`,
//! `[heuristic]`, `[jev]`, `[auth]`, `[roles]`, `[blob]`, `[github]`) plus
//! `[server]`. Later slices fill their own sections.
//!
//! Secrets never live in this file. A key that names a secret (`password`,
//! `secret`, `token`, `api_key`, `private_key`, `database_url`) and is not an
//! `_env` or `_file` reference makes loading fail, so the server refuses to
//! start with a secret written inline. Public keys may be inline.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::decision::TriageColour;

/// Words that mark a key as holding a secret.
const SECRET_WORDS: [&str; 6] = [
    "password",
    "secret",
    "token",
    "api_key",
    "private_key",
    "database_url",
];

#[derive(Debug)]
pub enum ConfigError {
    Read(std::io::Error),
    Parse(String),
    /// A secret written inline: the dotted key path, never its value.
    InlineSecret(String),
    /// A secret reference (`*_env` / `*_file`) that points at nothing.
    MissingSecret(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => write!(f, "cannot read the config file: {e}"),
            Self::Parse(e) => write!(f, "invalid config: {e}"),
            Self::InlineSecret(key) => write!(
                f,
                "`{key}` is written inline; secrets come only from environment variables or \
                 files (use `{key}_env` or `{key}_file`)"
            ),
            Self::MissingSecret(what) => write!(f, "secret not available: {what}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub server: ServerConfig,
    pub anchor_policy: AnchorPolicy,
    pub heuristic: Heuristic,
    pub jev: Jev,
    pub auth: AuthConfig,
    pub roles: Roles,
    pub blob: Blob,
    pub github: Github,
    pub provenance: Provenance,
    pub review: Review,
    pub export: Export,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ServerConfig {
    /// Address to listen on.
    pub bind: String,
    /// Optional standalone Next.js port on 127.0.0.1.
    pub web_port: Option<std::num::NonZeroU16>,
    /// Public base URL, used to build the pairing login URL.
    pub public_url: String,
    /// Name of the environment variable holding the Postgres URL.
    pub database_url_env: String,
    /// Or a file holding it.
    pub database_url_file: Option<String>,
    /// Include server-side Anchor timings in responses during load tests.
    pub benchmark_timing: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8080".into(),
            web_port: None,
            public_url: "http://127.0.0.1:8080".into(),
            database_url_env: "TRACTION_DATABASE_URL".into(),
            database_url_file: None,
            benchmark_timing: false,
        }
    }
}

/// Anchor policy (`docs/adr/0004`, spec "Policy constants"). Durations are
/// whole seconds or milliseconds as named.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AnchorPolicy {
    /// A tip window may start at most this long after `server_received_at`.
    pub max_future_skew_ms: u64,
    /// A realtime window first anchored later than this is `late_anchor` (S2).
    pub max_anchor_lag_ms: u64,
    /// `|server_received_at - sent_at|` above this flags `clock_skew` (S2).
    pub max_clock_skew_ms: u64,
    /// Windows older than this are terminally rejected (`window_too_old`).
    pub max_backlog_age_days: u64,
    /// Maximum Sealed Windows allowed after the newest matching Anchor at submission.
    pub max_unanchored_tail_windows: usize,
    /// Largest accepted heartbeat body.
    pub max_body_bytes: usize,
    /// Per-device token bucket: burst size.
    pub rate_limit_burst: u32,
    /// Per-device token bucket: one token back every this many ms.
    pub rate_limit_refill_ms: u64,
    /// A device's Capture Nonce is replaced this long after it was issued
    /// (Step 3b S2; one day).
    pub capture_nonce_rotation_ms: u64,
    /// A scheduled Frame captured more than this after its slot is a
    /// `frame_timing_mismatch` (Step 3c S3). The daemon skips a slot more
    /// than 90 s overdue and gives the capture child 10 s, so an honest
    /// Frame lands within 100 s.
    pub capture_timing_tolerance_ms: u64,
}

impl Default for AnchorPolicy {
    fn default() -> Self {
        Self {
            max_future_skew_ms: 2 * 60_000,
            max_anchor_lag_ms: 20 * 60_000,
            max_clock_skew_ms: 2 * 60_000,
            max_backlog_age_days: 45,
            max_unanchored_tail_windows: 5,
            max_body_bytes: 2 * 1024 * 1024,
            rate_limit_burst: 20,
            rate_limit_refill_ms: 2_000,
            capture_nonce_rotation_ms: 24 * 60 * 60 * 1000,
            capture_timing_tolerance_ms: 100_000,
        }
    }
}

impl AnchorPolicy {
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    pub fn max_backlog_age_ms(&self) -> u64 {
        self.max_backlog_age_days.saturating_mul(Self::DAY_MS)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        self.max_backlog_age_days
            .checked_mul(Self::DAY_MS)
            .ok_or_else(|| {
                ConfigError::Parse(
                    "anchor_policy.max_backlog_age_days exceeds the millisecond range".into(),
                )
            })?;
        Ok(())
    }
}

/// `HeuristicEngine` thresholds (spec S3a, Q21). Shares are fractions
/// (`0.10` is 10%). The three the spec left open were set in ticket S3a.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Heuristic {
    /// Red: `injected_hid_detected` Human Active Time at or above this share
    /// of the submitted Human Active Time.
    pub red_injected_share: f64,
    /// Red: `late_anchor` windows at or above this share of the submitted
    /// realtime windows.
    pub red_late_share: f64,
    /// Yellow: Project minutes shared with another device at or above this
    /// share of the Project's active minutes.
    pub multi_device_overlap_share: f64,
    /// Yellow: Credited Time at or below this share of Human Active Time.
    pub yellow_credit_ratio: f64,
    /// Yellow: a Zero-Change Stretch of at least this many consecutive
    /// minutes (Logged time with no signed change evidence).
    pub zero_change_stretch_minutes: u32,
    /// Yellow (never Red): user-redacted Frames at or above this percent
    /// (0-100) of the Frames. Expired Frames are counted apart.
    pub redacted_yellow_pct: f64,
    /// Yellow (never Red alone): the share of the Project's `agent_cloud_sec`
    /// that fell in `offline_buffered` minutes, at or above which the
    /// Impossible Offline Cloud Session fires.
    pub impossible_offline_share: f64,
    /// Yellow: scheduled Frames with a `frame_timing_mismatch` at or above
    /// this share of the scheduled Frames that name a Capture Nonce (never
    /// Red on its own; below it the code is informational).
    pub frame_timing_mismatch_share: f64,
    /// Yellow: near-uniform or duplicate Frames at or above this share of the
    /// checked Frames (attack 3, a forked daemon shipping blank or frozen
    /// screens). Never Red on its own.
    pub static_frame_share: f64,
    /// The check needs at least this many decodable Frames before it can fire.
    pub static_frame_min_frames: u32,
    /// A Frame is near-uniform when its luma standard deviation (0..=255) is
    /// at or below this.
    pub static_frame_max_luma_stddev: f64,
    /// At most this many Frames (sampled evenly) are decoded by the check.
    pub static_frame_max_checked: u32,
    /// Decoded-pixel budget of the check per bundle; the check stops once the
    /// next Frame would overspend it.
    pub static_frame_pixel_budget: u64,
}

impl Default for Heuristic {
    fn default() -> Self {
        Self {
            red_injected_share: 0.10,
            red_late_share: 0.05,
            multi_device_overlap_share: 0.10,
            yellow_credit_ratio: 0.15,
            zero_change_stretch_minutes: 30,
            redacted_yellow_pct: 25.0,
            impossible_offline_share: 0.10,
            frame_timing_mismatch_share: 0.10,
            static_frame_share: 0.50,
            static_frame_min_frames: 4,
            static_frame_max_luma_stddev: 2.0,
            static_frame_max_checked: 64,
            static_frame_pixel_budget: 128_000_000,
        }
    }
}

impl Heuristic {
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f64| (0.0..=1.0).contains(&v);
        for (name, v) in [
            ("red_injected_share", self.red_injected_share),
            ("red_late_share", self.red_late_share),
            (
                "multi_device_overlap_share",
                self.multi_device_overlap_share,
            ),
            ("yellow_credit_ratio", self.yellow_credit_ratio),
            (
                "frame_timing_mismatch_share",
                self.frame_timing_mismatch_share,
            ),
            ("static_frame_share", self.static_frame_share),
        ] {
            if !unit(v) {
                return Err(format!("`heuristic.{name}` must be in 0..=1"));
            }
        }
        if self.zero_change_stretch_minutes == 0 {
            return Err("`heuristic.zero_change_stretch_minutes` must be positive".into());
        }
        if !(self.redacted_yellow_pct > 0.0 && self.redacted_yellow_pct <= 100.0) {
            return Err("`heuristic.redacted_yellow_pct` must be in (0, 100]".into());
        }
        if !(self.impossible_offline_share > 0.0 && self.impossible_offline_share <= 1.0) {
            return Err("`heuristic.impossible_offline_share` must be in (0, 1]".into());
        }
        if self.static_frame_share == 0.0 {
            return Err("`heuristic.static_frame_share` must be in (0, 1]".into());
        }
        if self.static_frame_min_frames == 0 {
            return Err("`heuristic.static_frame_min_frames` must be positive".into());
        }
        if !(0.0..=64.0).contains(&self.static_frame_max_luma_stddev) {
            return Err("`heuristic.static_frame_max_luma_stddev` must be in 0..=64".into());
        }
        if self.static_frame_max_checked == 0 {
            return Err("`heuristic.static_frame_max_checked` must be positive".into());
        }
        if self.static_frame_pixel_budget == 0 {
            return Err("`heuristic.static_frame_pixel_budget` must be positive".into());
        }
        Ok(())
    }
}

/// The default `[jev]` section: every question, criterion, colour mapping and
/// threshold of `JevEngine` lives in this TOML file, never in Rust source.
pub const JEV_DEFAULT_TOML: &str = include_str!("../jev.default.toml");

/// Option names that would be a catch-all; refused (a companion `noul` asks
/// whether any option fits instead).
const CATCH_ALL_OPTIONS: [&str; 5] = ["other", "none", "none_of_the_above", "unknown", "else"];

/// `JevEngine` (spec S4, ticket 05). Defaults come from [`JEV_DEFAULT_TOML`];
/// a `[jev]` key in the config file overrides its default key by key (an
/// array is replaced whole). The API key comes only from `api_key_env` or
/// `api_key_file`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Jev {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
    #[serde(default)]
    pub api_key_file: Option<String>,
    pub timeout_ms: u64,
    pub rubric_version: String,
    pub noul_yes: f64,
    pub noul_no: f64,
    pub monthly_spend_limit_usd: f64,
    pub price_usd_per_million_input_tokens: f64,
    pub image_token_ceiling: u64,
    pub spend_safety_margin: f64,
    pub spend_ledger_file: String,
    pub max_windows: usize,
    pub windows_per_request: usize,
    pub max_frames: usize,
    pub frame_skip_yellow_share: f64,
    pub nouls: Vec<NoulRubric>,
    pub choices: Vec<ChoiceRubric>,
    pub scores: Vec<ScoreRubric>,
    pub frame_nouls: Vec<FrameNoulRubric>,
}

/// A per-window yes/no question and the colour of each band.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NoulRubric {
    pub name: String,
    pub instructions: String,
    pub criteria_true: String,
    pub criteria_false: String,
    pub colour_yes: TriageColour,
    pub colour_unsettled: TriageColour,
    pub colour_no: TriageColour,
}

/// A per-window choice, its options' colours and its companion "does any
/// option fit?" `noul` (asked as `<name>_fits`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChoiceRubric {
    pub name: String,
    pub instructions: String,
    pub options: BTreeMap<String, String>,
    pub option_colours: BTreeMap<String, TriageColour>,
    pub fits_instructions: String,
    pub fits_true: String,
    pub fits_false: String,
    /// The companion `noul` says no option fits.
    pub colour_nothing_fits: TriageColour,
    /// The companion `noul` is between the thresholds.
    pub colour_fit_unsettled: TriageColour,
}

/// A per-window score; its rules read the full level distribution.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScoreRubric {
    pub name: String,
    pub instructions: String,
    pub levels: Vec<String>,
    pub rules: Vec<ScoreRule>,
}

/// Fires when the probability mass on `levels` reaches `min_mass`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScoreRule {
    pub levels: Vec<usize>,
    pub min_mass: f64,
    pub colour: TriageColour,
    pub reason: String,
}

/// A per-frame yes/no question: a reviewer hint only, never a colour.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FrameNoulRubric {
    pub name: String,
    pub instructions: String,
    pub criteria_true: String,
    pub criteria_false: String,
    #[serde(default)]
    pub hint_if_yes: Option<String>,
    #[serde(default)]
    pub hint_if_unsettled: Option<String>,
    #[serde(default)]
    pub hint_if_no: Option<String>,
}

impl Default for Jev {
    fn default() -> Self {
        toml::from_str(JEV_DEFAULT_TOML).expect("jev.default.toml is a complete [jev] section")
    }
}

impl Jev {
    /// The TypeSafe API key from its file or environment variable.
    pub fn api_key(&self, env: impl Fn(&str) -> Option<String>) -> Result<String, ConfigError> {
        if let Some(path) = &self.api_key_file {
            let text = std::fs::read_to_string(path)
                .map_err(|_| ConfigError::MissingSecret("api_key_file".into()))?;
            return Ok(text.trim().to_owned());
        }
        env(&self.api_key_env)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ConfigError::MissingSecret(self.api_key_env.clone()))
    }

    /// Checks the rubric: thresholds in order, no catch-all option, a colour
    /// for every option, score rules on real levels, unique names.
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f64| (0.0..=1.0).contains(&v);
        if !(unit(self.noul_no) && unit(self.noul_yes) && self.noul_no < self.noul_yes) {
            return Err("`jev.noul_no` must be below `jev.noul_yes`, both in 0..=1".into());
        }
        if !unit(self.frame_skip_yellow_share) {
            return Err("`jev.frame_skip_yellow_share` must be in 0..=1".into());
        }
        if !(self.monthly_spend_limit_usd >= 0.0 && self.price_usd_per_million_input_tokens > 0.0) {
            return Err("`jev` spend limit and price must be positive".into());
        }
        if !(0.0..1.0).contains(&self.spend_safety_margin) {
            return Err("`jev.spend_safety_margin` must be in 0..1 (a share of the limit)".into());
        }
        if self.windows_per_request == 0 || self.max_windows == 0 {
            return Err("`jev.windows_per_request` and `jev.max_windows` must be positive".into());
        }
        let mut names = std::collections::BTreeSet::new();
        let mut name_ok = |name: &str| -> Result<(), String> {
            let valid = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                && !name.contains("__");
            if !valid || !names.insert(name.to_owned()) {
                return Err(format!(
                    "jev question name `{name}` must be unique snake_case without `__`"
                ));
            }
            Ok(())
        };
        for noul in &self.nouls {
            name_ok(&noul.name)?;
        }
        for choice in &self.choices {
            name_ok(&choice.name)?;
            name_ok(&format!("{}_fits", choice.name))?;
            if choice.options.is_empty() || choice.options.len() > 255 {
                return Err(format!("choice `{}` needs 1 to 255 options", choice.name));
            }
            for option in choice.options.keys() {
                if CATCH_ALL_OPTIONS.contains(&option.to_ascii_lowercase().as_str()) {
                    return Err(format!(
                        "choice `{}` has a catch-all option `{option}`; the companion `fits` \
                         noul replaces `other`",
                        choice.name
                    ));
                }
                if !choice.option_colours.contains_key(option) {
                    return Err(format!(
                        "choice `{}` option `{option}` has no colour",
                        choice.name
                    ));
                }
            }
            if choice.option_colours.len() != choice.options.len() {
                return Err(format!(
                    "choice `{}` colours an unknown option",
                    choice.name
                ));
            }
        }
        for score in &self.scores {
            name_ok(&score.name)?;
            if score.levels.is_empty() || score.levels.len() > 10 {
                return Err(format!("score `{}` needs 1 to 10 levels", score.name));
            }
            for rule in &score.rules {
                if rule.levels.is_empty()
                    || rule.levels.iter().any(|&l| l >= score.levels.len())
                    || !unit(rule.min_mass)
                {
                    return Err(format!(
                        "score `{}` has a rule on no real level",
                        score.name
                    ));
                }
            }
        }
        for frame in &self.frame_nouls {
            name_ok(&frame.name)?;
        }
        if self.nouls.is_empty() && self.choices.is_empty() && self.scores.is_empty() {
            return Err("`jev` asks no per-window question".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AuthConfig {
    /// Production selects `hackclub`. The default is used by in-process fixtures.
    pub provider: String,
    /// The stable subject and display name for the in-process test provider.
    #[serde(skip)]
    pub dev_sub: String,
    #[serde(skip)]
    pub dev_display_name: String,
    /// OIDC issuer; the `iss` claim must equal it exactly.
    pub issuer: String,
    pub client_id: String,
    /// Environment variable holding the OIDC client secret (never inline).
    pub client_secret_env: String,
    /// Or a file holding it.
    pub client_secret_file: Option<String>,
    /// Endpoint overrides; by default `<issuer>/oauth/authorize`,
    /// `<issuer>/oauth/token` and `<issuer>/oauth/discovery/keys`
    /// (no discovery request is made).
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub jwks_uri: Option<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            provider: "dev".into(),
            dev_sub: "dev-user".into(),
            dev_display_name: "Dev User".into(),
            issuer: "https://auth.hackclub.com".into(),
            client_id: String::new(),
            client_secret_env: "TRACTION_OIDC_CLIENT_SECRET".into(),
            client_secret_file: None,
            authorization_endpoint: None,
            token_endpoint: None,
            jwks_uri: None,
        }
    }
}

impl AuthConfig {
    /// The OIDC client secret from its file or environment variable.
    pub fn client_secret(
        &self,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<String, ConfigError> {
        if let Some(path) = &self.client_secret_file {
            let text = std::fs::read_to_string(path)
                .map_err(|_| ConfigError::MissingSecret("client_secret_file".into()))?;
            return Ok(text.trim().to_owned());
        }
        env(&self.client_secret_env)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ConfigError::MissingSecret(self.client_secret_env.clone()))
    }
}

/// Provider `sub`s granted each role (used from S2).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Roles {
    pub reviewers: Vec<String>,
    pub admins: Vec<String>,
}

/// Where Audit Bundles are stored (spec S3a, Q15). Credentials come only
/// from environment variables or files.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Blob {
    /// `local` (the server serves HMAC-signed URLs itself) or `r2`.
    pub provider: String,
    /// Largest accepted bundle.
    pub max_bytes: u64,
    /// How long a presigned upload URL lives.
    pub presign_expiry_sec: u64,
    /// `local`: the directory bundles are written to.
    pub local_dir: String,
    /// `local`: environment variable holding the HMAC key. Without one the
    /// server signs with a random per-process key (URLs die on restart).
    pub local_hmac_key_env: String,
    pub local_hmac_key_file: Option<String>,
    /// `r2`: the S3 endpoint, for example
    /// `https://<account>.r2.cloudflarestorage.com`.
    pub r2_endpoint: String,
    pub r2_bucket: String,
    pub r2_region: String,
    pub r2_access_key_id_env: String,
    pub r2_secret_access_key_env: String,
    pub r2_secret_access_key_file: Option<String>,
}

impl Default for Blob {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            max_bytes: 64 * 1024 * 1024,
            presign_expiry_sec: 15 * 60,
            local_dir: "traction-blobs".into(),
            local_hmac_key_env: "TRACTION_BLOB_HMAC_KEY".into(),
            local_hmac_key_file: None,
            r2_endpoint: String::new(),
            r2_bucket: String::new(),
            r2_region: "auto".into(),
            r2_access_key_id_env: "TRACTION_R2_ACCESS_KEY_ID".into(),
            r2_secret_access_key_env: "TRACTION_R2_SECRET_ACCESS_KEY".into(),
            r2_secret_access_key_file: None,
        }
    }
}

/// GitHub App linking (spec S3b, Q16). The App has read-only `metadata` and
/// `contents` permissions. Its private key comes only from an environment
/// variable or a file, and the API base URL can be injected for tests.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Github {
    /// GitHub App web flow. Device linking only needs the App ID and key.
    pub client_id: String,
    pub client_secret_env: String,
    pub client_secret_file: Option<String>,
    pub oauth_base_url: String,
    pub api_base_url: String,
    /// The GitHub App's numeric ID (the JWT `iss`). Empty turns linking off.
    pub app_id: String,
    pub private_key_env: String,
    pub private_key_file: Option<String>,
    /// Commits fetched per page (GitHub allows 100).
    pub per_page: u32,
    /// Most pages one fetch follows; bounds a huge repo's first fetch.
    pub max_pages: u32,
    /// A stored visibility check older than this is redone live at
    /// `POST /v1/bundles` (Submission Eligibility, ADR 0002).
    pub check_staleness_sec: u64,
    /// Maximum age of a public sharing check. Defaults to 900 seconds and
    /// caps at 3600 seconds. Zero disables Project publication.
    pub public_visibility_ttl_sec: u64,
}

impl Default for Github {
    fn default() -> Self {
        Self {
            api_base_url: "https://api.github.com".into(),
            oauth_base_url: "https://github.com".into(),
            client_id: String::new(),
            client_secret_env: "TRACTION_GITHUB_CLIENT_SECRET".into(),
            client_secret_file: None,
            app_id: String::new(),
            private_key_env: "TRACTION_GITHUB_APP_PRIVATE_KEY".into(),
            private_key_file: None,
            per_page: 100,
            max_pages: 30,
            check_staleness_sec: 15 * 60,
            public_visibility_ttl_sec: 15 * 60,
        }
    }
}

impl Github {
    /// The App private key (PEM) from its file or environment variable.
    pub fn private_key(&self, env: impl Fn(&str) -> Option<String>) -> Result<String, ConfigError> {
        if let Some(path) = &self.private_key_file {
            return std::fs::read_to_string(path)
                .map_err(|_| ConfigError::MissingSecret("private_key_file".into()));
        }
        env(&self.private_key_env)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ConfigError::MissingSecret(self.private_key_env.clone()))
    }
}

/// The reviewer UI session (spec 5b-1).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Review {
    /// How long a reviewer's browser session lasts, in hours (8 by default).
    pub session_lifetime_hours: u64,
    /// The longest optional Verdict note, in characters (2000 by default).
    pub note_max_chars: usize,
}

impl Default for Review {
    fn default() -> Self {
        Self {
            session_lifetime_hours: 8,
            note_max_chars: 2000,
        }
    }
}

/// Where submissions are exported (spec 5b-4).
#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Export {
    /// A directory the JSON audit exporter writes `<bundle id>.json` into
    /// when a submission's latest Verdict is `approve` or `deflate`. Unset:
    /// no files are written (the reviewer `GET` still works).
    pub dir: Option<String>,
    /// The Hack Club Unified Projects DB (Airtable) exporter; off by default.
    pub unified_projects_db: UnifiedProjectsDb,
}

/// `[export.unified_projects_db]` (spec 5b-4): the Airtable exporter. A stub
/// in the narrow sense that its field names are **not verified against Hack
/// Club's live base** (spec Open question 4), so they are config-mapped. The
/// token comes only from `token_env` or `token_file`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct UnifiedProjectsDb {
    pub enabled: bool,
    pub base_url: String,
    /// The Airtable base id (`app...`).
    pub base_id: String,
    pub table: String,
    /// The value written to the `ysws_name` field (the program's name).
    pub program: String,
    pub token_env: String,
    pub token_file: Option<String>,
    pub fields: UnifiedProjectsDbFields,
}

impl Default for UnifiedProjectsDb {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: "https://api.airtable.com".into(),
            base_id: String::new(),
            table: "Approved Projects".into(),
            program: String::new(),
            token_env: "TRACTION_AIRTABLE_TOKEN".into(),
            token_file: None,
            fields: UnifiedProjectsDbFields::default(),
        }
    }
}

impl UnifiedProjectsDb {
    /// The Airtable token from its file or environment variable.
    pub fn token(&self, env: impl Fn(&str) -> Option<String>) -> Result<String, ConfigError> {
        if let Some(path) = &self.token_file {
            let text = std::fs::read_to_string(path)
                .map_err(|_| ConfigError::MissingSecret("token_file".into()))?;
            let text = text.trim();
            if text.is_empty() {
                return Err(ConfigError::MissingSecret("token_file".into()));
            }
            return Ok(text.to_owned());
        }
        env(&self.token_env)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ConfigError::MissingSecret(self.token_env.clone()))
    }
}

/// Logical name to Airtable field name or ID. The defaults are the names
/// found in Hack Club's `airbridge` config (unverified against the live base).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct UnifiedProjectsDbFields {
    pub hours_spent: String,
    pub code_url: String,
    pub approved_at: String,
    pub ysws_name: String,
    /// Optional field holding the submission's bundle id. When set, upserts
    /// merge on it (one record per submission); otherwise on `code_url`.
    /// Shared-repo or multi-program deployments should set it: the default
    /// `Code URL` merge key makes such submissions overwrite each other.
    pub submission_key: Option<String>,
}

impl Default for UnifiedProjectsDbFields {
    fn default() -> Self {
        Self {
            hours_spent: "Hours Spent".into(),
            code_url: "Code URL".into(),
            approved_at: "Approved At".into(),
            ysws_name: "YSWS-Name".into(),
            submission_key: None,
        }
    }
}

/// Soft build provenance (spec S3b, Q18): the CI public keys a build
/// statement may be signed with. Public keys may be written inline.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Provenance {
    /// Ed25519 public keys, 64 lowercase hex digits each.
    pub ci_public_keys: Vec<String>,
}

impl Provenance {
    /// The parsed keys; a malformed entry is a config error.
    pub fn keys(&self) -> Result<Vec<traction_core::VerifyingKeyHex>, ConfigError> {
        self.ci_public_keys
            .iter()
            .map(|text| {
                traction_core::VerifyingKeyHex::parse(text).map_err(|_| {
                    ConfigError::Parse("`provenance.ci_public_keys` has a malformed key".into())
                })
            })
            .collect()
    }
}

impl Config {
    /// Parses config text, refusing an inline secret.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ConfigError::Parse(e.message().to_owned()))?;
        if let Some(key) = find_inline_secret(&table, "") {
            return Err(ConfigError::InlineSecret(key));
        }
        let mut table = table;
        if let Some(user) = table.remove("jev") {
            let toml::Value::Table(user) = user else {
                return Err(ConfigError::Parse("`jev` must be a table".into()));
            };
            let mut jev: toml::Table = JEV_DEFAULT_TOML.parse().expect("jev.default.toml parses");
            jev.extend(user);
            table.insert("jev".into(), toml::Value::Table(jev));
        }
        let config: Self = table
            .try_into()
            .map_err(|e: toml::de::Error| ConfigError::Parse(e.message().to_owned()))?;
        config.anchor_policy.validate()?;
        config.heuristic.validate().map_err(ConfigError::Parse)?;
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(ConfigError::Read)?;
        Self::parse(&text)
    }

    /// The Postgres URL from its environment variable or file.
    pub fn database_url(
        &self,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<String, ConfigError> {
        if let Some(path) = &self.server.database_url_file {
            let text = std::fs::read_to_string(path)
                .map_err(|_| ConfigError::MissingSecret("database_url_file".into()))?;
            return Ok(text.trim().to_owned());
        }
        env(&self.server.database_url_env)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ConfigError::MissingSecret(self.server.database_url_env.clone()))
    }
}

/// The dotted path of the first string value under a secret-named key that
/// is not an `_env`/`_file` reference.
fn find_inline_secret(table: &toml::Table, prefix: &str) -> Option<String> {
    for (key, value) in table {
        let path = format!("{prefix}{key}");
        match value {
            toml::Value::Table(inner) => {
                if let Some(found) = find_inline_secret(inner, &format!("{path}.")) {
                    return Some(found);
                }
            }
            toml::Value::String(_) => {
                let lower = key.to_ascii_lowercase();
                let is_reference = lower.ends_with("_env") || lower.ends_with("_file");
                // This is the OIDC exchange URL, not the token it issues.
                if path != "auth.token_endpoint"
                    && !is_reference
                    && SECRET_WORDS.iter().any(|w| lower.contains(w))
                {
                    return Some(path);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_is_the_default_policy() {
        let config = Config::parse("").unwrap();
        assert_eq!(config.anchor_policy.max_future_skew_ms, 120_000);
        assert_eq!(config.anchor_policy.max_backlog_age_days, 45);
        assert_eq!(config.auth.provider, "dev");
    }

    #[test]
    fn anchor_backlog_days_must_fit_in_milliseconds() {
        let parse =
            |days| Config::parse(&format!("[anchor_policy]\nmax_backlog_age_days = {days}"));
        let max = u64::MAX / AnchorPolicy::DAY_MS;
        let config = parse(max).unwrap();
        assert_eq!(
            config.anchor_policy.max_backlog_age_ms(),
            max * AnchorPolicy::DAY_MS
        );
        assert!(matches!(parse(max + 1), Err(ConfigError::Parse(message))
            if message.contains("anchor_policy.max_backlog_age_days")));
    }

    /// The body of the first fenced ```` ```toml ```` block in a Markdown
    /// document, with line endings normalised to `\n`.
    fn first_toml_fence(text: &str) -> Option<String> {
        let mut lines = text.lines().skip_while(|l| l.trim_end() != "```toml");
        lines.next()?;
        let mut body = String::new();
        for line in lines {
            if line.trim_start().starts_with("```") {
                return Some(body);
            }
            body.push_str(line);
            body.push('\n');
        }
        None
    }

    /// A Windows checkout (`core.autocrlf`) hands the test CRLF line endings.
    #[test]
    fn a_crlf_deploy_guide_still_yields_its_toml_block() {
        let lf = "# Deploy\n\n```toml\n[blob]\nprovider = \"r2\"\n```\n\nafter\n";
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(
            first_toml_fence(&crlf).as_deref(),
            Some("[blob]\nprovider = \"r2\"\n")
        );
        assert_eq!(first_toml_fence(lf), first_toml_fence(&crlf));
    }

    #[test]
    fn the_deploy_guide_config_parses_and_the_s3b_sections_are_public_keys_and_references() {
        let text = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/deploy.md"),
        )
        .unwrap();
        let toml_text = first_toml_fence(&text).expect("docs/deploy.md has a toml block");
        let config = Config::parse(&toml_text).expect("docs/deploy.md example parses");
        assert_eq!(config.blob.provider, "r2");
        assert_eq!(config.github.client_id, "<github app client id>");
        assert_eq!(config.github.app_id, "<numeric app id>");
        assert_eq!(config.provenance.ci_public_keys.len(), 1);
        assert!(
            config.provenance.keys().is_err(),
            "the placeholder is not a key"
        );
        let ok = Config::parse(&format!(
            "[provenance]\nci_public_keys = [\"{}\"]\n",
            "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c"
        ))
        .unwrap();
        assert_eq!(ok.provenance.keys().unwrap().len(), 1);
    }

    #[test]
    fn the_review_session_defaults_to_eight_hours_and_is_tunable() {
        assert_eq!(Config::parse("").unwrap().review.session_lifetime_hours, 8);
        let tuned = Config::parse("[review]\nsession_lifetime_hours = 2\n").unwrap();
        assert_eq!(tuned.review.session_lifetime_hours, 2);
        assert!(Config::parse("[review]\nother = 1\n").is_err());
    }

    #[test]
    fn the_export_directory_is_optional_and_unknown_keys_are_refused() {
        assert_eq!(Config::parse("").unwrap().export.dir, None);
        let set = Config::parse("[export]\ndir = \"out\"\n").unwrap();
        assert_eq!(set.export.dir.as_deref(), Some("out"));
        assert!(Config::parse("[export]\nother = 1\n").is_err());
    }

    #[test]
    fn all_seven_sections_parse() {
        let text =
            "[anchor_policy]\n[heuristic]\n[jev]\n[auth]\n[roles]\n[blob]\n[github]\n[review]\n";
        assert!(Config::parse(text).is_ok());
    }

    #[test]
    fn an_inline_secret_is_refused_without_echoing_it() {
        for text in [
            "[server]\ndatabase_url = \"postgres://u:hunter2@h/db\"\n",
            "[jev]\napi_key = \"hunter2\"\n",
            "[github]\nclient_secret = \"hunter2\"\n",
            "[github]\nprivate_key = \"hunter2\"\n",
            "[auth]\noidc_client_secret = \"hunter2\"\n",
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(matches!(error, ConfigError::InlineSecret(_)), "{text}");
            assert!(!error.to_string().contains("hunter2"));
        }
    }

    #[test]
    fn the_s3a_defaults_are_the_documented_policy() {
        let config = Config::parse("").unwrap();
        assert_eq!(config.blob.max_bytes, 64 * 1024 * 1024);
        assert_eq!(config.blob.presign_expiry_sec, 15 * 60);
        assert_eq!(config.blob.provider, "local");
        let h = config.heuristic;
        assert_eq!(
            (h.red_injected_share, h.red_late_share),
            (0.10, 0.05),
            "spec Q21"
        );
        assert_eq!(h.multi_device_overlap_share, 0.10);
        assert_eq!(h.yellow_credit_ratio, 0.15);
        assert_eq!(h.zero_change_stretch_minutes, 30);
        assert_eq!(h.redacted_yellow_pct, 25.0);
        assert_eq!(h.impossible_offline_share, 0.10);
        assert_eq!(h.static_frame_share, 0.50);
        assert_eq!(h.static_frame_min_frames, 4);
        assert_eq!(h.static_frame_max_luma_stddev, 2.0);
        assert_eq!(h.static_frame_max_checked, 64);
        assert_eq!(h.static_frame_pixel_budget, 128_000_000);
    }

    #[test]
    fn heuristic_2_thresholds_are_validated_and_the_retired_key_is_refused() {
        let tuned = Config::parse(
            "[heuristic]\nzero_change_stretch_minutes = 45\nredacted_yellow_pct = 40\n\
             impossible_offline_share = 0.2\n",
        )
        .unwrap();
        assert_eq!(tuned.heuristic.zero_change_stretch_minutes, 45);
        assert_eq!(tuned.heuristic.redacted_yellow_pct, 40.0);
        assert_eq!(tuned.heuristic.impossible_offline_share, 0.2);
        for bad in [
            "zero_change_stretch_minutes = 0",
            "redacted_yellow_pct = 0",
            "redacted_yellow_pct = 101",
            "impossible_offline_share = 0",
            "impossible_offline_share = 1.5",
            "red_late_share = 2",
            "long_run_minutes = 90",
            "static_frame_share = 0",
            "static_frame_share = 1.5",
            "static_frame_min_frames = 0",
            "static_frame_max_luma_stddev = -1",
            "static_frame_max_luma_stddev = 65",
            "static_frame_max_checked = 0",
            "static_frame_pixel_budget = 0",
        ] {
            assert!(
                Config::parse(&format!("[heuristic]\n{bad}\n")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn heuristic_thresholds_are_tunable_and_blob_secrets_are_never_inline() {
        let tuned =
            Config::parse("[heuristic]\nred_late_share = 0.02\nzero_change_stretch_minutes = 45\n")
                .unwrap();
        assert_eq!(tuned.heuristic.red_late_share, 0.02);
        assert_eq!(tuned.heuristic.zero_change_stretch_minutes, 45);
        for text in [
            "[blob]\nr2_secret_access_key = \"x\"\n",
            "[blob]\nlocal_hmac_key_token = \"x\"\n",
        ] {
            assert!(
                matches!(Config::parse(text), Err(ConfigError::InlineSecret(_))),
                "{text}"
            );
        }
        assert!(Config::parse("[blob]\nr2_secret_access_key_env = \"X\"\n").is_ok());
    }

    #[test]
    fn the_jev_defaults_are_the_pinned_model_and_the_documented_policy() {
        let jev = Config::parse("").unwrap().jev;
        assert!(!jev.enabled, "self-hosters run Heuristic only by default");
        assert_eq!(jev.base_url, "https://api.typesafe.ai");
        assert_eq!(jev.model, "jev-1.14.0", "pinned, never an alias");
        assert_eq!((jev.noul_yes, jev.noul_no), (0.7, 0.3), "spec Q22");
        assert_eq!(jev.price_usd_per_million_input_tokens, 0.042);
        assert_eq!(jev.monthly_spend_limit_usd, 40.0, "docs/cost-model.md");
        assert_eq!(jev.frame_skip_yellow_share, 1.0);
        assert_eq!(jev.api_key_env, "TYPESAFE_API_KEY");
        assert!(!jev.nouls.is_empty() && !jev.choices.is_empty() && !jev.scores.is_empty());
        assert!(!jev.frame_nouls.is_empty());
        jev.validate().expect("the shipped rubric is valid");
    }

    #[test]
    fn the_jev_spend_safety_margin_defaults_to_five_percent_and_is_bounded() {
        let jev = Config::parse("").unwrap().jev;
        assert_eq!(jev.spend_safety_margin, 0.05, "docs/cost-model.md");
        let jev = Config::parse("[jev]\nspend_safety_margin = 0.1\n")
            .unwrap()
            .jev;
        assert_eq!(jev.spend_safety_margin, 0.1);
        jev.validate().expect("0.1 is a valid margin");
        for bad in ["-0.01", "1.0", "1.5"] {
            let jev = Config::parse(&format!("[jev]\nspend_safety_margin = {bad}\n"))
                .unwrap()
                .jev;
            assert!(jev.validate().is_err(), "margin {bad} must be refused");
        }
    }

    #[test]
    fn jev_keys_override_the_defaults_one_by_one() {
        let jev = Config::parse(
            "[jev]\nbase_url = \"http://127.0.0.1:9\"\nmodel = \"jev-1.13.0\"\n\
             monthly_spend_limit_usd = 5.0\n",
        )
        .unwrap()
        .jev;
        assert_eq!(jev.base_url, "http://127.0.0.1:9");
        assert_eq!(jev.model, "jev-1.13.0");
        assert_eq!(jev.monthly_spend_limit_usd, 5.0);
        assert_eq!(jev.noul_yes, 0.7, "untouched keys keep their default");
        assert!(!jev.choices.is_empty());
        assert!(matches!(
            Config::parse("[jev]\nno_such_key = 1\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn the_jev_api_key_comes_only_from_the_environment_or_a_file() {
        assert!(matches!(
            Config::parse("[jev]\napi_key = \"ts_live\"\n"),
            Err(ConfigError::InlineSecret(_))
        ));
        let jev = Config::parse("[jev]\napi_key_env = \"MY_TS_KEY\"\n")
            .unwrap()
            .jev;
        let key = jev
            .api_key(|name| (name == "MY_TS_KEY").then(|| "k".into()))
            .unwrap();
        assert_eq!(key, "k");
        assert!(matches!(
            jev.api_key(|_| None),
            Err(ConfigError::MissingSecret(_))
        ));
    }

    #[test]
    fn a_catch_all_other_option_is_refused() {
        let mut jev = Config::parse("").unwrap().jev;
        let choice = &mut jev.choices[0];
        choice
            .options
            .insert("other".into(), "Anything else".into());
        choice
            .option_colours
            .insert("other".into(), TriageColour::Yellow);
        assert!(jev.validate().unwrap_err().contains("other"));
    }

    #[test]
    fn every_choice_option_needs_a_colour_and_a_score_rule_real_levels() {
        let mut jev = Config::parse("").unwrap().jev;
        jev.choices[0].option_colours.clear();
        assert!(jev.validate().is_err());
        let mut jev = Config::parse("").unwrap().jev;
        jev.scores[0].rules[0].levels = vec![99];
        assert!(jev.validate().is_err());
        let mut jev = Config::parse("").unwrap().jev;
        jev.noul_yes = 0.2;
        assert!(jev.validate().is_err(), "noul_no must sit below noul_yes");
    }

    #[test]
    fn secret_references_and_public_keys_are_fine() {
        let text = "[server]\ndatabase_url_env = \"X\"\ndatabase_url_file = \"/x\"\n";
        assert!(Config::parse(text).is_ok());
    }

    #[test]
    fn the_database_url_comes_from_the_environment() {
        let config = Config::parse("").unwrap();
        let url = config
            .database_url(|name| (name == "TRACTION_DATABASE_URL").then(|| "postgres://x".into()))
            .unwrap();
        assert_eq!(url, "postgres://x");
        assert!(config.database_url(|_| None).is_err());
    }
}
