// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Track in RISER, the Blackhawk build's window (the `riser` feature): file the email being
//! read on a RISER record, as the Outlook add-in's pane does, through the host's
//! [`crate::Services::riser`] (`mailcraft_net::riser` on a thread of the host's).
//!
//! - **Opened by the owner** (Home › Track in RISER, the message's menu, command search: all run
//!   `ui.riserTrack`, which agents may never run). It is a pane docked at the right of the mail
//!   view (the list and the reading pane make room for it), no dialog: it stays open beside the
//!   window and follows the selection, and everything it knows of one message (the record
//!   chosen, the search, the answer said, a request on its way) goes when another is selected.
//! - **What it does, in order**: who RISER says is signed in (once per account; it must be the
//!   mailbox's own address), whether the email is tracked, and then either the record it is
//!   filed on (with Untrack, two clicks) or a picker: the table (remembered for the account),
//!   a search of its records (sent 250 ms after the typing stops, ten at a time), and Track.
//! - **Only the owner's own Microsoft 365 work mailbox**, never a shared one; never a draft, or
//!   an email with no Message-ID. Why not is said in the window.
//! - **Tokens**: the RISER token is held here in memory only. A Microsoft refresh token that
//!   came back in place of the account's goes where the account's is kept
//!   ([`MailApp::tokens`], and the credential store when the owner has sign-ins remembered);
//!   one from signing in to RISER on Microsoft's page (when the account's sign-in doesn't cover
//!   RISER) is kept for this session alone.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, Ui, vec2};
use mailcraft_model::{Account, FolderKind, Id, Message, OAuthProvider};
use mailcraft_net::riser::{Answer, Call, Failure, Held, Identity, Outcome, Record, Records, Regarding, Secret, Status, Target};
use serde_json::{Value, json};

use crate::MailApp;
use crate::theme::{Tokens, semibold};

/// The window command every entry point runs.
pub const COMMAND: &str = "ui.riserTrack";
/// How long the search waits after the last key before it is sent (milliseconds).
pub(crate) const DEBOUNCE_MS: f64 = 250.0;
/// The longest search typed.
const SEARCH_CHARS: usize = 200;

/// What the host is asked to do: one call to RISER, with the sign-in to make it with. The
/// refresh token goes to Microsoft's token endpoint and nowhere else; nothing here is logged.
pub struct RiserJob {
    /// The account's sign-in settings, with this build's application id.
    pub oauth: mailcraft_model::OAuth,
    /// The Microsoft refresh token a RISER token is minted from (empty when signing in).
    pub refresh: String,
    /// Who signs in on Microsoft's page, when that is asked for.
    pub login_hint: String,
    /// The RISER token held, used while it is good.
    pub held: Option<Held>,
    pub call: Call,
    /// Sign in on Microsoft's page for RISER first (the account's sign-in doesn't cover it).
    pub interactive: bool,
    /// Set when the window closes: a sign-in on Microsoft's page stops waiting.
    pub cancel: Arc<AtomicBool>,
}

/// The host's side ([`crate::Services::riser`]).
pub struct Host {
    /// RISER's address, for the record pages opened in the browser.
    pub base: String,
    /// Run a job on a thread of the host's; what it came to arrives through the channel and the
    /// host wakes the window.
    pub run: Box<dyn Fn(RiserJob) -> Receiver<Outcome>>,
}

/// The window, and what it knows of each account this session. Never saved.
#[derive(Default)]
pub(crate) struct Riser {
    pub(crate) open: bool,
    /// The mailbox opening all this is of: another mailbox forgets it all.
    opening: u64,
    accounts: HashMap<Id, Kept>,
    pub(crate) view: Option<View>,
    job: Option<Job>,
    cancel: Arc<AtomicBool>,
}

/// What is known of one account.
#[derive(Default)]
struct Kept {
    /// The RISER token, in memory only.
    held: Option<Held>,
    /// A refresh token from signing in to RISER on Microsoft's page: this session's alone.
    own_refresh: Option<String>,
    who: Option<Identity>,
    targets: Option<Vec<Target>>,
    /// The table last chosen, for the next email.
    table: Option<String>,
    /// Why nothing more is asked for this account until the owner says Try again.
    trouble: Option<Failure>,
}

/// What the window holds of the email it shows.
#[derive(Debug, Default)]
pub(crate) struct View {
    pub(crate) message: Id,
    account: Id,
    /// `<…>`, as RISER takes it.
    message_id: String,
    subject: String,
    pub(crate) status: Option<Status>,
    /// Why the email's status or the tables couldn't be had.
    trouble: Option<Failure>,
    pub(crate) search: String,
    /// When the search was last typed in (`now_ms`).
    edited_at: Option<f64>,
    pub(crate) page: u32,
    /// The search last sent.
    asked: Option<Query>,
    pub(crate) records: Option<Records>,
    records_failed: bool,
    pub(crate) choice: Option<Record>,
    pub(crate) notice: Option<Notice>,
    pub(crate) confirm_untrack: bool,
    want: Option<Want>,
}

/// One page of one search of one table.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Query {
    entity: String,
    search: String,
    page: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Track,
    Untrack,
}

/// What came of Track (or Untrack), said under it for the email it was done for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) tone: Tone,
    pub(crate) text: String,
    pub(crate) link: Option<Link>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Done,
    Already,
    Failed,
}

/// A record's page in RISER, with what it is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    entity: String,
    record: String,
    pub(crate) title: String,
}

/// The request on its way.
struct Job {
    opening: u64,
    account: Id,
    message: Option<Id>,
    what: What,
    /// The refresh token it was given.
    from: String,
    interactive: bool,
    rx: Receiver<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    WhoAmI,
    Status,
    Targets,
    Records(Query),
    Track,
    Untrack,
}

/// `ui.riserTrack`: open the window. Never a script's or an agent's (`agent::NEVER`).
pub(crate) fn ui_command(app: &mut MailApp, id: &str, _p: &Value) -> Option<Result<Value, String>> {
    (id == COMMAND).then(|| {
        if app.services.riser.is_none() {
            return Err(tl!("This build has no RISER address").to_string());
        }
        if !app.riser.open {
            app.riser.open = true;
            app.riser.cancel = Arc::default();
        }
        Ok(json!({"open": true}))
    })
}

/// Whether this build offers Track in RISER: it names a RISER.
pub(crate) fn offered(app: &MailApp) -> bool {
    app.services.riser.is_some()
}

/// Track in RISER in a message's menu, where this build offers it.
pub(crate) fn menu_item(ui: &mut Ui, app: &mut MailApp) {
    if offered(app) {
        crate::widgets::mi(ui, app, "Track in RISER", COMMAND, json!({}));
    }
}

/// Why `m` can't be tracked from here, when it can't.
pub(crate) fn why_not(app: &MailApp, m: &Message) -> Option<&'static str> {
    if app.offline() {
        return Some(tl_later!("You're working offline. Turn off Work Offline (Send / Receive) to connect."));
    }
    if app.unconfirmed || app.data_removed {
        return Some(tl_later!("Confirm this mailbox's servers first."));
    }
    let drafts = app.session.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Drafts);
    if m.draft || drafts {
        return Some(tl_later!("Drafts can't be tracked. Send the email first."));
    }
    let Some(a) = app.session.mailbox.account(m.account) else {
        return Some(tl_later!("Only email in your own Microsoft 365 work mailbox can be tracked in RISER."));
    };
    if a.is_shared() {
        return Some(tl_later!("Email in a shared mailbox can't be tracked from here. Track it from your own mailbox."));
    }
    let work = a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft && !o.is_personal(&a.email));
    if !work || a.is_archive() {
        return Some(tl_later!("Only email in your own Microsoft 365 work mailbox can be tracked in RISER."));
    }
    if message_id(m).is_none() {
        return Some(tl_later!("This email has no Message-ID, so RISER can't find it."));
    }
    let own = app.riser.accounts.get(&a.id).is_some_and(|k| k.own_refresh.is_some());
    if !own && account_refresh(app, a.id).is_none() {
        return Some(tl_later!("Sign in to this account first (Send/Receive)."));
    }
    None
}

/// `m`'s Message-ID as RISER takes it, `<…>`; `None` when it has none that would do.
fn message_id(m: &Message) -> Option<String> {
    let id = m.message_id.trim().trim_start_matches('<').trim_end_matches('>');
    let id = format!("<{id}>");
    (id.len() > 2 && mailcraft_net::riser::is_message_id(&id)).then_some(id)
}

/// The account's own Microsoft refresh token: this session's (the mail sign-in's, else the one a
/// Graph job last brought; an entry that holds none is passed over), else the one the credential
/// store gave.
fn account_refresh(app: &MailApp, account: Id) -> Option<String> {
    let kept = session_refresh(app, account);
    let refresh = mailcraft_engine::sync_driver::refresh_token(kept, app.remembered("refresh", account));
    (!refresh.is_empty()).then_some(refresh)
}

/// This session's refresh token for `account`, when it has one.
fn session_refresh(app: &MailApp, account: Id) -> Option<&str> {
    [app.tokens.get(&account), app.graph_tokens.get(&account)].into_iter().flatten().map(|t| t.refresh.as_str()).find(|r| !r.is_empty())
}

/// Whether RISER's `who` is the owner of `a`: the same address, or the name the account signs in with.
fn same_person(a: &Account, who: &Identity) -> bool {
    let email = who.email.trim();
    !email.is_empty() && (email.eq_ignore_ascii_case(a.email.trim()) || email.eq_ignore_ascii_case(a.login()))
}

impl View {
    fn of(m: &Message) -> View {
        View {
            message: m.id,
            account: m.account,
            message_id: message_id(m).unwrap_or_default(),
            subject: mailcraft_names::shown(&m.subject, 200),
            page: 1,
            ..Default::default()
        }
    }

    /// The search that should be on the screen for `table`.
    fn query(&self, table: &str) -> Query {
        Query { entity: table.to_string(), search: self.search.trim().to_string(), page: self.page.max(1) }
    }

    fn busy(&self, app: &MailApp) -> bool {
        app.riser.job.as_ref().is_some_and(|j| j.message == Some(self.message) && matches!(j.what, What::Track | What::Untrack))
            || self.want.is_some()
    }
}

/// Take what came back, follow the selection, and ask RISER for the next thing the window needs.
/// `now` is `now_ms`.
pub(crate) fn drive(app: &mut MailApp, now: f64) {
    if app.riser.opening != app.session.openings() {
        // Another mailbox: nothing of the last one's accounts stays, and its answer is let go of.
        app.riser = Riser { open: app.riser.open, opening: app.session.openings(), cancel: app.riser.cancel.clone(), ..Default::default() };
    }
    poll(app);
    if !app.riser.open {
        return;
    }
    follow(app);
    if app.riser.job.is_some() {
        return;
    }
    let Some(view) = &app.riser.view else { return };
    let (account, message) = (view.account, view.message);
    let Some(m) = app.session.mailbox.message(message) else { return };
    if why_not(app, m).is_some() || view.trouble.is_some() {
        return;
    }
    let Some(a) = app.session.mailbox.account(account) else { return };
    let kept = app.riser.accounts.get(&account);
    if kept.is_some_and(|k| k.trouble.is_some()) {
        return;
    }
    let Some(who) = kept.and_then(|k| k.who.as_ref()) else {
        return start(app, account, None, What::WhoAmI, Call::WhoAmI, false);
    };
    if !same_person(a, who) {
        return;
    }
    let message_id = view.message_id.clone();
    let Some(status) = &view.status else {
        return start(app, account, Some(message), What::Status, Call::Status { message_id }, false);
    };
    if status.tracked {
        if view.want == Some(Want::Untrack)
            && let Some(activity) = status.activity.clone()
        {
            return start(app, account, Some(message), What::Untrack, Call::Untrack { activity }, false);
        }
        return;
    }
    let table = kept.and_then(|k| k.table.clone());
    if view.want == Some(Want::Track)
        && let (Some(entity), Some(record)) = (table.clone(), view.choice.as_ref().map(|r| r.id.clone()))
    {
        return start(app, account, Some(message), What::Track, Call::Track { message_id, entity, record }, false);
    }
    if kept.is_none_or(|k| k.targets.is_none()) {
        return start(app, account, Some(message), What::Targets, Call::Targets, false);
    }
    if let Some(table) = table {
        let query = view.query(&table);
        let settled = view.edited_at.is_none_or(|at| now - at >= DEBOUNCE_MS);
        if settled && !view.records_failed && view.asked.as_ref() != Some(&query) {
            if let Some(v) = app.riser.view.as_mut() {
                v.asked = Some(query.clone());
            }
            let call = Call::Records { entity: query.entity.clone(), search: query.search.clone(), page: query.page };
            start(app, account, Some(message), What::Records(query), call, false);
        }
    }
}

/// The window follows the message being read: another one starts afresh.
fn follow(app: &mut MailApp) {
    let current = app.session.reading_message();
    if app.riser.view.as_ref().map(|v| v.message) == current.map(|m| m.id) {
        return;
    }
    app.riser.view = current.map(View::of);
}

/// Hand `call` for `account` to the host.
fn start(app: &mut MailApp, account: Id, message: Option<Id>, what: What, call: Call, interactive: bool) {
    let Some(a) = app.session.mailbox.account(account) else { return };
    let (Some(oauth), login_hint) = (a.oauth.clone(), a.email.trim().to_string()) else { return };
    let kept = app.riser.accounts.get(&account);
    let from = match (interactive, kept.and_then(|k| k.own_refresh.clone())) {
        (true, _) => String::new(),
        (false, Some(own)) => own,
        (false, None) => match account_refresh(app, account) {
            Some(refresh) => refresh,
            None => return,
        },
    };
    let held = if interactive { None } else { kept.and_then(|k| k.held.clone()) };
    let oauth = app.effective_oauth(oauth);
    let Some(host) = &app.services.riser else { return };
    // Where the sign-in came from, by kind alone: never a token, an address or an id.
    let source = if from.is_empty() {
        "Microsoft's page"
    } else if kept.and_then(|k| k.own_refresh.as_deref()) == Some(from.as_str()) {
        "the RISER sign-in of this session"
    } else if session_refresh(app, account) == Some(from.as_str()) {
        "the account's sign-in in memory"
    } else {
        "the account's sign-in in the credential store"
    };
    log::debug!("RISER {what:?}: signing in with {source}, a RISER token held: {}", held.is_some());
    let job = RiserJob { oauth, refresh: from.clone(), login_hint, held, call, interactive, cancel: app.riser.cancel.clone() };
    let rx = (host.run)(job);
    app.riser.job = Some(Job { opening: app.session.openings(), account, message, what, from, interactive, rx });
}

/// What the job on its way came to, once it has.
fn poll(app: &mut MailApp) {
    let Some(job) = &app.riser.job else { return };
    let outcome = match job.rx.try_recv() {
        Ok(outcome) => Some(outcome),
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => None,
    };
    let Some(job) = app.riser.job.take() else { return };
    if job.opening != app.session.openings() {
        return;
    }
    match outcome {
        Some(outcome) => apply(app, job, outcome),
        // The host's thread stopped without a word: the token held stays as it was.
        None => answered(app, &job, Err(Failure::Unavailable)),
    }
}

/// Keep the tokens `outcome` leaves, then take its answer.
fn apply(app: &mut MailApp, job: Job, outcome: Outcome) {
    let kept_own = app.riser.accounts.get(&job.account).and_then(|k| k.own_refresh.clone());
    let kept = app.riser.accounts.entry(job.account).or_default();
    kept.held = outcome.held;
    if let Some(Secret(refresh)) = outcome.refresh {
        if job.interactive || kept_own.as_deref() == Some(job.from.as_str()) {
            kept.own_refresh = Some(refresh);
        } else if account_refresh(app, job.account).as_deref() == Some(job.from.as_str()) {
            // The account's own, rotated: where the account keeps it, and nowhere new. (One
            // another job rotated meanwhile is newer, and stays.)
            app.tokens.entry(job.account).or_default().refresh.clone_from(&refresh);
            app.remember("refresh", job.account, &refresh);
        }
    }
    answered(app, &job, outcome.answer);
}

fn answered(app: &mut MailApp, job: &Job, answer: Result<Answer, Failure>) {
    let mine = |app: &MailApp| app.riser.view.as_ref().is_some_and(|v| Some(v.message) == job.message);
    let failure = match answer {
        Ok(answer) => return took(app, job, answer, mine(app)),
        Err(failure) => failure,
    };
    let account_wide = matches!(failure, Failure::Consent | Failure::SignIn | Failure::SignInOver) || job.what == What::WhoAmI;
    if account_wide {
        let kept = app.riser.accounts.entry(job.account).or_default();
        kept.trouble = Some(failure);
        if job.interactive {
            kept.own_refresh = None;
        }
        if let Some(v) = app.riser.view.as_mut().filter(|v| v.account == job.account) {
            v.want = None;
        }
        return;
    }
    if !mine(app) {
        return;
    }
    let Some(v) = app.riser.view.as_mut() else { return };
    match &job.what {
        What::Records(query) if v.asked.as_ref() == Some(query) => v.records_failed = true,
        What::Records(_) => {}
        What::Track => {
            v.want = None;
            v.notice = Some(Notice { tone: Tone::Failed, text: said(&failure, true), link: None });
        }
        What::Untrack => {
            v.want = None;
            v.confirm_untrack = false;
            v.notice = Some(Notice { tone: Tone::Failed, text: said(&failure, true), link: None });
            // It may have gone through all the same: asked again.
            v.status = None;
        }
        What::Status | What::Targets | What::WhoAmI => v.trouble = Some(failure),
    }
}

/// A call's answer.
fn took(app: &mut MailApp, job: &Job, answer: Answer, mine: bool) {
    match answer {
        Answer::WhoAmI(who) => {
            let ours = app.session.mailbox.account(job.account).is_some_and(|a| same_person(a, &who));
            let kept = app.riser.accounts.entry(job.account).or_default();
            if job.interactive && !ours {
                // Somebody else signed in on Microsoft's page: none of it is kept.
                kept.own_refresh = None;
                kept.held = None;
            }
            kept.trouble = None;
            kept.who = Some(who);
        }
        Answer::Targets(targets) => {
            let kept = app.riser.accounts.entry(job.account).or_default();
            if kept.table.as_ref().is_some_and(|t| !targets.iter().any(|x| &x.entity == t)) {
                kept.table = None;
            }
            kept.targets = Some(targets);
        }
        Answer::Status(status) if mine => {
            if let Some(v) = app.riser.view.as_mut() {
                v.status = Some(status);
                v.trouble = None;
            }
        }
        Answer::Records(records) if mine => {
            if let Some(v) = app.riser.view.as_mut()
                && let What::Records(query) = &job.what
                && v.asked.as_ref() == Some(query)
            {
                v.records = Some(records);
                v.records_failed = false;
            }
        }
        Answer::Tracked(tracked) if mine => {
            let who = app.riser.accounts.get(&job.account).and_then(|k| k.who.clone()).unwrap_or_default();
            let can_untrack = who.admin || (!tracked.created_by.is_empty() && tracked.created_by == who.user_id);
            let link = tracked.regarding.as_ref().and_then(link_of);
            let text = match (&tracked.regarding, tracked.already) {
                (Some(r), true) if r.title.is_none() => crate::i18n::fmt(
                    tl!("This email is already tracked against a {table} record you do not have access to."),
                    &[("table", &r.entity_label)],
                ),
                (_, true) => tl!("This email is already tracked:").to_string(),
                (_, false) => tl!("Tracked. The email is now on the record timeline:").to_string(),
            };
            let tone = if tracked.already { Tone::Already } else { Tone::Done };
            if let Some(v) = app.riser.view.as_mut() {
                v.want = None;
                v.notice = Some(Notice { tone, text, link });
                v.status = Some(Status { tracked: true, activity: Some(tracked.activity), can_untrack, regarding: tracked.regarding });
            }
        }
        Answer::Untracked if mine => {
            if let Some(v) = app.riser.view.as_mut() {
                v.want = None;
                v.confirm_untrack = false;
                v.notice = None;
                v.status = Some(Status { tracked: false, activity: None, can_untrack: false, regarding: None });
                v.choice = None;
            }
        }
        // For an email no longer shown: it stands in RISER, and nothing is said of it here.
        Answer::Status(_) | Answer::Records(_) | Answer::Tracked(_) | Answer::Untracked => {}
    }
}

/// The record's page, when the caller may read the record.
fn link_of(r: &Regarding) -> Option<Link> {
    let title = r.title.as_ref()?;
    Some(Link { entity: r.entity.clone(), record: r.record.clone(), title: format!("{}: {title}", r.entity_label) })
}

/// What `failure` is called in the window; `refused_as_said`: RISER's own words when it gave some.
fn said(failure: &Failure, refused_as_said: bool) -> String {
    match failure {
        Failure::Refused(why) if refused_as_said && !why.is_empty() => why.clone(),
        Failure::Refused(_) => tl!("RISER refused the request.").to_string(),
        Failure::SignIn => tl!("RISER didn't accept your sign-in.").to_string(),
        Failure::Consent => tl!("RISER needs your permission first.").to_string(),
        Failure::SignInOver => tl!("Your Microsoft sign-in has ended. Sign in to this account again (Send/Receive).").to_string(),
        Failure::Unavailable => tl!("RISER isn't available right now. Try again later.").to_string(),
        Failure::TooSlow => tl!("RISER took too long to answer.").to_string(),
        Failure::Unreachable => tl!("RISER couldn't be reached.").to_string(),
        Failure::Garbled => tl!("RISER's answer wasn't one MailCraft understands.").to_string(),
        Failure::NotSent => tl!("That couldn't be sent to RISER.").to_string(),
    }
}

/// The owner chose `entity` in Table: remembered for the account, and the search starts over.
pub(crate) fn choose_table(app: &mut MailApp, entity: &str) {
    let Some(v) = app.riser.view.as_mut() else { return };
    let kept = app.riser.accounts.entry(v.account).or_default();
    if !kept.targets.as_ref().is_some_and(|t| t.iter().any(|x| x.entity == entity)) {
        return;
    }
    kept.table = Some(entity.to_string());
    v.search.clear();
    v.edited_at = None;
    v.page = 1;
    v.asked = None;
    v.records = None;
    v.records_failed = false;
    v.choice = None;
    v.notice = None;
}

/// The owner typed in the search (`now`: `now_ms`): it is sent once they stop, and what was
/// chosen goes (Track never files on a record the picker no longer shows).
pub(crate) fn edit_search(app: &mut MailApp, text: &str, now: f64) {
    let Some(v) = app.riser.view.as_mut() else { return };
    let text: String = text.chars().take(SEARCH_CHARS).collect();
    if text == v.search {
        return;
    }
    v.search = text;
    v.edited_at = Some(now);
    v.page = 1;
    v.records_failed = false;
    v.choice = None;
    v.confirm_untrack = false;
}

/// Another page of the search (`forward` or back), when there is one.
pub(crate) fn turn_page(app: &mut MailApp, forward: bool) {
    let Some(v) = app.riser.view.as_mut() else { return };
    let Some(records) = &v.records else { return };
    let size = u64::from(mailcraft_net::riser::PAGE_SIZE);
    let page = if forward {
        Some(v.page.saturating_add(1)).filter(|p| u64::from(*p - 1).saturating_mul(size) < records.total && *p <= mailcraft_net::riser::MAX_PAGE)
    } else {
        Some(v.page.saturating_sub(1)).filter(|p| *p >= 1)
    };
    if let Some(page) = page {
        v.page = page;
        v.edited_at = None;
        v.choice = None;
    }
}

/// The owner picked one of the records shown.
pub(crate) fn choose_record(app: &mut MailApp, id: &str) {
    let Some(v) = app.riser.view.as_mut() else { return };
    let picked = v.records.as_ref().and_then(|r| r.records.iter().find(|r| r.id == id)).cloned();
    if picked.is_some() {
        v.choice = picked;
        v.notice = None;
    }
}

/// Track: filed on the record chosen, once the window is free to ask.
pub(crate) fn track(app: &mut MailApp) {
    let busy = app.riser.view.as_ref().is_some_and(|v| v.busy(app));
    if let Some(v) = app.riser.view.as_mut().filter(|v| v.choice.is_some() && !busy) {
        v.notice = None;
        v.want = Some(Want::Track);
    }
}

/// Untrack, as the add-in has it: the first click asks, the second does it.
pub(crate) fn untrack(app: &mut MailApp) {
    let busy = app.riser.view.as_ref().is_some_and(|v| v.busy(app));
    let Some(v) = app.riser.view.as_mut().filter(|v| v.status.as_ref().is_some_and(|s| s.tracked && s.can_untrack) && !busy) else { return };
    if v.confirm_untrack {
        v.want = Some(Want::Untrack);
    } else {
        v.confirm_untrack = true;
    }
}

/// Try again after a failure: the account's and the email's.
pub(crate) fn try_again(app: &mut MailApp) {
    let Some(v) = app.riser.view.as_mut() else { return };
    v.trouble = None;
    v.records_failed = false;
    v.asked = None;
    if let Some(kept) = app.riser.accounts.get_mut(&v.account) {
        kept.trouble = None;
    }
}

/// Sign in to RISER on Microsoft's page, for an account whose sign-in doesn't cover it.
pub(crate) fn sign_in(app: &mut MailApp) {
    if app.riser.job.is_some() {
        return;
    }
    let Some(account) = app.riser.view.as_ref().map(|v| v.account) else { return };
    let Some(kept) = app.riser.accounts.get_mut(&account) else { return };
    if kept.trouble != Some(Failure::Consent) {
        return;
    }
    kept.trouble = None;
    start(app, account, None, What::WhoAmI, Call::WhoAmI, true);
}

/// The window closed: a sign-in on Microsoft's page stops waiting, and what was shown goes.
pub(crate) fn close(app: &mut MailApp) {
    app.riser.open = false;
    app.riser.cancel.store(true, Ordering::Relaxed);
    app.riser.view = None;
}

/// What came back, every frame, whether or not the pane is open (it is drawn by [`dock`]).
pub(crate) fn show(app: &mut MailApp, ctx: &egui::Context) {
    let now = crate::now_ms();
    drive(app, now);
    let waiting = app.riser.view.as_ref().and_then(|v| v.edited_at).is_some_and(|at| now - at < DEBOUNCE_MS);
    if app.riser.open && waiting {
        ctx.request_repaint_after(std::time::Duration::from_millis(260));
    }
}

/// The narrowest the pane is dragged to, the width it starts at, and the least the message list
/// and the reading pane keep beside it.
pub(crate) const PANE_MIN: f32 = 280.0;
pub const PANE_WIDTH: f32 = 340.0;
const MAIL_KEEPS: f32 = 520.0;

/// The pane's width: as the owner last dragged it (`saved`, from `ui.json`, which may hold
/// anything), within what the mail view leaves it (`available`, its whole width); and the most.
pub(crate) fn pane_width(saved: f32, available: f32) -> (f32, f32) {
    let max = (available - MAIL_KEEPS).max(PANE_MIN);
    let width = if saved.is_finite() && saved > 0.0 { saved } else { PANE_WIDTH };
    (width.clamp(PANE_MIN, max), max)
}

/// The pane at the right edge of the mail view, while it is open: as tall as the mail panes, its
/// left edge dragged to resize it; the message list and the reading pane make room for it. It
/// lines up with the ribbon's sheet: its right edge under the sheet's, and as far from the
/// reading pane as the panes are from the sheet. Laid out before them ([`crate::mail_view::show`]).
pub(crate) fn dock(app: &mut MailApp, ui: &mut Ui) {
    if !app.riser.open {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let area = ui.max_rect();
    let (right, gap) =
        app.hit.rect("ribbonBand", 0).map_or((0.0, 0.0), |sheet| ((area.right() - sheet.right()).max(0.0), (area.top() - sheet.bottom()).max(0.0)));
    let (width, max) = pane_width(app.ui.riser_width, ui.available_width());
    let margin = egui::Margin { left: gap as i8, right: right as i8, top: 0, bottom: 0 };
    // The reading pane's fill, and like it no border: both fills start on the same row.
    let frame = egui::Frame::NONE.fill(t.surface).inner_margin(egui::Margin::same(12)).outer_margin(margin);
    let now = crate::now_ms();
    let mut closed = false;
    let shown =
        egui::Panel::right("riser_pane").default_size(width).size_range(PANE_MIN..=max).resizable(true).show_separator_line(false).frame(frame).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
                    paint_icon(ui.painter(), icon);
                    ui.label(RichText::new(tl!("Track in RISER")).font(semibold(14.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        closed = ui.add(egui::Button::new("✕").frame(false)).on_hover_text(tl!("Close")).clicked();
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| body(app, ui, now));
            },
        );
    app.hit.add("riserPane", 0, shown.response.rect);
    app.ui.riser_width = shown.response.rect.width();
    if closed {
        close(app);
    }
}

/// RISER's own icon (Blackhawk's, bundled: never fetched), drawn as the picture it is into `r`.
pub(crate) fn paint_icon(p: &egui::Painter, r: egui::Rect) {
    let id = egui::Id::NULL.with_salt(egui::IdSalt::new("riser_icon"));
    let texture = p.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let picture = image::load_from_memory_with_format(ICON, image::ImageFormat::Png).ok()?.to_rgba8();
        let size = [picture.width() as usize, picture.height() as usize];
        let texture =
            p.ctx().load_texture("riser_icon", egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw()), egui::TextureOptions::LINEAR);
        p.ctx().data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        let side = r.width().min(r.height());
        let square = egui::Rect::from_center_size(r.center(), vec2(side, side));
        p.image(texture.id(), square, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    }
}

/// RISER's icon, 128 px (`assets/riser-icon-128.png`; ATTRIBUTION.md).
const ICON: &[u8] = include_bytes!("../assets/riser-icon-128.png");

fn body(app: &mut MailApp, ui: &mut Ui, now: f64) {
    let t = Tokens::get(ui.ctx());
    let Some(view) = &app.riser.view else {
        ui.label(RichText::new(tl!("Select an email to track it.")).color(t.text_dim));
        return;
    };
    let (account, message) = (view.account, view.message);
    if !view.subject.is_empty() {
        ui.label(RichText::new(view.subject.clone()).strong());
    }
    let Some(m) = app.session.mailbox.message(message) else { return };
    if let Some(why) = why_not(app, m) {
        ui.label(RichText::new(tl!(why)).color(t.text_dim));
        return;
    }
    let Some(a) = app.session.mailbox.account(account).cloned() else { return };
    let kept = app.riser.accounts.get(&account);
    if let Some(trouble) = kept.and_then(|k| k.trouble.clone()) {
        ui.label(RichText::new(said(&trouble, true)).color(t.red));
        ui.horizontal(|ui| {
            if trouble == Failure::Consent {
                if ui.button(tl!("Sign in to RISER")).clicked() {
                    sign_in(app);
                }
            } else if ui.button(tl!("Try again")).clicked() {
                try_again(app);
            }
        });
        return;
    }
    let Some(who) = kept.and_then(|k| k.who.clone()) else {
        ui.label(RichText::new(tl!("Checking RISER…")).color(t.text_dim));
        return;
    };
    if !same_person(&a, &who) {
        let riser = if who.email.is_empty() { who.name.clone() } else { who.email.clone() };
        let text = crate::i18n::fmt(
            tl!("RISER signs you in as {riser}, but this mailbox is {mailbox}."),
            &[("riser", &mailcraft_names::shown(&riser, 120)), ("mailbox", &mailcraft_names::shown(&a.email, 120))],
        );
        ui.label(RichText::new(text).color(t.text_dim));
        return;
    }
    if let Some(trouble) = view.trouble.clone() {
        ui.label(RichText::new(said(&trouble, true)).color(t.red));
        if ui.button(tl!("Try again")).clicked() {
            try_again(app);
        }
    } else {
        match view.status.clone() {
            None => {
                ui.label(RichText::new(tl!("Checking RISER…")).color(t.text_dim));
            }
            Some(status) if status.tracked => tracked_view(app, ui, &status),
            Some(_) => picker(app, ui, now),
        }
    }
    ui.separator();
    let name = if who.name.is_empty() { who.email.clone() } else { who.name.clone() };
    ui.label(RichText::new(crate::i18n::fmt(tl!("Signed in to RISER as {name}"), &[("name", &name)])).small().color(t.text_dim));
}

/// The answer said under Track, for this email.
fn notice(app: &mut MailApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(notice) = app.riser.view.as_ref().and_then(|v| v.notice.clone()) else { return };
    let colour = match notice.tone {
        Tone::Done => t.green,
        Tone::Already => t.orange,
        Tone::Failed => t.red,
    };
    ui.label(RichText::new(notice.text).color(colour));
    if let Some(link) = notice.link {
        record_link(app, ui, &link);
    }
}

/// A record's name, opening its page in RISER in the browser.
fn record_link(app: &MailApp, ui: &mut Ui, link: &Link) {
    let page = app.services.riser.as_ref().and_then(|h| mailcraft_net::riser::record_page(&h.base, &link.entity, &link.record));
    let Some(page) = page else {
        ui.label(&link.title);
        return;
    };
    if ui.link(&link.title).on_hover_text(&page).clicked()
        && let Some(open) = &app.services.open_page
    {
        open(&page);
    }
}

fn tracked_view(app: &mut MailApp, ui: &mut Ui, status: &Status) {
    let has_notice = app.riser.view.as_ref().is_some_and(|v| v.notice.is_some());
    if has_notice {
        notice(app, ui);
    } else {
        let text = match &status.regarding {
            None => tl!("This email is tracked.").to_string(),
            Some(r) if r.title.is_none() => {
                crate::i18n::fmt(tl!("This email is tracked against a {table} record you do not have access to."), &[("table", &r.entity_label)])
            }
            Some(_) => tl!("This email is tracked. It lives on the record timeline:").to_string(),
        };
        ui.label(text);
        if let Some(link) = status.regarding.as_ref().and_then(link_of) {
            record_link(app, ui, &link);
        }
    }
    if !status.can_untrack {
        return;
    }
    let Some(v) = app.riser.view.as_ref() else { return };
    let busy = v.busy(app);
    let label = if busy {
        tl!("Untracking…")
    } else if v.confirm_untrack {
        tl!("Click again to confirm")
    } else {
        tl!("Untrack")
    };
    let t = Tokens::get(ui.ctx());
    if ui.add_enabled(!busy, egui::Button::new(RichText::new(label).color(t.red))).clicked() {
        untrack(app);
    }
}

fn picker(app: &mut MailApp, ui: &mut Ui, now: f64) {
    let t = Tokens::get(ui.ctx());
    let Some(v) = app.riser.view.as_ref() else { return };
    let account = v.account;
    let kept = app.riser.accounts.get(&account);
    let Some(targets) = kept.and_then(|k| k.targets.clone()) else {
        ui.label(RichText::new(tl!("Checking RISER…")).color(t.text_dim));
        return;
    };
    if targets.is_empty() {
        ui.label(RichText::new(tl!("You have no tables to file email on in RISER.")).color(t.text_dim));
        return;
    }
    let table = kept.and_then(|k| k.table.clone());
    let shown = table.as_ref().and_then(|e| targets.iter().find(|t| &t.entity == e)).map(|t| t.label.clone());
    ui.label(tl!("Table"));
    let mut picked = None;
    egui::ComboBox::from_id_salt("riser_table")
        .width(ui.available_width())
        .selected_text(shown.unwrap_or_else(|| tl!("What is this email about?").to_string()))
        .show_ui(ui, |ui| {
            for target in &targets {
                if ui.selectable_label(table.as_ref() == Some(&target.entity), &target.label).clicked() {
                    picked = Some(target.entity.clone());
                }
            }
        });
    if let Some(entity) = picked {
        choose_table(app, &entity);
    }
    ui.label(tl!("Record"));
    let Some(v) = app.riser.view.as_ref() else { return };
    let has_table = app.riser.accounts.get(&account).is_some_and(|k| k.table.is_some());
    let mut search = v.search.clone();
    let hint = if has_table { tl!("Search") } else { tl!("Pick a table first") };
    let resp = ui.add_enabled(has_table, egui::TextEdit::singleline(&mut search).hint_text(hint).desired_width(f32::INFINITY));
    let resp = crate::text_menu::field(resp);
    if resp.changed() {
        edit_search(app, &search, now);
    }
    if has_table {
        records(app, ui);
    }
    let Some(v) = app.riser.view.as_ref() else { return };
    let busy = v.busy(app);
    let ready = v.choice.is_some() && !busy;
    let label = if busy { tl!("Tracking…") } else { tl!("Track") };
    if crate::widgets::primary_button(ui, label, ready).clicked() && ready {
        track(app);
    }
    notice(app, ui);
}

/// The records the search found, a page of them, to pick one.
fn records(app: &mut MailApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(v) = app.riser.view.as_ref() else { return };
    if v.records_failed {
        ui.label(RichText::new(tl!("The record search failed. Type to try again.")).color(t.red));
        return;
    }
    let searching = app.riser.job.as_ref().is_some_and(|j| matches!(j.what, What::Records(_))) || v.edited_at.is_some() && v.records.is_none();
    let Some(found) = v.records.clone() else {
        if searching {
            ui.label(RichText::new(tl!("Searching…")).color(t.text_dim));
        }
        return;
    };
    if found.records.is_empty() {
        ui.label(RichText::new(tl!("No matches")).color(t.text_dim));
        return;
    }
    let chosen = v.choice.as_ref().map(|r| r.id.clone());
    let mut picked = None;
    for record in &found.records {
        if ui.selectable_label(chosen.as_ref() == Some(&record.id), &record.title).clicked() {
            picked = Some(record.id.clone());
        }
    }
    if let Some(id) = picked {
        choose_record(app, &id);
    }
    let size = u64::from(mailcraft_net::riser::PAGE_SIZE);
    if found.total <= size {
        return;
    }
    let from = u64::from(found.page.saturating_sub(1)).saturating_mul(size).saturating_add(1);
    let to = from.saturating_add(found.records.len() as u64).saturating_sub(1);
    let (mut back, mut on) = (false, false);
    ui.horizontal(|ui| {
        back = ui.add_enabled(found.page > 1, egui::Button::new(tl!("Previous"))).clicked();
        on = ui.add_enabled(to < found.total, egui::Button::new(tl!("Next"))).clicked();
        let range = crate::i18n::fmt(tl!("{n} of {total}"), &[("n", &format!("{from}–{to}")), ("total", &found.total.to_string())]);
        ui.label(RichText::new(range).color(t.text_dim));
    });
    if back || on {
        turn_page(app, on);
    }
}

#[cfg(test)]
#[path = "riser_tests.rs"]
mod tests;
