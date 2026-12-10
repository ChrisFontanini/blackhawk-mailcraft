// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Track in RISER, for the Blackhawk build of MailCraft (the `riser` feature): the client of
//! RISER's email-tracking endpoints, and where that build's updates come from.
//!
//! - **Only to the RISER this build names** ([`settings`]: `MAILCRAFT_RISER_URL` and
//!   `MAILCRAFT_RISER_SCOPE` as the build was given them; a build without both has no RISER and
//!   offers nothing), over HTTPS (plain `http` only to this machine, for the tests). The crate's
//!   own HTTP client sends no cookie or referrer; the only credential is the RISER access token.
//! - **What is sent** is the email's Internet Message-ID and the record it is filed on: RISER
//!   finds the email in the caller's own mailbox itself. No message text, address or attachment
//!   leaves from here.
//! - **The token** is minted from the account's own Microsoft refresh token for RISER's scope
//!   ([`mint`]), held in memory only ([`Held`]), and minted again when it runs out or RISER says
//!   401 (once). A refresh token the endpoint hands back in place of the one given comes back in
//!   [`Outcome::refresh`], for the window to keep where it keeps the account's sign-in; nothing
//!   here stores anything. Neither appears in an error, a log line or `Debug`.
//! - **The answers are hostile**: at most [`MAX_ANSWER`] bytes ([`MAX_WHOAMI`] for who is signed
//!   in, whose answer lists permissions) in [`PATIENCE`], no redirects, read strictly: an answer
//!   that isn't the shape RISER documents is [`Failure::Garbled`]. Identifiers are checked before
//!   they go into an address, names are cleaned and capped before they are shown.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mailcraft_model::OAuth;
use mailcraft_model::sync::{FRESH_MARGIN, Tokens};
use serde_json::{Map, Value, json};

use crate::NetError;
use crate::http::{self, Request, Url};
use crate::oauth::{self, Endpoints, Resource};

/// Where the Blackhawk build's releases are published: the only repository its updates come
/// from (`update::latest`).
pub const RELEASES: &str = "https://github.com/ChrisFontanini/blackhawk-mailcraft";

/// Blackhawk's release keys (base64 ed25519 public keys, 32 bytes each), from
/// `MAILCRAFT_RELEASE_KEYS` as the build was given it, comma-separated: the key in use and a
/// spare. More than two are not read. A key of the upstream project's is never one of them,
/// whatever the build was given, so an upstream release never passes for Blackhawk's. Without the
/// variable there is no key, and nothing is ever downloaded.
pub const RELEASE_KEYS: [&str; 2] = [blackhawk_key(0), blackhawk_key(1)];

/// The upstream project's release keys, which this build never takes.
const UPSTREAM_KEYS: [&str; 2] = ["Mu5RF5oJpFhDGfa5wpgznC39tDC8vbUbyNkiAMdluPQ=", "XV6WRgW06/mGhZCHhFVKMIEZDmLevQduZPLSj/UW5zI="];

const BUILD_KEYS: &str = match option_env!("MAILCRAFT_RELEASE_KEYS") {
    Some(keys) => keys,
    None => "",
};

/// Key `n` of the build's list, or nothing when it is one of upstream's.
const fn blackhawk_key(n: usize) -> &'static str {
    let key = key_of(BUILD_KEYS, n);
    if same(key, UPSTREAM_KEYS[0]) || same(key, UPSTREAM_KEYS[1]) { "" } else { key }
}

/// Field `n` (from 0) of the comma-separated `list`, trimmed; empty when there is none.
pub(crate) const fn key_of(list: &'static str, n: usize) -> &'static str {
    let mut rest = list.as_bytes();
    let (mut field, mut start, mut len, mut at) = (0usize, 0usize, 0usize, 0usize);
    while let Some((byte, tail)) = rest.split_first() {
        if *byte == b',' {
            if field == n {
                break;
            }
            field += 1;
            start = at + 1;
            len = 0;
        } else {
            len += 1;
        }
        at += 1;
        rest = tail;
    }
    if field != n {
        return "";
    }
    let Some((_, from)) = list.as_bytes().split_at_checked(start) else { return "" };
    let Some((bytes, _)) = from.split_at_checked(len) else { return "" };
    match std::str::from_utf8(bytes.trim_ascii()) {
        Ok(key) => key,
        Err(_) => "",
    }
}

/// Whether `a` and `b` are the same text (in a constant).
const fn same(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.split_first(), b.split_first()) {
            (None, None) => return true,
            (Some((x, ar)), Some((y, br))) if *x == *y => {
                a = ar;
                b = br;
            }
            _ => return false,
        }
    }
}

/// How long connecting may take, and so may the answer.
pub const PATIENCE: Duration = Duration::from_secs(15);
/// Most bytes of an answer read: a status, a track, a page of records or the tables.
pub const MAX_ANSWER: usize = 64 * 1024;
/// Most bytes of who is signed in: RISER lists the caller's permissions with it.
pub const MAX_WHOAMI: usize = 512 * 1024;
/// Records asked for at a time (RISER takes 25 at most).
pub const PAGE_SIZE: u32 = 10;
/// The last page asked for (RISER's own bound).
pub const MAX_PAGE: u32 = 1000;
/// The longest search sent (RISER takes 400 characters).
pub const MAX_SEARCH: usize = 400;
/// The longest Internet Message-ID sent, angle brackets included (RISER takes 2048).
pub const MAX_MESSAGE_ID: usize = 2048;
/// Most tables taken from RISER's list.
const MAX_TARGETS: usize = 500;
/// The longest name shown of a table, a record or a person, and of RISER's reason.
const MAX_SHOWN: usize = 200;
/// The longest identifier taken (a UUID is 36).
const MAX_ID: usize = 64;
/// The longest table name taken.
const MAX_ENTITY: usize = 100;

/// RISER as this build names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// RISER's address, without a trailing `/`: its API is under `/v1`, its record pages under `/e`.
    pub base: String,
    /// What a token for RISER is asked for (`api://<RISER_Backend>/access_as_user`).
    pub scope: String,
    /// The directory RISER's API is registered in (a single-tenant API): its tokens are always
    /// asked for there, never at `/common`.
    pub tenant: String,
}

/// This build's RISER: `MAILCRAFT_RISER_URL`, `MAILCRAFT_RISER_SCOPE` and `MAILCRAFT_RISER_TENANT`
/// as the build was given them. `None` when one is missing or isn't one
/// ([`Settings::from_build`]): such a build offers no Track in RISER.
pub fn settings() -> Option<Settings> {
    Settings::from_build(option_env!("MAILCRAFT_RISER_URL"), option_env!("MAILCRAFT_RISER_SCOPE"), option_env!("MAILCRAFT_RISER_TENANT"))
}

impl Settings {
    /// The settings `url`, `scope` and `tenant` make: an `https://` address with no query or
    /// fragment; one scope (printable, no spaces, 300 characters at most); and one directory, a
    /// GUID or a domain (letters, digits, `-` and `.`), not one of the names that stand for many
    /// (`common`, `organizations`, `consumers`).
    pub fn from_build(url: Option<&str>, scope: Option<&str>, tenant: Option<&str>) -> Option<Settings> {
        let base = url?.trim().trim_end_matches('/');
        let https = base.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
        if !https || base.contains(['?', '#']) || Url::parse(base).is_err() {
            return None;
        }
        let scope = scope?.trim();
        if scope.is_empty() || scope.len() > 300 || !scope.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let tenant = tenant?.trim().to_ascii_lowercase();
        let label = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-');
        let named = tenant.len() <= 253
            && tenant.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
            && tenant.split('.').all(label)
            && !matches!(tenant.as_str(), "common" | "organizations" | "consumers");
        if !named {
            return None;
        }
        Some(Settings { base: base.to_string(), scope: scope.to_string(), tenant })
    }

    /// `oauth` signing in at RISER's directory, whatever the account's settings name.
    pub fn at_riser(&self, oauth: &OAuth) -> OAuth {
        OAuth { tenant: self.tenant.clone(), ..oauth.clone() }
    }

    /// The page of record `record` of table `entity` in RISER, for the browser; `None` when
    /// either isn't an identifier RISER gives.
    pub fn record_page(&self, entity: &str, record: &str) -> Option<String> {
        record_page(&self.base, entity, record)
    }
}

/// [`Settings::record_page`] for RISER at `base`.
pub fn record_page(base: &str, entity: &str, record: &str) -> Option<String> {
    (is_entity(entity) && is_id(record)).then(|| format!("{}/e/{entity}/{record}", base.trim_end_matches('/')))
}

/// A table name as RISER gives them: letters, digits, `_` and `-`.
fn is_entity(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ENTITY && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A record's or an activity's identifier as RISER gives them: a UUID, or letters, digits and `-`.
fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ID && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// An Internet Message-ID as it is sent: `<…>`, printable ASCII, [`MAX_MESSAGE_ID`] at most.
pub fn is_message_id(text: &str) -> bool {
    text.len() > 2 && text.len() <= MAX_MESSAGE_ID && text.starts_with('<') && text.ends_with('>') && text.bytes().all(|b| b.is_ascii_graphic())
}

/// A secret held in memory, which `Debug` never shows.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() { "Secret(none)" } else { "Secret(…)" })
    }
}

/// The RISER access token, held in memory only, never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub access: Secret,
    /// When it stops working (Unix seconds).
    pub expires_at: i64,
}

impl Held {
    /// The token of `tokens`.
    pub fn of(tokens: &Tokens) -> Held {
        Held { access: Secret(tokens.access.clone()), expires_at: tokens.expires_at }
    }

    /// Whether it is still good at `now`, with the margin every token is renewed before.
    pub fn fresh(&self, now: i64) -> bool {
        !self.access.0.is_empty() && now.saturating_add(FRESH_MARGIN) < self.expires_at
    }
}

/// One request to RISER.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// Who RISER says is signed in (`GET /v1/meta/whoami`).
    WhoAmI,
    /// Whether the email is tracked (`GET /v1/email/track/status`).
    Status { message_id: String },
    /// File the email on a record (`POST /v1/email/track`).
    Track { message_id: String, entity: String, record: String },
    /// The tables the caller may file email on (`GET /v1/email/track/targets`).
    Targets,
    /// One page of a table's records the caller may file email on (`GET /v1/email/track/records`).
    Records { entity: String, search: String, page: u32 },
    /// Untrack: delete the email's activity (`DELETE /v1/activities/:id`).
    Untrack { activity: String },
}

/// Who RISER says is signed in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub user_id: String,
    pub name: String,
    /// Empty when RISER knows none.
    pub email: String,
    pub admin: bool,
}

/// The record a tracked email is filed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Regarding {
    pub entity: String,
    /// The table's display name.
    pub entity_label: String,
    pub record: String,
    /// The record's name; `None` when the caller may not read the record.
    pub title: Option<String>,
}

/// Whether an email is tracked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub tracked: bool,
    pub activity: Option<String>,
    pub can_untrack: bool,
    pub regarding: Option<Regarding>,
}

/// What tracking an email came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracked {
    /// It was tracked before (by anyone): the activity is that one.
    pub already: bool,
    pub activity: String,
    /// Who tracked it (RISER's user id).
    pub created_by: String,
    pub regarding: Option<Regarding>,
}

/// A table the caller may file email on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub entity: String,
    pub label: String,
}

/// One record of a search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub title: String,
}

/// One page of a search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Records {
    pub records: Vec<Record>,
    pub page: u32,
    /// Matching records across every page.
    pub total: u64,
}

/// What RISER answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    WhoAmI(Identity),
    Status(Status),
    Tracked(Tracked),
    Targets(Vec<Target>),
    Records(Records),
    Untracked,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// RISER refused the request (400, 403, 404, 409, 422), in its own words, cleaned (may be empty).
    Refused(String),
    /// RISER didn't take the sign-in, even one minted just now.
    SignIn,
    /// The account's sign-in doesn't cover RISER yet: the owner agrees on Microsoft's page.
    Consent,
    /// The account's Microsoft sign-in is over: the owner signs in to the account again.
    SignInOver,
    /// RISER or Microsoft couldn't answer now (429, 5xx, a token endpoint that couldn't say).
    Unavailable,
    TooSlow,
    Unreachable,
    /// An answer that isn't one of RISER's.
    Garbled,
    /// Nothing was sent: what was to be sent isn't something RISER takes.
    NotSent,
}

/// What a call came to, and the tokens it leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub answer: Result<Answer, Failure>,
    /// The RISER token to hold from now on; `None` when there is none worth holding.
    pub held: Option<Held>,
    /// A refresh token that came back in place of the one the token was minted with.
    pub refresh: Option<Secret>,
}

/// A token for RISER, minted from `refresh` (the account's Microsoft refresh token) for RISER's
/// scope, at RISER's directory. A sign-in that doesn't cover it is [`NetError::ConsentNeeded`].
pub fn mint(settings: &Settings, oauth: &OAuth, refresh: &str) -> Result<Tokens, NetError> {
    let oauth = settings.at_riser(oauth);
    mint_at(&Endpoints::for_resource(&oauth, Resource::Graph), &settings.scope, &oauth, refresh)
}

/// [`mint`] at `endpoints`' token endpoint.
pub(crate) fn mint_at(endpoints: &Endpoints, scope: &str, oauth: &OAuth, refresh: &str) -> Result<Tokens, NetError> {
    let endpoints = Endpoints { scope: format!("{scope} offline_access"), ..endpoints.clone() };
    oauth::refresh_for_at(&endpoints, oauth, refresh, Resource::Graph)
}

/// Sign the owner in on Microsoft's page, at RISER's directory, for RISER's scope alone (when
/// [`mint`] said the sign-in doesn't cover it). Blocks for as long as the owner takes; `cancel`
/// ends the wait.
pub fn sign_in(settings: &Settings, oauth: &OAuth, login_hint: &str, open: &dyn Fn(&str), cancel: &AtomicBool) -> Result<Tokens, NetError> {
    let oauth = settings.at_riser(oauth);
    let endpoints = Endpoints {
        scope: format!("{} offline_access openid profile email", settings.scope),
        consent: String::new(),
        fewer: String::new(),
        lesser: String::new(),
        ..Endpoints::for_resource(&oauth, Resource::Graph)
    };
    oauth::sign_in_at(&endpoints, &oauth, login_hint, open, cancel)
}

/// `call` to this build's RISER, with the token `held` when it is still good, else one minted
/// from `refresh`.
pub fn run(settings: &Settings, oauth: &OAuth, refresh: &str, held: Option<Held>, call: &Call) -> Outcome {
    run_at(&settings.base, held, call, mailcraft_time::now(), &mut || mint(settings, oauth, refresh))
}

/// [`run`] after signing the owner in on Microsoft's page ([`sign_in`]): the refresh token that
/// sign-in brought comes back in [`Outcome::refresh`] whatever the call came to.
pub fn run_signing_in(settings: &Settings, oauth: &OAuth, login_hint: &str, open: &dyn Fn(&str), cancel: &AtomicBool, call: &Call) -> Outcome {
    let tokens = match sign_in(settings, oauth, login_hint, open, cancel) {
        Ok(tokens) => tokens,
        Err(e) => {
            log::debug!("RISER: signing in on Microsoft's page came to nothing ({})", code_of(&e));
            return Outcome { answer: Err(token_failure(&e)), held: None, refresh: None };
        }
    };
    let mut outcome = run_at(&settings.base, Some(Held::of(&tokens)), call, mailcraft_time::now(), &mut || mint(settings, oauth, &tokens.refresh));
    if outcome.refresh.is_none() && !tokens.refresh.is_empty() {
        outcome.refresh = Some(Secret(tokens.refresh));
    }
    outcome
}

/// `call` to RISER at `base` (an `https://` address, or `http://` on this machine) at `now`,
/// with `held` while it is fresh, else a token `mint` makes. A 401 to a token that was held is
/// answered with one new token and the call once more; a 401 to a new one is [`Failure::SignIn`].
pub fn run_at(base: &str, held: Option<Held>, call: &Call, now: i64, mint: &mut dyn FnMut() -> Result<Tokens, NetError>) -> Outcome {
    let mut refresh = None;
    let Some(asked) = Asked::of(base, call) else { return Outcome { answer: Err(Failure::NotSent), held, refresh } };
    let (token, fresh) = match held.filter(|h| h.fresh(now)) {
        Some(token) => (token, false),
        None => match new_token(mint, &mut refresh) {
            Ok(token) => (token, true),
            Err(why) => return Outcome { answer: Err(why), held: None, refresh },
        },
    };
    match asked.send(&token) {
        Err(Sent::Unauthorized) if !fresh => {}
        Err(Sent::Unauthorized) => return Outcome { answer: Err(Failure::SignIn), held: None, refresh },
        Err(Sent::Failed(why)) => return Outcome { answer: Err(why), held: Some(token), refresh },
        Ok(answer) => return Outcome { answer: Ok(answer), held: Some(token), refresh },
    }
    log::debug!("RISER refused a token that was held; minting another");
    let token = match new_token(mint, &mut refresh) {
        Ok(token) => token,
        Err(why) => return Outcome { answer: Err(why), held: None, refresh },
    };
    match asked.send(&token) {
        Err(Sent::Unauthorized) => Outcome { answer: Err(Failure::SignIn), held: None, refresh },
        Err(Sent::Failed(why)) => Outcome { answer: Err(why), held: Some(token), refresh },
        Ok(answer) => Outcome { answer: Ok(answer), held: Some(token), refresh },
    }
}

/// A token `mint` makes, with the refresh token it hands back noted in `refresh`.
fn new_token(mint: &mut dyn FnMut() -> Result<Tokens, NetError>, refresh: &mut Option<Secret>) -> Result<Held, Failure> {
    let tokens = mint().map_err(|e| {
        log::debug!("RISER: minting a token from the account's sign-in failed ({})", code_of(&e));
        token_failure(&e)
    })?;
    if tokens.access.is_empty() {
        return Err(Failure::Garbled);
    }
    if !tokens.refresh.is_empty() {
        *refresh = Some(Secret(tokens.refresh.clone()));
    }
    Ok(Held::of(&tokens))
}

/// What is logged of a token endpoint's no: Microsoft's `AADSTS` number when it gave one, else
/// the kind of failure. Never the text around it (it may name the account), never a token.
pub(crate) fn code_of(error: &NetError) -> String {
    let text = error.to_string();
    let code = text.find("AADSTS").and_then(|at| {
        let digits: String = text.get(at + 6..)?.chars().take_while(char::is_ascii_digit).take(12).collect();
        (!digits.is_empty()).then(|| format!("AADSTS{digits}"))
    });
    code.unwrap_or_else(|| {
        let kind = match token_failure(error) {
            Failure::Consent => "consent needed",
            Failure::SignInOver => "refused, no AADSTS code",
            Failure::TooSlow => "too slow",
            Failure::Unreachable => "unreachable",
            _ => "no answer that could be read",
        };
        kind.to_string()
    })
}

/// What a token that couldn't be had is called.
fn token_failure(error: &NetError) -> Failure {
    if error.is_consent_needed() {
        Failure::Consent
    } else if error.is_refused_sign_in() {
        Failure::SignInOver
    } else if http::is_too_slow(error) {
        Failure::TooSlow
    } else if error.is_unreachable() {
        Failure::Unreachable
    } else {
        Failure::Unavailable
    }
}

/// Why a request came to nothing.
enum Sent {
    /// 401: the token isn't taken.
    Unauthorized,
    Failed(Failure),
}

/// A call made into its request, its inputs checked.
struct Asked {
    call: Call,
    url: Url,
    method: &'static str,
    body: Option<String>,
    max: usize,
}

impl Asked {
    fn of(base: &str, call: &Call) -> Option<Asked> {
        let enc = http::encode;
        let (method, path, body, max) = match call {
            Call::WhoAmI => ("GET", "/v1/meta/whoami".to_string(), None, MAX_WHOAMI),
            Call::Status { message_id } if is_message_id(message_id) => {
                ("GET", format!("/v1/email/track/status?internetMessageId={}", enc(message_id)), None, MAX_ANSWER)
            }
            Call::Track { message_id, entity, record } if is_message_id(message_id) && is_entity(entity) && is_id(record) => {
                let body = json!({"internetMessageId": message_id, "regarding": {"entity": entity, "recordId": record}});
                ("POST", "/v1/email/track".to_string(), Some(body.to_string()), MAX_ANSWER)
            }
            Call::Targets => ("GET", "/v1/email/track/targets".to_string(), None, MAX_ANSWER),
            Call::Records { entity, search, page } if is_entity(entity) && search.chars().count() <= MAX_SEARCH && (1..=MAX_PAGE).contains(page) => {
                let search = search.trim();
                let search = if search.is_empty() { String::new() } else { format!("&search={}", enc(search)) };
                ("GET", format!("/v1/email/track/records?entity={}{search}&page={page}&pageSize={PAGE_SIZE}", enc(entity)), None, MAX_ANSWER)
            }
            Call::Untrack { activity } if is_id(activity) => ("DELETE", format!("/v1/activities/{activity}"), None, MAX_ANSWER),
            _ => return None,
        };
        let url = Url::parse(&format!("{}{path}", base.trim().trim_end_matches('/'))).ok()?;
        Some(Asked { call: call.clone(), url, method, body, max })
    }

    fn send(&self, token: &Held) -> Result<Answer, Sent> {
        let bearer = format!("Bearer {}", token.access.0);
        let mut headers = vec![("Accept", "application/json"), ("Authorization", bearer.as_str())];
        if self.body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        let request =
            Request { method: self.method, headers: &headers, body: self.body.as_deref().map(str::as_bytes), patience: PATIENCE, max_body: self.max };
        let reply = match http::request(&self.url, &request) {
            Ok(reply) => reply,
            Err(e) => return Err(Sent::Failed(request_failure(&e))),
        };
        let got = answer(&self.call, reply.status, reply.body.as_slice(), self.max);
        // The status alone: nothing of what was sent or answered, never a token.
        log::debug!("RISER {} answered {}", self.method, reply.status);
        got
    }
}

/// What a request that got no answer is called.
fn request_failure(error: &NetError) -> Failure {
    if http::is_too_slow(error) {
        Failure::TooSlow
    } else if http::is_too_long(error) {
        Failure::Garbled
    } else {
        match error {
            NetError::Connect { .. } | NetError::Tls { .. } | NetError::Certificate(_) | NetError::Config(_) => Failure::Unreachable,
            _ => Failure::Garbled,
        }
    }
}

/// What RISER's answer to `call` says. Anything that isn't one of its answers is
/// [`Failure::Garbled`]; it never panics, whatever `body` holds.
fn answer(call: &Call, status: u16, body: &[u8], max: usize) -> Result<Answer, Sent> {
    let json: Option<Value> = if body.len() <= max { serde_json::from_slice(body).ok() } else { None };
    let garbled = || Sent::Failed(Failure::Garbled);
    match status {
        200 | 201 | 204 => {}
        401 => return Err(Sent::Unauthorized),
        400 | 403 | 404 | 409 | 422 => {
            let said = json.as_ref().and_then(|j| j.get("message")).and_then(Value::as_str).unwrap_or_default();
            return Err(Sent::Failed(Failure::Refused(mailcraft_names::shown(said, MAX_SHOWN))));
        }
        429 | 500..=599 => return Err(Sent::Failed(Failure::Unavailable)),
        _ => return Err(garbled()),
    }
    let parsed = match (call, status) {
        (Call::Untrack { .. }, 204) => Some(Answer::Untracked),
        (Call::Untrack { .. }, 200) => {
            json.as_ref().and_then(Value::as_object).filter(|o| o.get("ok") == Some(&Value::Bool(true))).map(|_| Answer::Untracked)
        }
        (Call::Track { .. }, 200 | 201) => json.as_ref().and_then(Value::as_object).and_then(|o| tracked(o, status)).map(Answer::Tracked),
        (_, 200) => match call {
            Call::WhoAmI => json.as_ref().and_then(Value::as_object).and_then(identity).map(Answer::WhoAmI),
            Call::Status { .. } => json.as_ref().and_then(Value::as_object).and_then(status_of).map(Answer::Status),
            Call::Targets => json.as_ref().and_then(Value::as_array).map(Vec::as_slice).and_then(targets).map(Answer::Targets),
            Call::Records { .. } => json.as_ref().and_then(Value::as_object).and_then(records).map(Answer::Records),
            Call::Track { .. } | Call::Untrack { .. } => None,
        },
        _ => None,
    };
    parsed.ok_or_else(garbled)
}

/// A string field that must be there.
fn text<'a>(o: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    o.get(key).and_then(Value::as_str)
}

/// A name, cleaned and capped for showing; `None` when nothing is left.
fn name(text: &str) -> Option<String> {
    Some(mailcraft_names::shown(text, MAX_SHOWN)).filter(|n| !n.is_empty())
}

fn identity(o: &Map<String, Value>) -> Option<Identity> {
    let user_id = text(o, "userId").filter(|id| is_id(id))?;
    let name = text(o, "displayName").map(|n| mailcraft_names::shown(n, MAX_SHOWN))?;
    let email = match o.get("email") {
        Some(Value::String(e)) if e.len() <= 320 && e.bytes().all(|b| b.is_ascii_graphic() || b >= 0x80) => e.trim().to_string(),
        Some(Value::String(_)) => return None,
        Some(Value::Null) | None => String::new(),
        Some(_) => return None,
    };
    let admin = match o.get("isSystemAdmin") {
        Some(Value::Bool(b)) => *b,
        None => false,
        Some(_) => return None,
    };
    Some(Identity { user_id: user_id.to_string(), name, email, admin })
}

/// A `regarding` field: `null`, or the record a tracked email is filed on. `Err` when it is neither.
fn regarding(value: Option<&Value>) -> Result<Option<Regarding>, ()> {
    let o = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(()),
    };
    let entity = text(o, "entity").filter(|e| is_entity(e)).ok_or(())?;
    let record = text(o, "recordId").filter(|r| is_id(r)).ok_or(())?;
    let entity_label = text(o, "entityLabel").and_then(name).unwrap_or_else(|| entity.to_string());
    let title = match o.get("recordTitle") {
        Some(Value::String(t)) => Some(mailcraft_names::shown(t, MAX_SHOWN)),
        Some(Value::Null) | None => None,
        Some(_) => return Err(()),
    };
    Ok(Some(Regarding { entity: entity.to_string(), entity_label, record: record.to_string(), title }))
}

fn status_of(o: &Map<String, Value>) -> Option<Status> {
    let tracked = o.get("tracked").and_then(Value::as_bool)?;
    let activity = match o.get("activityId") {
        Some(Value::String(id)) if is_id(id) => Some(id.clone()),
        Some(Value::Null) | None => None,
        Some(_) => return None,
    };
    let can_untrack = match o.get("canUntrack") {
        Some(Value::Bool(b)) => *b && activity.is_some(),
        None => false,
        Some(_) => return None,
    };
    let regarding = regarding(o.get("regarding")).ok()?;
    // Untracked has nothing to point at.
    if !tracked && (activity.is_some() || regarding.is_some()) {
        return None;
    }
    Some(Status { tracked, activity, can_untrack, regarding })
}

fn tracked(o: &Map<String, Value>, status: u16) -> Option<Tracked> {
    let already = o.get("alreadyTracked").and_then(Value::as_bool)?;
    // 201 is a new activity, 200 the one there was.
    if already != (status == 200) {
        return None;
    }
    let activity = o.get("activity").and_then(Value::as_object)?;
    let id = text(activity, "id").filter(|id| is_id(id))?;
    let created_by = text(activity, "createdBy").filter(|id| is_id(id)).unwrap_or_default();
    let regarding = regarding(activity.get("regarding")).ok()?;
    Some(Tracked { already, activity: id.to_string(), created_by: created_by.to_string(), regarding })
}

fn targets(list: &[Value]) -> Option<Vec<Target>> {
    let mut out = Vec::new();
    for item in list.iter().take(MAX_TARGETS) {
        let o = item.as_object()?;
        let entity = text(o, "entity").filter(|e| is_entity(e))?;
        let label = text(o, "label").and_then(name).unwrap_or_else(|| entity.to_string());
        if !out.iter().any(|t: &Target| t.entity == entity) {
            out.push(Target { entity: entity.to_string(), label });
        }
    }
    Some(out)
}

fn records(o: &Map<String, Value>) -> Option<Records> {
    let list = o.get("records").and_then(Value::as_array)?;
    let page = o.get("page").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok()).filter(|p| (1..=MAX_PAGE).contains(p))?;
    let total = o.get("totalCount").and_then(Value::as_u64)?;
    let max = usize::try_from(PAGE_SIZE).unwrap_or(10);
    if list.len() > max {
        return None;
    }
    let mut records = Vec::with_capacity(list.len());
    for item in list {
        let r = item.as_object()?;
        let id = text(r, "id").filter(|id| is_id(id))?;
        let title = text(r, "title").map(|t| mailcraft_names::shown(t, MAX_SHOWN))?;
        records.push(Record { id: id.to_string(), title });
    }
    Some(Records { records, page, total })
}

#[cfg(test)]
#[path = "riser_tests.rs"]
mod tests;
