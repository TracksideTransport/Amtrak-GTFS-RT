use std::collections::BTreeSet;
use std::fmt;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

const DEFAULT_STATIC_URL: &str = "https://content.amtrak.com/content/gtfs/GTFS.zip";
/// Unique on-disk bytes retained for immutable generations. 256 MiB holds the shared
/// static ZIP once plus roughly an hour of realtime artifacts on a 45-second poll,
/// and stays under a 512 MiB tmpfs that previously filled at publish time.
pub const DEFAULT_GENERATION_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
/// Seconds a superseded generation stays addressable, so a reader that fetched the previous
/// manifest can still download the artifact URLs it names.
pub const DEFAULT_GENERATION_RETAIN_SECS: u64 = 600;
/// Most generations kept on disk and in memory, current included. Backstop for the time window:
/// at the default 45-second poll, ten minutes is about 14 generations.
pub const DEFAULT_GENERATION_MAX: usize = 20;
const DEFAULT_VALIDATOR_JAR: &str = "./tools/gtfs-validator-v8.0.1-cli.jar";
const REQUIRED_VALIDATOR_VERSION: &str = "8.0.1";
const OFFICIAL_VALIDATOR_SHA256: &str =
    "19293ddd9b6f954f216d4f12054bd8a3232921751c4484339e339764a91000e2";
const HARDENED_VALIDATOR_SHA256: &str =
    "30de704a8fbd0a81e119f3afa45eaa158fd224275659bc4d3685b3156c443b64";
const MINIMUM_JAVA_MAJOR: u32 = 17;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Base URL of the built-in browser worker. It listens on loopback inside the container, beside
/// the service's own `:8080`, and serves Amtrak's status documents and the notices page.
pub const WORKER_BASE_URL: &str = "http://127.0.0.1:8081";
/// Default `AMTRAK_ADVISORIES_URL`: the notices page through the built-in worker. A plain HTTP
/// client to `www.amtrak.com` is reset by Akamai, so the public URL is never the default.
pub const DEFAULT_ADVISORIES_URL: &str = "http://127.0.0.1:8081/service-alerts-and-notices";
/// Default `AMTRAK_TRACKS_AMTRAK_URL`: Amtrak's status documents through the built-in worker.
pub const DEFAULT_AMTRAK_TRACKS_URL: &str = "http://127.0.0.1:8081/tracks.json";
const DEFAULT_ADVISORIES_TTL_SECS: u64 = 900;

/// Whether `url` is one of the built-in worker's endpoints, so the banner can say where a source
/// reads from without printing the URL.
pub fn is_worker_url(url: &str) -> bool {
    url.strip_prefix(WORKER_BASE_URL)
        .is_some_and(|path| path.starts_with('/'))
}

/// The fallback position source: TransitDocs' ASM map, used only after the Amtrak source fails or
/// returns nothing. Env `AMTRAK_FALLBACK_ASM` (default **on**) and `AMTRAK_FALLBACK_ASM_URL`
/// (default [`crate::sources::asm::DEFAULT_ASM_URL`]; an explicitly empty URL turns it off).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FallbackConfig {
    /// Map URL, or `None` when the fallback is off.
    pub asm_url: Option<String>,
}

impl FallbackConfig {
    /// Parses the fallback settings from the process environment.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] for an `AMTRAK_FALLBACK_ASM` value that is not a recognised on/off
    /// word.
    pub fn from_env() -> Result<FallbackConfig, ConfigError> {
        FallbackConfig::from_map(|key| std::env::var(key).ok())
    }

    /// Parses the fallback settings from an injected environment lookup.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] for an `AMTRAK_FALLBACK_ASM` value that is not a recognised on/off
    /// word.
    pub fn from_map<F: Fn(&str) -> Option<String>>(get: F) -> Result<FallbackConfig, ConfigError> {
        let enabled = parse_flag(&get, "AMTRAK_FALLBACK_ASM", true)?;
        let asm_url = enabled
            .then(|| {
                source_url(
                    &get,
                    "AMTRAK_FALLBACK_ASM_URL",
                    crate::sources::asm::DEFAULT_ASM_URL,
                )
            })
            .flatten();
        Ok(FallbackConfig { asm_url })
    }
}

/// Debounced early track refreshes that `train` and `station` queries on trip updates request.
///
/// The service queues them for the browser worker's track poller. Env
/// `AMTRAK_TRACKS_DEBOUNCE_SECS` (default 5), `AMTRAK_TRACKS_MIN_GAP_SECS` (default 90), and
/// `AMTRAK_TRACKS_MAX_EARLY` (default 24). The base interval and lead-time profile belong to the
/// worker, which reads them itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EarlyRefreshConfig {
    /// Quiet period that collapses a burst of requests into one refresh.
    pub debounce: Duration,
    /// Minimum time between early refreshes of one train.
    pub min_gap: Duration,
    /// Most trains one early flush may release.
    pub max_per_flush: usize,
}

impl EarlyRefreshConfig {
    /// Parses the early-refresh tuning from the process environment.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming a value that is not a whole number.
    pub fn from_env() -> Result<EarlyRefreshConfig, ConfigError> {
        EarlyRefreshConfig::from_map(|key| std::env::var(key).ok())
    }

    /// Parses the early-refresh tuning from an injected environment lookup.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming a value that is not a whole number.
    pub fn from_map<F: Fn(&str) -> Option<String>>(
        get: F,
    ) -> Result<EarlyRefreshConfig, ConfigError> {
        use crate::schedule::{DEFAULT_DEBOUNCE, DEFAULT_MAX_PER_FLUSH, DEFAULT_MIN_GAP};
        // A blank value (a Compose pass-through such as `AMTRAK_TRACKS_MAX_EARLY=`) is unset,
        // as it is for the browser worker that reads the same variables.
        let get = |key: &str| get(key).filter(|value| !value.trim().is_empty());
        let secs = |key, default: Duration| {
            parse_u64(&get, key, default.as_secs()).map(Duration::from_secs)
        };
        let max_per_flush = parse_u64(
            &get,
            "AMTRAK_TRACKS_MAX_EARLY",
            DEFAULT_MAX_PER_FLUSH as u64,
        )?;
        Ok(EarlyRefreshConfig {
            debounce: secs("AMTRAK_TRACKS_DEBOUNCE_SECS", DEFAULT_DEBOUNCE)?,
            min_gap: secs("AMTRAK_TRACKS_MIN_GAP_SECS", DEFAULT_MIN_GAP)?,
            max_per_flush: usize::try_from(max_per_flush).unwrap_or(usize::MAX),
        })
    }
}

/// How many finalized generations the store keeps once a newer one is current.
///
/// A superseded generation is deleted once it has been superseded for `retain_superseded`, or
/// as soon as more than `max_generations` exist, whichever comes first. The byte budget applies
/// on top of both. The current feed set is never deleted by any of the three limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenerationRetention {
    /// `0` disables the unique-byte cap.
    pub budget_bytes: u64,
    pub retain_superseded: Duration,
    /// At least `1`; the current generation always counts toward it.
    pub max_generations: usize,
}

impl Default for GenerationRetention {
    fn default() -> Self {
        Self {
            budget_bytes: DEFAULT_GENERATION_BUDGET_BYTES,
            retain_superseded: Duration::from_secs(DEFAULT_GENERATION_RETAIN_SECS),
            max_generations: DEFAULT_GENERATION_MAX,
        }
    }
}

/// Configuration for the best-effort Service Alerts & Notices advisory scraper.
///
/// The scraper is supplementary and fails open, so this config only tunes where and how often it
/// runs and whether it runs at all — it never affects whether a generation publishes.
#[derive(Clone, Debug)]
pub struct AdvisoryConfig {
    /// Advisories page URL. Env `AMTRAK_ADVISORIES_URL` (default the built-in browser worker,
    /// [`DEFAULT_ADVISORIES_URL`]).
    pub url: String,
    /// Minimum interval between page fetches. Env `AMTRAK_ADVISORIES_TTL_SECS` (default 900).
    pub ttl: Duration,
    /// Whether the advisory scraper is wired in. Env `AMTRAK_ADVISORIES` (default **on**;
    /// `0`/`false`/`off`/`no` turns it off, and any other unrecognised value is a startup error).
    /// On by default because the browser worker ships in the image (`docs/one-container.md`, D2).
    /// Without a reachable worker the scraper fails open and the base alerts still publish.
    pub enabled: bool,
}

impl AdvisoryConfig {
    /// Reads advisory configuration from the process environment.
    pub fn from_env() -> Result<AdvisoryConfig, ConfigError> {
        AdvisoryConfig::from_map(|key| std::env::var(key).ok())
    }

    /// Parses advisory configuration from an injected environment lookup (deterministic in tests).
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] naming the malformed environment field: a non-numeric TTL, or an
    /// `AMTRAK_ADVISORIES` value that is not a recognised on/off word.
    pub fn from_map<F: Fn(&str) -> Option<String>>(get: F) -> Result<AdvisoryConfig, ConfigError> {
        let url =
            get("AMTRAK_ADVISORIES_URL").unwrap_or_else(|| DEFAULT_ADVISORIES_URL.to_string());
        let ttl_secs = parse_u64(
            &get,
            "AMTRAK_ADVISORIES_TTL_SECS",
            DEFAULT_ADVISORIES_TTL_SECS,
        )?;
        let enabled = parse_flag(&get, "AMTRAK_ADVISORIES", true)?;
        Ok(AdvisoryConfig {
            url,
            ttl: Duration::from_secs(ttl_secs),
            enabled,
        })
    }
}

const DEFAULT_TRACKS_REFRESH_SECS: u64 = 60;
const DEFAULT_TRACKS_MAX_AGE_SECS: u64 = 300;
const DEFAULT_TRACKS_REQUEST_TIMEOUT_SECS: u64 = 10;
/// How long an Amtrak track stays published after the stop's latest time. The status document
/// often drops `departure.track` once the train has left; this covers that gap.
const DEFAULT_TRACKS_RETAIN_GRACE_SECS: u64 = 900;
const DEFAULT_STOP_NAMES_REFRESH_SECS: u64 = 1_209_600;
const DEFAULT_RAILDATA_BASE: &str = "https://raildata.njtransit.com/api/TrainData";
const DEFAULT_HARTFORD_URL: &str = "https://hartfordline.com/connecting-train-status/";
const DEFAULT_HARTFORD_STOP: &str = "NHV";
/// RailData stations where both Amtrak and NJ Transit have scheduled stops, north to south.
///
/// Codes are the Appendix V 2-character codes in NJ Transit's Rail Real-time Data Web API.
/// Philadelphia is included because the Atlantic City Line and Amtrak both stop at 30th Street.
/// North Philadelphia (`NF`) is not: Amtrak's Keystone stops there, and NJ Transit does not.
/// Wilmington, Baltimore, BWI, New Carrollton, and Washington appear as stop codes on Amtrak
/// itineraries in that API, and NJ Transit does not operate those stations.
const DEFAULT_NJT_STATIONS: &str = "NY,NP,NA,MP,NB,PJ,TR,PH";
/// Platform tracks taken from published track maps: New York Penn 1–21, Newark Penn A and 1–5,
/// New Haven Union's platform tracks (track 6 has no platform). Other shared stations have no
/// published inventory, so a track RailData or the Hartford board reports is added when it is seen.
const DEFAULT_TRACK_PLATFORMS: &str = "NYP=1-21;NWK=A,1-5;NHV=1-4,8,10,12,14";

/// Live platform/track enrichment. Default **on** and fail-open: a board failure never fails a
/// generation, and a source without its credentials or URL is simply skipped.
///
/// NJ Transit data is read only through the operator's registered RailData account, so the
/// credentials are the one secret here. `Debug` reports only whether they are set.
#[derive(Clone)]
pub struct TrackConfig {
    /// Env `AMTRAK_TRACKS` (`0` / `false` / `off` / `no` to turn off). Default on.
    pub enabled: bool,
    /// Interval between background board refreshes. Env `AMTRAK_TRACKS_REFRESH_SECS` (default 60).
    pub refresh_interval: Duration,
    /// Oldest board observation that may still be stamped. Env `AMTRAK_TRACKS_MAX_AGE_SECS`
    /// (default 300). Tracks are same-day data, so an expired board is dropped, never reused.
    pub max_age: Duration,
    /// Timeout for each board request. Env `AMTRAK_TRACKS_REQUEST_TIMEOUT_SECS` (default 10).
    pub request_timeout: Duration,
    /// RailData `TrainData` base URL. Env `AMTRAK_TRACKS_RAILDATA_BASE`.
    pub raildata_base: String,
    /// Registered RailData username. Env `NJT_RAILDATA_USERNAME`. Never written to the repo.
    pub njt_username: Option<String>,
    /// Registered RailData password. Env `NJT_RAILDATA_PASSWORD`.
    pub njt_password: Option<String>,
    /// NJT 2-character station codes to query. Env `AMTRAK_TRACKS_NJT_STATIONS`.
    pub njt_stations: Vec<String>,
    /// NJT station code → Amtrak GTFS `stop_id`. Env `AMTRAK_TRACKS_STATION_MAP` overrides or extends.
    pub station_map: Vec<(String, String)>,
    /// Env `AMTRAK_TRACKS_HARTFORD` (default on). Off leaves `hartford_url` unset whatever the URL.
    pub hartford_enabled: bool,
    /// Hartford Line board URL, or `None` when the source is off. Env `AMTRAK_TRACKS_HARTFORD_URL`
    /// (default the public board); an explicitly empty value also turns the source off.
    pub hartford_url: Option<String>,
    /// Amtrak `stop_id` for the Hartford board (New Haven Union). Env `AMTRAK_TRACKS_HARTFORD_STOP`.
    pub hartford_stop_id: String,
    /// Covered stations and their real tracks; each becomes a platform stop in the published
    /// static feed. Env `AMTRAK_TRACKS_PLATFORMS`. Tracks Amtrak later reports are added on top.
    pub platforms: crate::static_augment::PlatformTable,
    /// Env `AMTRAK_TRACKS_AMTRAK` (default on). Off leaves `amtrak_url` unset whatever the URL.
    pub amtrak_enabled: bool,
    /// Browser-worker URL serving Amtrak train-status JSON, or `None` when the source is off.
    /// Env `AMTRAK_TRACKS_AMTRAK_URL` (default the built-in worker, [`DEFAULT_AMTRAK_TRACKS_URL`]);
    /// an explicitly empty value also turns the source off.
    pub amtrak_url: Option<String>,
    /// How long to keep an Amtrak track after the stop's latest time.
    /// Env `AMTRAK_TRACKS_RETAIN_GRACE_SECS` (default 900).
    pub retain_grace: Duration,
    /// Env `AMTRAK_STOP_NAMES` (default on). Takes effect only with tracks and the Amtrak source on;
    /// see [`TrackConfig::names_enabled`].
    pub stop_names: bool,
    /// How often stop names are renewed from the worker's station names. Env
    /// `AMTRAK_STOP_NAMES_REFRESH_SECS` (default 1209600, 14 days).
    pub stop_names_refresh: Duration,
    /// The worker's `/stations.json`, derived from `amtrak_url` by replacing a trailing
    /// `/tracks.json`; `None` when that is not possible.
    pub stations_url: Option<String>,
}

impl fmt::Debug for TrackConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrackConfig")
            .field("enabled", &self.enabled)
            .field("refresh_interval", &self.refresh_interval)
            .field("max_age", &self.max_age)
            .field("request_timeout", &self.request_timeout)
            .field("raildata_base", &self.raildata_base)
            .field("njt_username_set", &self.njt_username.is_some())
            .field("njt_password_set", &self.njt_password.is_some())
            .field("njt_stations", &self.njt_stations)
            .field("station_map", &self.station_map)
            .field("hartford_enabled", &self.hartford_enabled)
            .field("hartford_url", &self.hartford_url)
            .field("hartford_stop_id", &self.hartford_stop_id)
            .field("platforms", &self.platforms)
            .field("amtrak_enabled", &self.amtrak_enabled)
            .field("amtrak_url", &self.amtrak_url)
            .field("retain_grace", &self.retain_grace)
            .field("stop_names", &self.stop_names)
            .field("stop_names_refresh", &self.stop_names_refresh)
            .field("stations_url", &self.stations_url)
            .finish()
    }
}

impl TrackConfig {
    /// Reads track enrichment configuration from the process environment.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] naming a malformed or zero duration, station list, station map,
    /// or a password set without a username (and the reverse).
    pub fn from_env() -> Result<TrackConfig, ConfigError> {
        TrackConfig::from_map(|key| std::env::var(key).ok())
    }

    /// Parses track configuration from an injected environment lookup.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] naming the malformed environment field.
    pub fn from_map<F: Fn(&str) -> Option<String>>(get: F) -> Result<TrackConfig, ConfigError> {
        let enabled = parse_flag(&get, "AMTRAK_TRACKS", true)?;
        let refresh_interval = positive_secs(
            &get,
            "AMTRAK_TRACKS_REFRESH_SECS",
            DEFAULT_TRACKS_REFRESH_SECS,
        )?;
        let max_age = positive_secs(
            &get,
            "AMTRAK_TRACKS_MAX_AGE_SECS",
            DEFAULT_TRACKS_MAX_AGE_SECS,
        )?;
        let request_timeout = positive_secs(
            &get,
            "AMTRAK_TRACKS_REQUEST_TIMEOUT_SECS",
            DEFAULT_TRACKS_REQUEST_TIMEOUT_SECS,
        )?;
        let raildata_base =
            get("AMTRAK_TRACKS_RAILDATA_BASE").unwrap_or_else(|| DEFAULT_RAILDATA_BASE.to_string());
        let njt_username = nonempty(get("NJT_RAILDATA_USERNAME"));
        let njt_password = nonempty(get("NJT_RAILDATA_PASSWORD"));
        if njt_username.is_some() != njt_password.is_some() {
            return Err(ConfigError::new(
                "NJT_RAILDATA_USERNAME",
                "set both NJT_RAILDATA_USERNAME and NJT_RAILDATA_PASSWORD, or neither",
            ));
        }
        let mut station_map = default_njt_station_map();
        if let Some(raw) = get("AMTRAK_TRACKS_STATION_MAP") {
            merge_station_map(&mut station_map, &raw)?;
        }
        let njt_stations = split_csv(
            get("AMTRAK_TRACKS_NJT_STATIONS").unwrap_or_else(|| DEFAULT_NJT_STATIONS.to_string()),
        );
        for station in &njt_stations {
            if !station_map.iter().any(|(code, _)| code == station) {
                return Err(ConfigError::new(
                    "AMTRAK_TRACKS_NJT_STATIONS",
                    format!("{station} has no Amtrak stop in AMTRAK_TRACKS_STATION_MAP"),
                ));
            }
        }
        let hartford_stop_id = get("AMTRAK_TRACKS_HARTFORD_STOP")
            .unwrap_or_else(|| DEFAULT_HARTFORD_STOP.to_string())
            .trim()
            .to_uppercase();
        if hartford_stop_id.is_empty() {
            return Err(ConfigError::new(
                "AMTRAK_TRACKS_HARTFORD_STOP",
                "must not be empty",
            ));
        }
        let hartford_enabled = parse_flag(&get, "AMTRAK_TRACKS_HARTFORD", true)?;
        let hartford_url = hartford_enabled
            .then(|| source_url(&get, "AMTRAK_TRACKS_HARTFORD_URL", DEFAULT_HARTFORD_URL))
            .flatten();
        let platforms = crate::static_augment::PlatformTable::parse(
            &get("AMTRAK_TRACKS_PLATFORMS").unwrap_or_else(|| DEFAULT_TRACK_PLATFORMS.to_string()),
        )
        .map_err(|reason| ConfigError::new("AMTRAK_TRACKS_PLATFORMS", reason))?;
        let amtrak_enabled = parse_flag(&get, "AMTRAK_TRACKS_AMTRAK", true)?;
        let amtrak_url = amtrak_enabled
            .then(|| source_url(&get, "AMTRAK_TRACKS_AMTRAK_URL", DEFAULT_AMTRAK_TRACKS_URL))
            .flatten();
        let retain_grace = positive_secs(
            &get,
            "AMTRAK_TRACKS_RETAIN_GRACE_SECS",
            DEFAULT_TRACKS_RETAIN_GRACE_SECS,
        )?;
        let stop_names = parse_flag(&get, "AMTRAK_STOP_NAMES", true)?;
        let stop_names_refresh = positive_secs(
            &get,
            "AMTRAK_STOP_NAMES_REFRESH_SECS",
            DEFAULT_STOP_NAMES_REFRESH_SECS,
        )?;
        let stations_url = amtrak_url.as_deref().and_then(stations_url_for);
        Ok(TrackConfig {
            enabled,
            refresh_interval,
            max_age,
            request_timeout,
            raildata_base,
            njt_username,
            njt_password,
            njt_stations,
            station_map,
            hartford_enabled,
            hartford_url,
            hartford_stop_id,
            platforms,
            amtrak_enabled,
            amtrak_url,
            retain_grace,
            stop_names,
            stop_names_refresh,
            stations_url,
        })
    }

    /// Whether stops are renamed from the worker's station names: `AMTRAK_STOP_NAMES` on, with
    /// `AMTRAK_TRACKS` and `AMTRAK_TRACKS_AMTRAK` on.
    pub fn names_enabled(&self) -> bool {
        self.stop_names && self.enabled && self.amtrak_enabled
    }

    /// Registered RailData credentials, when both are configured.
    pub fn raildata_credentials(&self) -> Option<(&str, &str)> {
        Some((self.njt_username.as_deref()?, self.njt_password.as_deref()?))
    }
}

/// The worker's station-names URL for a train-status URL ending in `/tracks.json`.
pub fn stations_url_for(amtrak_url: &str) -> Option<String> {
    amtrak_url
        .strip_suffix("/tracks.json")
        .map(|base| format!("{base}/stations.json"))
}

/// A source URL: `default` when unset, `None` when explicitly empty (the pre-flag way to turn a
/// source off, kept so existing Compose overrides behave the same), otherwise the value.
fn source_url<F: Fn(&str) -> Option<String>>(
    get: &F,
    field: &str,
    default: &str,
) -> Option<String> {
    match get(field) {
        Some(value) if value.trim().is_empty() => None,
        Some(value) => Some(value),
        None => Some(default.to_string()),
    }
}

fn positive_secs<F: Fn(&str) -> Option<String>>(
    get: &F,
    field: &'static str,
    default: u64,
) -> Result<Duration, ConfigError> {
    let secs = parse_u64(get, field, default)?;
    if secs == 0 {
        return Err(ConfigError::new(field, "must be greater than zero"));
    }
    Ok(Duration::from_secs(secs))
}

/// An `http://` or `https://` base URL without a trailing slash; empty means unset.
fn parse_public_url(raw: Option<String>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw.map(|value| value.trim().to_string()) else {
        return Ok(None);
    };
    if raw.is_empty() {
        return Ok(None);
    }
    let rest = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"));
    if rest.is_none_or(|rest| {
        rest.trim_end_matches('/').is_empty() || rest.contains(char::is_whitespace)
    }) {
        return Err(ConfigError::new(
            "AMTRAK_PUBLIC_URL",
            "must be an http:// or https:// base URL",
        ));
    }
    Ok(Some(raw.trim_end_matches('/').to_string()))
}

fn parse_flag<F: Fn(&str) -> Option<String>>(
    get: &F,
    field: &'static str,
    default: bool,
) -> Result<bool, ConfigError> {
    match get(field) {
        None => Ok(default),
        Some(value) if value.trim().is_empty() => Ok(default),
        Some(value)
            if value == "1"
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("on")
                || value.eq_ignore_ascii_case("yes") =>
        {
            Ok(true)
        }
        Some(value)
            if value == "0"
                || value.eq_ignore_ascii_case("false")
                || value.eq_ignore_ascii_case("off")
                || value.eq_ignore_ascii_case("no") =>
        {
            Ok(false)
        }
        Some(value) => Err(ConfigError::new(
            field,
            format!("must be true or false, got {value:?}"),
        )),
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn split_csv(value: String) -> Vec<String> {
    value
        .split(',')
        .map(|entry| entry.trim().to_uppercase())
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn default_njt_station_map() -> Vec<(String, String)> {
    [
        ("NY", "NYP"),
        ("NP", "NWK"),
        ("NA", "EWR"),
        ("MP", "MET"),
        ("NB", "NBK"),
        ("PJ", "PJC"),
        ("TR", "TRE"),
        ("PH", "PHL"),
    ]
    .into_iter()
    .map(|(njt, amtrak)| (njt.to_string(), amtrak.to_string()))
    .collect()
}

fn merge_station_map(map: &mut Vec<(String, String)>, raw: &str) -> Result<(), ConfigError> {
    for entry in raw.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((njt, amtrak)) = entry.split_once('=') else {
            return Err(ConfigError::new(
                "AMTRAK_TRACKS_STATION_MAP",
                format!("entry {entry:?} must be NJT=AMTRAK"),
            ));
        };
        let njt = njt.trim().to_uppercase();
        let amtrak = amtrak.trim().to_uppercase();
        if njt.is_empty() || amtrak.is_empty() {
            return Err(ConfigError::new(
                "AMTRAK_TRACKS_STATION_MAP",
                format!("entry {entry:?} must be NJT=AMTRAK"),
            ));
        }
        if let Some(slot) = map.iter_mut().find(|(code, _)| code == &njt) {
            slot.1.clone_from(&amtrak);
        } else {
            map.push((njt, amtrak));
        }
    }
    Ok(())
}

/// Operator-provided service configuration before safety validation.
///
/// Call [`Config::validate`] before constructing network listeners or refresh
/// tasks. The unvalidated form exists so parsing failures and unsafe exposure
/// combinations can identify the responsible environment field.
#[derive(Clone, Debug)]
pub struct Config {
    pub static_url: String,
    pub output_dir: PathBuf,
    pub poll_interval: Duration,
    pub static_refresh_interval: Duration,
    pub filter_capital_corridor: bool,
    pub bind_addr: SocketAddr,
    pub allowed_peer_ips: BTreeSet<IpAddr>,
    /// CIDR ranges named in `AMTRAK_ALLOWED_PEER_IPS` (`10.0.0.0/8`, `fd12:3456::/32`), for a
    /// network where the peer's address changes on every deploy.
    pub allowed_peer_nets: BTreeSet<PeerNet>,
    /// `AMTRAK_ALLOWED_PEER_IPS` named the keyword `gateway`: admit this host's IPv4 default
    /// gateway, resolved once by [`Config::validate`]. Inside a container that is the address a
    /// request through a published port arrives from.
    pub allow_default_gateway: bool,
    pub freshness_limit: Duration,
    pub gtfs_validator_jar: PathBuf,
    /// `0` retains every generation. Any other value is the unique-byte cap.
    pub generation_budget_bytes: u64,
    /// Seconds a superseded generation stays addressable.
    pub generation_retain_secs: u64,
    /// Most generations kept, current included. Must be at least `1`.
    pub generation_max: u64,
    /// When set, a static ZIP whose SHA-256 already passed the validator is not
    /// sent through the Java CLI again.
    pub validator_cache: bool,
    /// Base URL printed in the startup banner, for a listener reached through a published port.
    /// Env `AMTRAK_PUBLIC_URL`; display only, never used for routing or access.
    pub public_url: Option<String>,
}

/// Configuration proven safe enough to construct the service.
///
/// Validation guarantees a usable static URL, positive refresh intervals, a
/// provisioned pinned GTFS validator, and an explicit access policy for every
/// non-loopback listener.
#[derive(Clone, Debug)]
pub struct ValidatedConfig {
    pub static_url: String,
    pub output_dir: PathBuf,
    pub poll_interval: Duration,
    pub static_refresh_interval: Duration,
    pub filter_capital_corridor: bool,
    pub bind_addr: SocketAddr,
    pub freshness_limit: Duration,
    pub gtfs_validator_jar: PathBuf,
    pub access_policy: AccessPolicy,
    pub generation_retention: GenerationRetention,
    pub validator_cache: bool,
    pub public_url: Option<String>,
}

/// A CIDR range of transport peers, such as `10.0.0.0/8` or `fd12:3456::/32`.
///
/// The network address is stored with its host bits cleared, so `10.1.2.3/8` and `10.0.0.0/8` are
/// the same range. A prefix of 0 is refused: a range that admits every peer is no allowlist.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PeerNet {
    network: IpAddr,
    prefix: u8,
}

impl PeerNet {
    /// Parses `address/prefix`. The error says what is wrong with the entry, without its field name.
    fn parse(entry: &str) -> Result<Self, String> {
        let (address, prefix) = entry
            .split_once('/')
            .ok_or_else(|| "is not an address/prefix range".to_string())?;
        let address: IpAddr = address
            .trim()
            .parse()
            .map_err(|error| format!("has an invalid address: {error}"))?;
        let width: u8 = if address.is_ipv4() { 32 } else { 128 };
        let prefix: u8 = prefix
            .trim()
            .parse()
            .map_err(|_| format!("has a prefix that is not a number from 1 to {width}"))?;
        if prefix == 0 {
            return Err(
                "has prefix 0, which admits every peer; list the ranges you trust".to_string(),
            );
        }
        if prefix > width {
            return Err(format!("has prefix {prefix}, but the longest is {width}"));
        }
        Ok(Self {
            network: mask_address(address, prefix),
            prefix,
        })
    }

    /// Whether `peer` is in this range. An IPv4-mapped IPv6 peer (`::ffff:a.b.c.d`, how a
    /// dual-stack listener reports an IPv4 client) counts as its IPv4 address.
    fn contains(&self, peer: IpAddr) -> bool {
        let peer = canonical_peer(peer);
        match (self.network, peer) {
            (IpAddr::V4(_), IpAddr::V4(_)) | (IpAddr::V6(_), IpAddr::V6(_)) => {
                mask_address(peer, self.prefix) == self.network
            }
            _ => false,
        }
    }
}

impl fmt::Display for PeerNet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.network, self.prefix)
    }
}

/// `address` with every bit after the first `prefix` cleared. `prefix` must not exceed the
/// address width (32 for IPv4, 128 for IPv6).
fn mask_address(address: IpAddr, prefix: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask))
        }
        IpAddr::V6(v6) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
        }
    }
}

/// An IPv4-mapped IPv6 peer as its IPv4 address; any other peer unchanged.
fn canonical_peer(peer: IpAddr) -> IpAddr {
    match peer {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(peer, IpAddr::V4),
        IpAddr::V4(_) => peer,
    }
}

/// Transport-peer policy for protected HTTP routes.
///
/// An empty allowlist admits loopback peers only. A non-empty allowlist admits
/// exactly its exact addresses and the peers inside its ranges; forwarded identity
/// headers are outside this contract.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccessPolicy {
    allowed_peer_ips: BTreeSet<IpAddr>,
    allowed_peer_nets: BTreeSet<PeerNet>,
}

impl AccessPolicy {
    /// Who may read the protected routes, for the startup banner.
    pub fn describe(&self) -> String {
        if self.allowed_peer_ips.is_empty() && self.allowed_peer_nets.is_empty() {
            return "loopback clients only".to_string();
        }
        let peers: Vec<String> = self
            .allowed_peer_ips
            .iter()
            .map(ToString::to_string)
            .chain(self.allowed_peer_nets.iter().map(ToString::to_string))
            .collect();
        format!("only {}", peers.join(", "))
    }

    #[cfg(test)]
    pub(crate) fn from_allowed_ips_for_test(allowed_peer_ips: BTreeSet<IpAddr>) -> Self {
        Self {
            allowed_peer_ips,
            allowed_peer_nets: BTreeSet::new(),
        }
    }
}

/// Result of evaluating a direct transport peer against [`AccessPolicy`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessDecision {
    Allow,
    Deny,
}

/// Field-specific configuration validation failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigError {
    field: &'static str,
    reason: String,
}

impl ConfigError {
    fn new(field: &'static str, reason: impl Into<String>) -> Self {
        Self {
            field,
            reason: reason.into(),
        }
    }

    /// `AMTRAK_ROLE` named a three-container role, which no longer exists.
    pub fn removed_role() -> Self {
        Self::new(
            "AMTRAK_ROLE",
            "the three-container roles were removed; unset AMTRAK_ROLE and run the one \
             amtrak-gtfs-rt container (README \"Upgrading from the three-container layout\")",
        )
    }

    /// Returns the environment field responsible for this failure.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "binary error inspection API is exercised by tests"
        )
    )]
    pub fn field(&self) -> &'static str {
        self.field
    }

    /// Returns the actionable reason the field was rejected.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "binary error inspection API is exercised by tests"
        )
    )]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "invalid {}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Parses service configuration from the process environment.
    ///
    /// # Errors
    ///
    /// Returns a field-specific string when an environment value cannot be
    /// parsed. Safety checks that require the complete configuration are
    /// performed by [`Config::validate`].
    pub fn from_env() -> Result<Config, ConfigError> {
        Config::from_map(|key| std::env::var(key).ok())
    }

    /// Parses service configuration from an injected environment lookup.
    ///
    /// This entry point keeps configuration parsing deterministic in tests and
    /// other embedding contexts.
    ///
    /// # Errors
    ///
    /// Returns a string naming the malformed environment field.
    pub fn from_map<F: Fn(&str) -> Option<String>>(get: F) -> Result<Config, ConfigError> {
        let static_url = get("AMTRAK_STATIC_URL").unwrap_or_else(|| DEFAULT_STATIC_URL.to_string());
        let output_dir = get("AMTRAK_OUTPUT_DIR")
            .unwrap_or_else(|| "./out".to_string())
            .into();
        let poll_secs = parse_u64(&get, "AMTRAK_POLL_SECS", 45)?;
        let static_refresh_secs = parse_u64(&get, "AMTRAK_STATIC_REFRESH_SECS", 86_400)?;
        let filter_capital_corridor = parse_flag(&get, "AMTRAK_FILTER_CAPITAL_CORRIDOR", false)?;
        let bind_addr = get("AMTRAK_BIND_ADDR")
            .unwrap_or_else(|| "127.0.0.1:8080".to_string())
            .parse::<SocketAddr>()
            .map_err(|error| ConfigError::new("AMTRAK_BIND_ADDR", error.to_string()))?;
        let PeerEntries {
            ips: allowed_peer_ips,
            nets: allowed_peer_nets,
            gateway: allow_default_gateway,
        } = parse_peer_ips(get("AMTRAK_ALLOWED_PEER_IPS"))?;
        let gtfs_validator_jar = get("AMTRAK_GTFS_VALIDATOR_JAR")
            .unwrap_or_else(|| DEFAULT_VALIDATOR_JAR.to_string())
            .into();
        let generation_budget_bytes = parse_u64(
            &get,
            "AMTRAK_GENERATION_BUDGET_BYTES",
            DEFAULT_GENERATION_BUDGET_BYTES,
        )?;
        let generation_retain_secs = parse_u64(
            &get,
            "AMTRAK_GENERATION_RETAIN_SECS",
            DEFAULT_GENERATION_RETAIN_SECS,
        )?;
        let generation_max =
            parse_u64(&get, "AMTRAK_GENERATION_MAX", DEFAULT_GENERATION_MAX as u64)?;
        let validator_cache = parse_flag(&get, "AMTRAK_VALIDATOR_CACHE", true)?;
        let public_url = parse_public_url(get("AMTRAK_PUBLIC_URL"))?;
        Ok(Config {
            static_url,
            output_dir,
            poll_interval: Duration::from_secs(poll_secs),
            static_refresh_interval: Duration::from_secs(static_refresh_secs),
            filter_capital_corridor,
            bind_addr,
            allowed_peer_ips,
            allowed_peer_nets,
            allow_default_gateway,
            freshness_limit: Duration::from_secs(300),
            gtfs_validator_jar,
            generation_budget_bytes,
            generation_retain_secs,
            generation_max,
            validator_cache,
            public_url,
        })
    }

    /// Converts parsed settings into configuration safe for service startup.
    ///
    /// The default is loopback-only. Binding a non-loopback address requires a
    /// non-empty allowlist (exact IPs or the `gateway` keyword), preventing an
    /// omitted policy from exposing feeds publicly. `gateway` is resolved here,
    /// from `/proc/net/route`; with no default route it admits nobody, so the
    /// policy stays loopback-only. The validator probe confirms the pinned CLI
    /// artifact and Java 17 or newer before any feed can be accepted.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming the empty, unsafe, missing, unreadable,
    /// unpinned, or operationally unavailable field.
    pub fn validate(self) -> Result<ValidatedConfig, ConfigError> {
        self.validate_with(probe_validator_runtime, default_gateway)
    }

    #[cfg(test)]
    fn validate_with_probe<P>(self, probe: P) -> Result<ValidatedConfig, ConfigError>
    where
        P: FnOnce(&Path) -> Result<(), ConfigError>,
    {
        self.validate_with(probe, || None)
    }

    fn validate_with<P, G>(self, probe: P, gateway: G) -> Result<ValidatedConfig, ConfigError>
    where
        P: FnOnce(&Path) -> Result<(), ConfigError>,
        G: FnOnce() -> Option<Ipv4Addr>,
    {
        validate_static_url(&self.static_url)?;
        if self.output_dir.as_os_str().is_empty() {
            return Err(ConfigError::new("AMTRAK_OUTPUT_DIR", "must not be empty"));
        }
        if self.poll_interval.is_zero() {
            return Err(ConfigError::new(
                "AMTRAK_POLL_SECS",
                "must be greater than zero",
            ));
        }
        if self.static_refresh_interval.is_zero() {
            return Err(ConfigError::new(
                "AMTRAK_STATIC_REFRESH_SECS",
                "must be greater than zero",
            ));
        }
        if self.freshness_limit != Duration::from_secs(300) {
            return Err(ConfigError::new(
                "freshness_limit",
                "must remain fixed at 300 seconds for this service contract",
            ));
        }
        if !self.bind_addr.ip().is_loopback()
            && self.allowed_peer_ips.is_empty()
            && self.allowed_peer_nets.is_empty()
            && !self.allow_default_gateway
        {
            return Err(ConfigError::new(
                "AMTRAK_ALLOWED_PEER_IPS",
                "is required when AMTRAK_BIND_ADDR is not loopback",
            ));
        }
        let max_generations = usize::try_from(self.generation_max)
            .ok()
            .filter(|max| *max >= 1)
            .ok_or_else(|| ConfigError::new("AMTRAK_GENERATION_MAX", "must be at least 1"))?;
        probe(&self.gtfs_validator_jar)?;
        let mut allowed_peer_ips = self.allowed_peer_ips;
        if self.allow_default_gateway {
            match gateway() {
                Some(address) => {
                    tracing::info!(gateway = %address, "AMTRAK_ALLOWED_PEER_IPS gateway resolved");
                    allowed_peer_ips.insert(IpAddr::V4(address));
                }
                None => tracing::warn!(
                    "AMTRAK_ALLOWED_PEER_IPS names gateway, but there is no IPv4 default route; \
                     the keyword admits nobody"
                ),
            }
        }

        Ok(ValidatedConfig {
            static_url: self.static_url,
            output_dir: self.output_dir,
            poll_interval: self.poll_interval,
            static_refresh_interval: self.static_refresh_interval,
            filter_capital_corridor: self.filter_capital_corridor,
            bind_addr: self.bind_addr,
            freshness_limit: self.freshness_limit,
            gtfs_validator_jar: self.gtfs_validator_jar,
            access_policy: AccessPolicy {
                allowed_peer_ips,
                allowed_peer_nets: self.allowed_peer_nets,
            },
            generation_retention: GenerationRetention {
                budget_bytes: self.generation_budget_bytes,
                retain_superseded: Duration::from_secs(self.generation_retain_secs),
                max_generations,
            },
            validator_cache: self.validator_cache,
            public_url: self.public_url,
        })
    }
}

/// Evaluates the direct socket peer for a protected route.
///
/// Forwarding headers are deliberately absent from this interface. An empty
/// policy admits loopback peers, while a configured policy admits only its
/// exact addresses and the peers inside its ranges. An IPv4-mapped IPv6 peer is
/// judged as its IPv4 address.
pub fn authorize(policy: &AccessPolicy, peer: IpAddr) -> AccessDecision {
    let peer = canonical_peer(peer);
    let allowed = if policy.allowed_peer_ips.is_empty() && policy.allowed_peer_nets.is_empty() {
        peer.is_loopback()
    } else {
        policy.allowed_peer_ips.contains(&peer)
            || policy
                .allowed_peer_nets
                .iter()
                .any(|net| net.contains(peer))
    };
    if allowed {
        AccessDecision::Allow
    } else {
        AccessDecision::Deny
    }
}

fn validate_static_url(value: &str) -> Result<(), ConfigError> {
    let parsed = reqwest::Url::parse(value)
        .map_err(|error| ConfigError::new("AMTRAK_STATIC_URL", error.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ConfigError::new(
            "AMTRAK_STATIC_URL",
            "scheme must be http or https",
        ));
    }
    if parsed.host_str().is_none() {
        return Err(ConfigError::new("AMTRAK_STATIC_URL", "must include a host"));
    }
    Ok(())
}

/// Allowlist keyword for the IPv4 default gateway (the container image's default).
pub const GATEWAY_KEYWORD: &str = "gateway";

/// What `AMTRAK_ALLOWED_PEER_IPS` named: exact addresses, CIDR ranges, and whether the `gateway`
/// keyword was among them.
struct PeerEntries {
    ips: BTreeSet<IpAddr>,
    nets: BTreeSet<PeerNet>,
    gateway: bool,
}

fn parse_peer_ips(value: Option<String>) -> Result<PeerEntries, ConfigError> {
    let mut entries = PeerEntries {
        ips: BTreeSet::new(),
        nets: BTreeSet::new(),
        gateway: false,
    };
    let Some(value) = value else {
        return Ok(entries);
    };
    if value.trim().is_empty() {
        return Ok(entries);
    }
    for entry in value.split(',').map(str::trim) {
        if entry.eq_ignore_ascii_case(GATEWAY_KEYWORD) {
            entries.gateway = true;
        } else if entry.contains('/') {
            let net = PeerNet::parse(entry).map_err(|reason| {
                ConfigError::new(
                    "AMTRAK_ALLOWED_PEER_IPS",
                    format!("entry {entry:?} {reason}"),
                )
            })?;
            entries.nets.insert(net);
        } else {
            let address = entry.parse().map_err(|error| {
                ConfigError::new(
                    "AMTRAK_ALLOWED_PEER_IPS",
                    format!("entry {entry:?} is invalid: {error}"),
                )
            })?;
            entries.ips.insert(address);
        }
    }
    Ok(entries)
}

/// This host's IPv4 default gateway, read from `/proc/net/route`. `None` off Linux or with no
/// default route (for example `docker run --network none`).
fn default_gateway() -> Option<Ipv4Addr> {
    std::fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|table| parse_default_gateway(&table))
}

/// The gateway of the first up default route in a `/proc/net/route` table.
///
/// Columns are whitespace-separated; `Destination` and `Gateway` are 32-bit hex in host
/// (little-endian on every platform the image ships for) byte order, and `Flags` must carry
/// `RTF_UP | RTF_GATEWAY`.
pub fn parse_default_gateway(table: &str) -> Option<Ipv4Addr> {
    const RTF_UP_GATEWAY: u32 = 0x1 | 0x2;
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (destination, gateway, flags) = (fields.get(1)?, fields.get(2)?, fields.get(3)?);
        let flags = u32::from_str_radix(flags, 16).ok()?;
        if *destination != "00000000" || flags & RTF_UP_GATEWAY != RTF_UP_GATEWAY {
            return None;
        }
        let raw = u32::from_str_radix(gateway, 16).ok()?;
        Some(Ipv4Addr::from(raw.to_le_bytes()))
    })
}

fn probe_validator_runtime(path: &Path) -> Result<(), ConfigError> {
    let digest = sha256_file(path).map_err(|error| {
        ConfigError::new(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            format!("{} is not a readable file: {error}", path.display()),
        )
    })?;
    if !validator_digest_is_approved(&digest) {
        return Err(ConfigError::new(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            format!("must match an approved MobilityData {REQUIRED_VALIDATOR_VERSION} CLI SHA-256"),
        ));
    }

    let output = run_with_timeout(Command::new("java").arg("--version"), PROBE_TIMEOUT, true)
        .map_err(|reason| ConfigError::new("AMTRAK_GTFS_VALIDATOR_JAR", reason))?;
    let version_output = String::from_utf8_lossy(if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    });
    let java_major = parse_java_major(&version_output).ok_or_else(|| {
        ConfigError::new(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            "could not determine the Java runtime version",
        )
    })?;
    if java_major < MINIMUM_JAVA_MAJOR {
        return Err(ConfigError::new(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            format!("requires Java {MINIMUM_JAVA_MAJOR} or newer; found {java_major}"),
        ));
    }
    run_with_timeout(
        Command::new("java").arg("-jar").arg(path).arg("--help"),
        PROBE_TIMEOUT,
        false,
    )
    .map_err(|reason| ConfigError::new("AMTRAK_GTFS_VALIDATOR_JAR", reason))?;
    Ok(())
}

fn validator_digest_is_approved(digest: &str) -> bool {
    digest == OFFICIAL_VALIDATOR_SHA256 || digest == HARDENED_VALIDATOR_SHA256
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let bytes_read = file.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(Debug)]
struct CommandOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_with_timeout(
    command: &mut Command,
    timeout: Duration,
    capture_output: bool,
) -> Result<CommandOutput, String> {
    if capture_output {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child
                    .wait_with_output()
                    .map_err(|error| format!("{program} output could not be read: {error}"))?;
                if !status.success() {
                    return Err(format!("{program} exited unsuccessfully"));
                }
                return Ok(CommandOutput {
                    stdout: output.stdout,
                    stderr: output.stderr,
                });
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{program} exceeded the {} second timeout",
                    timeout.as_secs()
                ));
            }
            Err(error) => return Err(format!("{program} status could not be read: {error}")),
        }
    }
}

fn parse_java_major(output: &str) -> Option<u32> {
    output
        .split(|character: char| !character.is_ascii_digit() && character != '.')
        .find(|token| {
            token
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit())
        })
        .and_then(|version| version.split('.').next())
        .and_then(|major| major.parse().ok())
}

fn parse_u64<F: Fn(&str) -> Option<String>>(
    get: &F,
    key: &str,
    default: u64,
) -> Result<u64, ConfigError> {
    match get(key) {
        Some(value) => value
            .parse::<u64>()
            .map_err(|error| ConfigError::new(env_field(key), error.to_string())),
        None => Ok(default),
    }
}

fn env_field(key: &str) -> &'static str {
    match key {
        "AMTRAK_POLL_SECS" => "AMTRAK_POLL_SECS",
        "AMTRAK_STATIC_REFRESH_SECS" => "AMTRAK_STATIC_REFRESH_SECS",
        "AMTRAK_GENERATION_BUDGET_BYTES" => "AMTRAK_GENERATION_BUDGET_BYTES",
        "AMTRAK_GENERATION_RETAIN_SECS" => "AMTRAK_GENERATION_RETAIN_SECS",
        "AMTRAK_GENERATION_MAX" => "AMTRAK_GENERATION_MAX",
        "AMTRAK_VALIDATOR_CACHE" => "AMTRAK_VALIDATOR_CACHE",
        "AMTRAK_TRACKS_DEBOUNCE_SECS" => "AMTRAK_TRACKS_DEBOUNCE_SECS",
        "AMTRAK_TRACKS_MIN_GAP_SECS" => "AMTRAK_TRACKS_MIN_GAP_SECS",
        "AMTRAK_TRACKS_MAX_EARLY" => "AMTRAK_TRACKS_MAX_EARLY",
        _ => "configuration",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // R1.1/R2.1 support (task 1.1): advisory config defaults **off** (the direct www fetch is
    // Akamai-blocked, so it is inert until an operator supplies a reachable source), and honors
    // URL/TTL/enable overrides.
    #[test]
    fn advisory_config_defaults_and_overrides() {
        let defaults = AdvisoryConfig::from_map(|_| None).unwrap();
        assert_eq!(
            defaults.url,
            "http://127.0.0.1:8081/service-alerts-and-notices"
        );
        assert_eq!(defaults.url, DEFAULT_ADVISORIES_URL);
        assert_eq!(defaults.ttl, Duration::from_secs(900));
        assert!(defaults.enabled); // default ON: the browser worker ships in the image
        for (raw, enabled) in [("", true), ("yes", true), ("off", false), ("0", false)] {
            let config =
                AdvisoryConfig::from_map(|key| (key == "AMTRAK_ADVISORIES").then(|| raw.into()))
                    .unwrap();
            assert_eq!(config.enabled, enabled, "{raw:?}");
        }
        let error =
            AdvisoryConfig::from_map(|key| (key == "AMTRAK_ADVISORIES").then(|| "maybe".into()))
                .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_ADVISORIES");

        let overridden = AdvisoryConfig::from_map(|key| match key {
            "AMTRAK_ADVISORIES_URL" => Some("http://svc/adv".to_string()),
            "AMTRAK_ADVISORIES_TTL_SECS" => Some("60".to_string()),
            "AMTRAK_ADVISORIES" => Some("on".to_string()),
            _ => None,
        })
        .unwrap();
        assert_eq!(overridden.url, "http://svc/adv");
        assert_eq!(overridden.ttl, Duration::from_secs(60));
        assert!(overridden.enabled); // opt-in via on/true/1

        // A non-numeric TTL is a named error.
        assert!(AdvisoryConfig::from_map(
            |key| (key == "AMTRAK_ADVISORIES_TTL_SECS").then(|| "soon".to_string())
        )
        .is_err());
    }

    #[test]
    fn track_config_defaults_on_and_maps_shared_stations() {
        let defaults = TrackConfig::from_map(|_| None).unwrap();
        assert!(defaults.enabled);
        for (raw, enabled) in [("", true), ("on", true), ("off", false), ("0", false)] {
            let config =
                TrackConfig::from_map(|key| (key == "AMTRAK_TRACKS").then(|| raw.to_string()))
                    .unwrap();
            assert_eq!(config.enabled, enabled, "{raw:?}");
        }
        let error = TrackConfig::from_map(|key| (key == "AMTRAK_TRACKS").then(|| "maybe".into()))
            .err()
            .unwrap();
        assert_eq!(error.field(), "AMTRAK_TRACKS");
        assert_eq!(defaults.refresh_interval, Duration::from_secs(60));
        assert_eq!(defaults.max_age, Duration::from_secs(300));
        assert_eq!(defaults.request_timeout, Duration::from_secs(10));
        assert_eq!(
            defaults.raildata_base,
            "https://raildata.njtransit.com/api/TrainData"
        );
        assert_eq!(
            defaults.njt_stations,
            vec!["NY", "NP", "NA", "MP", "NB", "PJ", "TR", "PH"]
        );
        let mapped: Vec<(&str, &str)> = defaults
            .station_map
            .iter()
            .map(|(njt, amtrak)| (njt.as_str(), amtrak.as_str()))
            .collect();
        assert_eq!(
            mapped,
            vec![
                ("NY", "NYP"),
                ("NP", "NWK"),
                ("NA", "EWR"),
                ("MP", "MET"),
                ("NB", "NBK"),
                ("PJ", "PJC"),
                ("TR", "TRE"),
                ("PH", "PHL"),
            ]
        );
        assert!(defaults.platforms.contains("NYP", "21"));
        assert!(defaults.platforms.contains("NWK", "A"));
        assert!(defaults.platforms.contains("NHV", "14"));
        assert!(!defaults.platforms.contains("NHV", "6"));
        assert!(!defaults.platforms.contains("TRE", "1"));
        assert_eq!(
            defaults.amtrak_url.as_deref(),
            Some("http://127.0.0.1:8081/tracks.json")
        );
        assert!(defaults.amtrak_enabled);
        assert!(defaults.hartford_enabled);
        assert_eq!(defaults.retain_grace, Duration::from_secs(900));
        assert_eq!(
            TrackConfig::from_map(
                |key| (key == "AMTRAK_TRACKS_PLATFORMS").then(|| "NWK=TBD".into())
            )
            .unwrap_err()
            .field(),
            "AMTRAK_TRACKS_PLATFORMS"
        );
        assert!(defaults
            .station_map
            .iter()
            .any(|(njt, amtrak)| njt == "NP" && amtrak == "NWK"));
        assert!(defaults
            .station_map
            .iter()
            .any(|(njt, amtrak)| njt == "NY" && amtrak == "NYP"));
        assert_eq!(defaults.hartford_stop_id, "NHV");
        assert!(defaults.hartford_url.is_some());
        assert!(defaults.njt_username.is_none());

        let enabled = TrackConfig::from_map(|key| match key {
            "AMTRAK_TRACKS" => Some("on".into()),
            "AMTRAK_TRACKS_STATION_MAP" => Some("NP=NWK,PH=PHL".into()),
            "AMTRAK_TRACKS_NJT_STATIONS" => Some("np, ph".into()),
            "AMTRAK_TRACKS_HARTFORD_URL" => Some("".into()),
            "NJT_RAILDATA_USERNAME" => Some("user".into()),
            "NJT_RAILDATA_PASSWORD" => Some("secret".into()),
            _ => None,
        })
        .unwrap();
        assert!(enabled.enabled);
        assert_eq!(enabled.njt_stations, vec!["NP", "PH"]);
        assert!(enabled
            .station_map
            .iter()
            .any(|(njt, amtrak)| njt == "PH" && amtrak == "PHL"));
        assert!(enabled.hartford_url.is_none());
        assert_eq!(enabled.njt_username.as_deref(), Some("user"));
        let rendered = format!("{enabled:?}");
        assert!(rendered.contains("njt_password_set: true"));
        assert!(!rendered.contains("secret"));

        assert!(TrackConfig::from_map(
            |key| (key == "NJT_RAILDATA_PASSWORD").then(|| "only-password".into())
        )
        .is_err());
        assert!(TrackConfig::from_map(
            |key| (key == "AMTRAK_TRACKS_STATION_MAP").then(|| "NP".into())
        )
        .is_err());
        assert!(TrackConfig::from_map(
            |key| (key == "AMTRAK_TRACKS_NJT_STATIONS").then(|| "ZZ".into())
        )
        .is_err());
        for field in [
            "AMTRAK_TRACKS_REFRESH_SECS",
            "AMTRAK_TRACKS_MAX_AGE_SECS",
            "AMTRAK_TRACKS_REQUEST_TIMEOUT_SECS",
            "AMTRAK_TRACKS_RETAIN_GRACE_SECS",
        ] {
            let error =
                TrackConfig::from_map(|key| (key == field).then(|| "0".into())).unwrap_err();
            assert_eq!(error.field(), field);
        }
    }

    #[test]
    fn stations_url_derivation() {
        assert_eq!(
            stations_url_for("http://127.0.0.1:8081/tracks.json").as_deref(),
            Some("http://127.0.0.1:8081/stations.json")
        );
        assert_eq!(stations_url_for("http://x/other"), None);
        let defaults = TrackConfig::from_map(map(&[])).unwrap();
        assert_eq!(
            defaults.stations_url.as_deref(),
            Some("http://127.0.0.1:8081/stations.json")
        );
        let custom =
            TrackConfig::from_map(map(&[("AMTRAK_TRACKS_AMTRAK_URL", "http://worker/other")]))
                .unwrap();
        assert!(custom.stations_url.is_none());
    }

    #[test]
    fn stop_names_flag_and_refresh_default_and_gating() {
        let defaults = TrackConfig::from_map(map(&[])).unwrap();
        assert!(defaults.stop_names && defaults.names_enabled());
        assert_eq!(defaults.stop_names_refresh, Duration::from_secs(1_209_600));
        let off = TrackConfig::from_map(map(&[("AMTRAK_STOP_NAMES", "off")])).unwrap();
        assert!(!off.stop_names && !off.names_enabled());
        for gate in ["AMTRAK_TRACKS", "AMTRAK_TRACKS_AMTRAK"] {
            let gated = TrackConfig::from_map(map(&[(gate, "off")])).unwrap();
            assert!(gated.stop_names && !gated.names_enabled(), "{gate}");
        }
        let custom =
            TrackConfig::from_map(map(&[("AMTRAK_STOP_NAMES_REFRESH_SECS", "60")])).unwrap();
        assert_eq!(custom.stop_names_refresh, Duration::from_secs(60));
        let error =
            TrackConfig::from_map(map(&[("AMTRAK_STOP_NAMES_REFRESH_SECS", "0")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_STOP_NAMES_REFRESH_SECS");
        let error = TrackConfig::from_map(map(&[("AMTRAK_STOP_NAMES", "maybe")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_STOP_NAMES");
    }

    #[test]
    fn track_source_flags_turn_each_source_off_and_urls_override() {
        // The flag wins over a URL: off means the source is never configured.
        let off = TrackConfig::from_map(map(&[
            ("AMTRAK_TRACKS_AMTRAK", "off"),
            ("AMTRAK_TRACKS_AMTRAK_URL", "http://worker/tracks.json"),
            ("AMTRAK_TRACKS_HARTFORD", "no"),
            ("AMTRAK_TRACKS_HARTFORD_URL", "http://board/"),
        ]))
        .unwrap();
        assert!(!off.amtrak_enabled);
        assert!(off.amtrak_url.is_none());
        assert!(!off.hartford_enabled);
        assert!(off.hartford_url.is_none());

        // With the flag on (the default), a URL override wins over the built-in worker.
        let custom = TrackConfig::from_map(map(&[
            ("AMTRAK_TRACKS_AMTRAK_URL", "http://worker/tracks.json"),
            ("AMTRAK_TRACKS_HARTFORD_URL", "http://board/"),
        ]))
        .unwrap();
        assert_eq!(
            custom.amtrak_url.as_deref(),
            Some("http://worker/tracks.json")
        );
        assert_eq!(custom.hartford_url.as_deref(), Some("http://board/"));

        // An explicitly empty URL still skips the source, as before the flags existed.
        let empty = TrackConfig::from_map(map(&[
            ("AMTRAK_TRACKS_AMTRAK_URL", ""),
            ("AMTRAK_TRACKS_HARTFORD_URL", " "),
        ]))
        .unwrap();
        assert!(empty.amtrak_enabled);
        assert!(empty.amtrak_url.is_none());
        assert!(empty.hartford_url.is_none());

        for field in ["AMTRAK_TRACKS_AMTRAK", "AMTRAK_TRACKS_HARTFORD"] {
            let error = TrackConfig::from_map(map(&[(field, "sometimes")])).unwrap_err();
            assert_eq!(error.field(), field);
        }
    }

    #[test]
    fn capital_corridor_filter_is_a_strict_flag() {
        for (raw, filter) in [("on", true), ("1", true), ("off", false), ("", false)] {
            let config = Config::from_map(map(&[("AMTRAK_FILTER_CAPITAL_CORRIDOR", raw)])).unwrap();
            assert_eq!(config.filter_capital_corridor, filter, "{raw:?}");
        }
        let error =
            Config::from_map(map(&[("AMTRAK_FILTER_CAPITAL_CORRIDOR", "maybe")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_FILTER_CAPITAL_CORRIDOR");
    }
    use std::collections::HashMap;

    fn map(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let values: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |key: &str| values.get(key).cloned()
    }

    #[test]
    fn defaults_apply_when_env_absent() {
        let config = Config::from_map(map(&[])).unwrap();
        assert_eq!(config.static_url, DEFAULT_STATIC_URL);
        assert_eq!(config.output_dir, PathBuf::from("./out"));
        assert_eq!(config.poll_interval, Duration::from_secs(45));
        assert_eq!(config.static_refresh_interval, Duration::from_secs(86_400));
        assert!(!config.filter_capital_corridor);
        assert_eq!(config.bind_addr, "127.0.0.1:8080".parse().unwrap());
        assert!(config.allowed_peer_ips.is_empty());
        assert_eq!(config.freshness_limit, Duration::from_secs(300));
        assert_eq!(
            config.gtfs_validator_jar,
            PathBuf::from(DEFAULT_VALIDATOR_JAR)
        );
        assert_eq!(
            config.generation_budget_bytes,
            DEFAULT_GENERATION_BUDGET_BYTES
        );
        assert!(config.validator_cache);
    }

    #[test]
    fn public_url_is_an_optional_http_base() {
        assert_eq!(Config::from_map(map(&[])).unwrap().public_url, None);
        assert_eq!(
            Config::from_map(map(&[("AMTRAK_PUBLIC_URL", " ")]))
                .unwrap()
                .public_url,
            None
        );
        assert_eq!(
            Config::from_map(map(&[("AMTRAK_PUBLIC_URL", "http://127.0.0.1:8090/")]))
                .unwrap()
                .public_url
                .as_deref(),
            Some("http://127.0.0.1:8090")
        );
        for bad in ["127.0.0.1:8090", "ftp://host", "http://", "http://a b"] {
            let error = Config::from_map(map(&[("AMTRAK_PUBLIC_URL", bad)])).unwrap_err();
            assert_eq!(error.field(), "AMTRAK_PUBLIC_URL", "{bad}");
        }
    }

    #[test]
    fn generation_budget_and_validator_cache_are_configurable() {
        let unlimited = Config::from_map(map(&[
            ("AMTRAK_GENERATION_BUDGET_BYTES", "0"),
            ("AMTRAK_VALIDATOR_CACHE", "off"),
        ]))
        .unwrap();
        assert_eq!(unlimited.generation_budget_bytes, 0);
        assert!(!unlimited.validator_cache);

        let error =
            Config::from_map(map(&[("AMTRAK_GENERATION_BUDGET_BYTES", "lots")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_GENERATION_BUDGET_BYTES");
        let error = Config::from_map(map(&[("AMTRAK_VALIDATOR_CACHE", "maybe")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_VALIDATOR_CACHE");
    }

    #[test]
    fn generation_retention_defaults_overrides_and_rejects_a_zero_cap() {
        let defaults = Config::from_map(map(&[]))
            .unwrap()
            .validate_with_probe(|_| Ok(()))
            .unwrap();
        assert_eq!(
            defaults.generation_retention,
            GenerationRetention::default()
        );
        assert_eq!(
            defaults.generation_retention.retain_superseded,
            Duration::from_secs(600)
        );
        assert_eq!(defaults.generation_retention.max_generations, 20);

        let tuned = Config::from_map(map(&[
            ("AMTRAK_GENERATION_RETAIN_SECS", "120"),
            ("AMTRAK_GENERATION_MAX", "5"),
            ("AMTRAK_GENERATION_BUDGET_BYTES", "0"),
        ]))
        .unwrap()
        .validate_with_probe(|_| Ok(()))
        .unwrap();
        assert_eq!(
            tuned.generation_retention,
            GenerationRetention {
                budget_bytes: 0,
                retain_superseded: Duration::from_secs(120),
                max_generations: 5,
            }
        );

        let error = Config::from_map(map(&[("AMTRAK_GENERATION_MAX", "0")]))
            .unwrap()
            .validate_with_probe(|_| Ok(()))
            .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_GENERATION_MAX");
        let error =
            Config::from_map(map(&[("AMTRAK_GENERATION_RETAIN_SECS", "soon")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_GENERATION_RETAIN_SECS");
    }

    #[test]
    fn env_overrides_apply() {
        let config = Config::from_map(map(&[
            ("AMTRAK_POLL_SECS", "10"),
            ("AMTRAK_FILTER_CAPITAL_CORRIDOR", "true"),
            ("AMTRAK_BIND_ADDR", "127.0.0.1:9000"),
            ("AMTRAK_ALLOWED_PEER_IPS", "127.0.0.1, 10.0.0.4"),
            (
                "AMTRAK_GTFS_VALIDATOR_JAR",
                "/opt/gtfs-validator-v8.0.1-cli.jar",
            ),
        ]))
        .unwrap();
        assert_eq!(config.poll_interval, Duration::from_secs(10));
        assert!(config.filter_capital_corridor);
        assert_eq!(config.bind_addr, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(config.allowed_peer_ips.len(), 2);
        assert_eq!(
            config.gtfs_validator_jar,
            PathBuf::from("/opt/gtfs-validator-v8.0.1-cli.jar")
        );
    }

    #[test]
    fn invalid_number_errors() {
        let error = Config::from_map(map(&[("AMTRAK_POLL_SECS", "abc")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_POLL_SECS");
    }

    fn validated(pairs: &[(&str, &str)]) -> Result<ValidatedConfig, ConfigError> {
        Config::from_map(map(pairs))
            .unwrap()
            .validate_with_probe(|_| Ok(()))
    }

    #[test]
    fn validation_accepts_loopback_default_and_exact_non_loopback_policy() {
        let local = validated(&[]).unwrap();
        assert_eq!(local.static_url, DEFAULT_STATIC_URL);
        assert_eq!(local.output_dir, PathBuf::from("./out"));
        assert_eq!(local.poll_interval, Duration::from_secs(45));
        assert_eq!(local.static_refresh_interval, Duration::from_secs(86_400));
        assert!(!local.filter_capital_corridor);
        assert_eq!(local.bind_addr, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(local.freshness_limit, Duration::from_secs(300));
        assert_eq!(
            local.gtfs_validator_jar,
            PathBuf::from(DEFAULT_VALIDATOR_JAR)
        );
        assert_eq!(
            authorize(&local.access_policy, "127.0.0.1".parse().unwrap()),
            AccessDecision::Allow
        );
        assert_eq!(
            authorize(&local.access_policy, "10.0.0.4".parse().unwrap()),
            AccessDecision::Deny
        );

        let internal = validated(&[
            ("AMTRAK_BIND_ADDR", "0.0.0.0:8080"),
            ("AMTRAK_ALLOWED_PEER_IPS", "10.0.0.4"),
        ])
        .unwrap();
        assert_eq!(
            authorize(&internal.access_policy, "10.0.0.4".parse().unwrap()),
            AccessDecision::Allow
        );
        assert_eq!(
            authorize(&internal.access_policy, "127.0.0.1".parse().unwrap()),
            AccessDecision::Deny
        );
    }

    #[test]
    fn validation_rejects_unsafe_and_malformed_fields_with_the_field_name() {
        let unsafe_bind = validated(&[("AMTRAK_BIND_ADDR", "0.0.0.0:8080")]).unwrap_err();
        assert_eq!(unsafe_bind.field(), "AMTRAK_ALLOWED_PEER_IPS");

        let invalid_url = validated(&[("AMTRAK_STATIC_URL", "not a URL")]).unwrap_err();
        assert_eq!(invalid_url.field(), "AMTRAK_STATIC_URL");

        let zero_poll = validated(&[("AMTRAK_POLL_SECS", "0")]).unwrap_err();
        assert_eq!(zero_poll.field(), "AMTRAK_POLL_SECS");

        let peers =
            Config::from_map(map(&[("AMTRAK_ALLOWED_PEER_IPS", "10.0.0.4,nope")])).unwrap_err();
        assert_eq!(peers.field(), "AMTRAK_ALLOWED_PEER_IPS");
    }

    #[test]
    fn gateway_keyword_admits_the_resolved_default_gateway_only() {
        let config = Config::from_map(map(&[
            ("AMTRAK_BIND_ADDR", "0.0.0.0:8080"),
            ("AMTRAK_ALLOWED_PEER_IPS", "Gateway, 10.0.0.4"),
        ]))
        .unwrap();
        assert!(config.allow_default_gateway);
        assert_eq!(config.allowed_peer_ips.len(), 1);
        let resolved = config
            .clone()
            .validate_with(|_| Ok(()), || Some(Ipv4Addr::new(172, 17, 0, 1)))
            .unwrap();
        for (peer, decision) in [
            ("172.17.0.1", AccessDecision::Allow),
            ("10.0.0.4", AccessDecision::Allow),
            ("172.17.0.2", AccessDecision::Deny),
            ("127.0.0.1", AccessDecision::Deny),
        ] {
            assert_eq!(
                authorize(&resolved.access_policy, peer.parse().unwrap()),
                decision,
                "{peer}"
            );
        }
        assert_eq!(
            resolved.access_policy.describe(),
            "only 10.0.0.4, 172.17.0.1"
        );
    }

    fn policy_for(peers: &str) -> AccessPolicy {
        Config::from_map(map(&[
            ("AMTRAK_BIND_ADDR", "[::]:8080"),
            ("AMTRAK_ALLOWED_PEER_IPS", peers),
        ]))
        .unwrap()
        .validate_with(|_| Ok(()), || None)
        .unwrap()
        .access_policy
    }

    fn decide(policy: &AccessPolicy, peer: &str) -> AccessDecision {
        authorize(policy, peer.parse().unwrap())
    }

    #[test]
    fn ranges_mix_with_exact_addresses_and_the_gateway_keyword() {
        let config = Config::from_map(map(&[
            ("AMTRAK_BIND_ADDR", "0.0.0.0:8080"),
            (
                "AMTRAK_ALLOWED_PEER_IPS",
                "gateway, 10.0.0.4, 10.8.0.0/16, fd12:3456::/32",
            ),
        ]))
        .unwrap();
        assert!(config.allow_default_gateway);
        assert_eq!(config.allowed_peer_ips.len(), 1);
        assert_eq!(config.allowed_peer_nets.len(), 2);
        let resolved = config
            .validate_with(|_| Ok(()), || Some(Ipv4Addr::new(172, 17, 0, 1)))
            .unwrap();
        assert_eq!(
            resolved.access_policy.describe(),
            "only 10.0.0.4, 172.17.0.1, 10.8.0.0/16, fd12:3456::/32"
        );
    }

    #[test]
    fn a_range_alone_is_enough_for_a_non_loopback_bind() {
        let policy = policy_for("10.0.0.0/8");
        assert_eq!(decide(&policy, "10.200.1.9"), AccessDecision::Allow);
        assert_eq!(decide(&policy, "11.0.0.1"), AccessDecision::Deny);
        assert_eq!(decide(&policy, "127.0.0.1"), AccessDecision::Deny);
    }

    #[test]
    fn ipv4_ranges_admit_exactly_their_addresses() {
        let policy = policy_for("192.168.4.0/24");
        for (peer, decision) in [
            ("192.168.4.0", AccessDecision::Allow),
            ("192.168.4.1", AccessDecision::Allow),
            ("192.168.4.255", AccessDecision::Allow),
            ("192.168.3.255", AccessDecision::Deny),
            ("192.168.5.0", AccessDecision::Deny),
            ("10.0.0.1", AccessDecision::Deny),
        ] {
            assert_eq!(decide(&policy, peer), decision, "{peer}");
        }
        let single = policy_for("203.0.113.7/32");
        assert_eq!(decide(&single, "203.0.113.7"), AccessDecision::Allow);
        assert_eq!(decide(&single, "203.0.113.8"), AccessDecision::Deny);
    }

    #[test]
    fn ipv6_ranges_admit_exactly_their_addresses() {
        let policy = policy_for("fd12:3456::/32");
        for (peer, decision) in [
            ("fd12:3456::1", AccessDecision::Allow),
            (
                "fd12:3456:ffff:ffff:ffff:ffff:ffff:ffff",
                AccessDecision::Allow,
            ),
            ("fd12:3455:ffff::1", AccessDecision::Deny),
            ("fd12:3457::1", AccessDecision::Deny),
            ("::1", AccessDecision::Deny),
            ("10.0.0.1", AccessDecision::Deny),
        ] {
            assert_eq!(decide(&policy, peer), decision, "{peer}");
        }
        let single = policy_for("fd00::7/128");
        assert_eq!(decide(&single, "fd00::7"), AccessDecision::Allow);
        assert_eq!(decide(&single, "fd00::8"), AccessDecision::Deny);
    }

    #[test]
    fn an_ipv4_mapped_peer_is_judged_as_its_ipv4_address() {
        let ranged = policy_for("10.0.0.0/8");
        assert_eq!(decide(&ranged, "::ffff:10.1.2.3"), AccessDecision::Allow);
        assert_eq!(decide(&ranged, "::ffff:11.1.2.3"), AccessDecision::Deny);
        let exact = policy_for("10.0.0.4");
        assert_eq!(decide(&exact, "::ffff:10.0.0.4"), AccessDecision::Allow);
        assert_eq!(decide(&exact, "::ffff:10.0.0.5"), AccessDecision::Deny);
        let v6_only = policy_for("fd12:3456::/32");
        assert_eq!(decide(&v6_only, "::ffff:10.1.2.3"), AccessDecision::Deny);
        let local = Config::from_map(map(&[]))
            .unwrap()
            .validate_with(|_| Ok(()), || None)
            .unwrap();
        assert_eq!(
            authorize(&local.access_policy, "::ffff:127.0.0.1".parse().unwrap()),
            AccessDecision::Allow
        );
    }

    #[test]
    fn host_bits_in_a_range_are_cleared() {
        let policy = policy_for("10.1.2.3/8");
        assert_eq!(policy.describe(), "only 10.0.0.0/8");
        assert_eq!(decide(&policy, "10.9.9.9"), AccessDecision::Allow);
        assert_eq!(
            policy_for("10.0.0.0/8, 10.7.7.7/8").describe(),
            "only 10.0.0.0/8"
        );
    }

    #[test]
    fn a_range_that_admits_every_peer_is_refused() {
        for entry in ["0.0.0.0/0", "::/0", "10.0.0.0/0", "10.0.0.4, 0.0.0.0/0"] {
            let error = Config::from_map(map(&[
                ("AMTRAK_BIND_ADDR", "0.0.0.0:8080"),
                ("AMTRAK_ALLOWED_PEER_IPS", entry),
            ]))
            .unwrap_err();
            assert_eq!(error.field(), "AMTRAK_ALLOWED_PEER_IPS", "{entry}");
            assert!(error.reason().contains("admits every peer"), "{entry}");
        }
    }

    #[test]
    fn a_malformed_range_is_refused_and_named() {
        for (entry, fragment) in [
            ("10.0.0.0/33", "prefix 33"),
            ("fd00::/129", "prefix 129"),
            ("10.0.0.0/abc", "not a number"),
            ("10.0.0.0/", "not a number"),
            ("10.0.0.0/-1", "not a number"),
            ("/8", "invalid address"),
            ("nope/8", "invalid address"),
            ("10.0.0/8", "invalid address"),
        ] {
            let error = Config::from_map(map(&[("AMTRAK_ALLOWED_PEER_IPS", entry)])).unwrap_err();
            assert_eq!(error.field(), "AMTRAK_ALLOWED_PEER_IPS", "{entry}");
            assert!(
                error.reason().contains(entry),
                "{entry}: {}",
                error.reason()
            );
            assert!(
                error.reason().contains(fragment),
                "{entry}: {}",
                error.reason()
            );
        }
    }

    #[test]
    fn a_range_does_not_stand_in_for_an_empty_allowlist() {
        let error = Config::from_map(map(&[("AMTRAK_BIND_ADDR", "0.0.0.0:8080")]))
            .unwrap()
            .validate_with(|_| Ok(()), || None)
            .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_ALLOWED_PEER_IPS");
    }

    #[test]
    fn gateway_keyword_without_a_default_route_stays_loopback_only() {
        let resolved = Config::from_map(map(&[
            ("AMTRAK_BIND_ADDR", "0.0.0.0:8080"),
            ("AMTRAK_ALLOWED_PEER_IPS", "gateway"),
        ]))
        .unwrap()
        .validate_with(|_| Ok(()), || None)
        .unwrap();
        assert_eq!(
            authorize(&resolved.access_policy, "127.0.0.1".parse().unwrap()),
            AccessDecision::Allow
        );
        assert_eq!(
            authorize(&resolved.access_policy, "172.17.0.1".parse().unwrap()),
            AccessDecision::Deny
        );
    }

    #[test]
    fn default_gateway_is_read_from_the_route_table() {
        let table =
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                     eth0\t0000F0AC\t00000000\t0001\t0\t0\t0\t00F0FFFF\t0\t0\t0\n\
                     eth0\t00000000\t0100F0AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert_eq!(
            parse_default_gateway(table),
            Some(Ipv4Addr::new(172, 240, 0, 1))
        );
        let down = "Iface\tDestination\tGateway\tFlags\neth0\t00000000\t0100F0AC\t0002\n";
        assert_eq!(parse_default_gateway(down), None);
        assert_eq!(parse_default_gateway("Iface\tDestination\n"), None);
        assert_eq!(parse_default_gateway(""), None);
    }

    #[test]
    fn validation_propagates_validator_probe_failures() {
        let error = Config::from_map(map(&[]))
            .unwrap()
            .validate_with_probe(|_| {
                Err(ConfigError::new(
                    "AMTRAK_GTFS_VALIDATOR_JAR",
                    "Java runtime is unavailable",
                ))
            })
            .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_GTFS_VALIDATOR_JAR");
        assert!(error.reason().contains("Java"));
    }

    #[test]
    fn production_validation_rejects_missing_validator_artifact() {
        let error = Config::from_map(map(&[(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            "/definitely/missing/gtfs-validator-v8.0.1-cli.jar",
        )]))
        .unwrap()
        .validate()
        .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_GTFS_VALIDATOR_JAR");
        assert!(error.reason().contains("readable file"));
    }

    #[test]
    fn production_validation_rejects_wrong_validator_bytes_even_with_pinned_name() {
        let path = std::env::temp_dir().join(format!(
            "gtfs-validator-8.0.1-cli-{}.jar",
            std::process::id()
        ));
        std::fs::write(&path, b"not a jar").unwrap();
        let error = Config::from_map(map(&[(
            "AMTRAK_GTFS_VALIDATOR_JAR",
            path.to_str().unwrap(),
        )]))
        .unwrap()
        .validate()
        .unwrap_err();
        std::fs::remove_file(path).unwrap();
        assert_eq!(error.field(), "AMTRAK_GTFS_VALIDATOR_JAR");
        assert!(error.reason().contains("SHA-256"));
    }

    #[test]
    fn java_major_parser_accepts_documented_version_formats() {
        assert_eq!(parse_java_major("openjdk 17.0.12 2024-07-16"), Some(17));
        assert_eq!(parse_java_major("java 21.0.5 2024-10-15 LTS"), Some(21));
        assert_eq!(parse_java_major("unparseable"), None);
    }

    #[test]
    fn sha256_file_hashes_bytes_without_external_utilities() {
        let path = std::env::temp_dir().join(format!("sha256-file-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let digest = sha256_file(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn official_and_hardened_validator_digests_are_approved() {
        assert!(validator_digest_is_approved(OFFICIAL_VALIDATOR_SHA256));
        assert!(validator_digest_is_approved(HARDENED_VALIDATOR_SHA256));
        assert!(!validator_digest_is_approved(&"0".repeat(64)));
    }

    #[test]
    fn the_asm_fallback_is_on_by_default_and_each_flag_turns_it_off() {
        let on = FallbackConfig::from_map(|_| None).unwrap();
        assert_eq!(
            on.asm_url.as_deref(),
            Some(crate::sources::asm::DEFAULT_ASM_URL)
        );
        for off in ["off", "false", "0", "no"] {
            let config = FallbackConfig::from_map(map(&[("AMTRAK_FALLBACK_ASM", off)])).unwrap();
            assert_eq!(config.asm_url, None, "{off}");
        }
        let empty = FallbackConfig::from_map(map(&[("AMTRAK_FALLBACK_ASM_URL", "")])).unwrap();
        assert_eq!(empty.asm_url, None);
        let custom =
            FallbackConfig::from_map(map(&[("AMTRAK_FALLBACK_ASM_URL", "http://asm.test/map")]))
                .unwrap();
        assert_eq!(custom.asm_url.as_deref(), Some("http://asm.test/map"));
        let error = FallbackConfig::from_map(map(&[("AMTRAK_FALLBACK_ASM", "maybe")])).unwrap_err();
        assert_eq!(error.field(), "AMTRAK_FALLBACK_ASM");
    }

    #[test]
    fn early_refresh_tuning_defaults_and_overrides() {
        let defaults = EarlyRefreshConfig::from_map(|_| None).unwrap();
        assert_eq!(defaults.debounce, Duration::from_secs(5));
        assert_eq!(defaults.min_gap, Duration::from_secs(90));
        assert_eq!(defaults.max_per_flush, 24);
        let tuned = EarlyRefreshConfig::from_map(map(&[
            ("AMTRAK_TRACKS_DEBOUNCE_SECS", "2"),
            ("AMTRAK_TRACKS_MIN_GAP_SECS", "30"),
            ("AMTRAK_TRACKS_MAX_EARLY", "8"),
        ]))
        .unwrap();
        assert_eq!(tuned.debounce, Duration::from_secs(2));
        assert_eq!(tuned.min_gap, Duration::from_secs(30));
        assert_eq!(tuned.max_per_flush, 8);
        let error = EarlyRefreshConfig::from_map(map(&[("AMTRAK_TRACKS_DEBOUNCE_SECS", "soon")]))
            .unwrap_err();
        assert_eq!(error.field(), "AMTRAK_TRACKS_DEBOUNCE_SECS");
        let blank = EarlyRefreshConfig::from_map(map(&[
            ("AMTRAK_TRACKS_DEBOUNCE_SECS", ""),
            ("AMTRAK_TRACKS_MAX_EARLY", "  "),
        ]))
        .unwrap();
        assert_eq!(blank, defaults);
    }

    #[test]
    fn subprocess_probe_is_bounded() {
        let error = run_with_timeout(
            Command::new("sh").args(["-c", "sleep 1"]),
            Duration::from_millis(10),
            false,
        )
        .unwrap_err();
        assert!(error.contains("timeout"));
    }
}
