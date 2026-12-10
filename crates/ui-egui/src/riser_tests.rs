// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Track in RISER's window against a stand-in host: what it asks for and in which order, how it
//! follows the selection, the tokens it keeps, and why it won't for an email it can't track.

use std::sync::{Arc, Mutex, mpsc};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::Session;
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Directory, FolderKind, Message};
use mailcraft_net::riser::Tracked;

use super::*;

const EMAIL: &str = "dana@example.org";
const USER: &str = "16fd2706-8baf-433b-82eb-8c7fada847da";
const RECORD: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const OTHER: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const ACTIVITY: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
const NOW: f64 = 1_000_000.0;

type Jobs = Arc<Mutex<Vec<(RiserJob, mpsc::Sender<Outcome>)>>>;

/// A window with a Microsoft 365 work account whose sign-in is in memory, one email selected in
/// its Inbox, and a host that keeps every job for the test to answer.
fn app() -> (MailApp, Id, Id, Jobs) {
    let mut app = MailApp::new(Session::empty(), crate::Services::default());
    app.autosave = false;
    let account = app.execute("account.add", json!({"email": EMAIL, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    app.tokens.insert(account, Tokens { refresh: "account-refresh".into(), ..Default::default() });
    let message = add(&mut app, account, "a1@mail.example.org", "Quote for Warehouse B");
    app.execute("mail.select", json!({"id": message})).unwrap();
    let jobs = host(&mut app);
    (app, account, message, jobs)
}

fn host(app: &mut MailApp) -> Jobs {
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.riser = Some(Host {
        base: "https://riser.example.org".into(),
        run: Box::new(move |job| {
            let (tx, rx) = mpsc::channel();
            kept.lock().unwrap().push((job, tx));
            rx
        }),
    });
    jobs
}

fn add(app: &mut MailApp, account: Id, message_id: &str, subject: &str) -> Id {
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message { account, folder: inbox, message_id: message_id.into(), subject: subject.into(), ..Default::default() };
    app.session.mailbox.add_message(m).unwrap()
}

fn held(access: &str) -> Held {
    Held { access: Secret(access.into()), expires_at: i64::MAX / 2 }
}

fn who(email: &str) -> Identity {
    Identity { user_id: USER.into(), name: "Dana Example".into(), email: email.into(), admin: false }
}

fn regarding(title: Option<&str>) -> Regarding {
    Regarding { entity: "opportunity".into(), entity_label: "Opportunity".into(), record: RECORD.into(), title: title.map(String::from) }
}

/// The next job, which must be `call`; answered with `answer`.
fn reply(jobs: &Jobs, call: &Call, answer: Result<Answer, Failure>) -> RiserJob {
    reply_with(jobs, call, Outcome { answer, held: Some(held("riser-token")), refresh: None })
}

fn reply_with(jobs: &Jobs, call: &Call, outcome: Outcome) -> RiserJob {
    let (job, tx) = jobs.lock().unwrap().remove(0);
    assert_eq!(&job.call, call);
    tx.send(outcome).unwrap();
    job
}

fn asked(jobs: &Jobs) -> Vec<Call> {
    jobs.lock().unwrap().iter().map(|(job, _)| job.call.clone()).collect()
}

fn status(message_id: &str) -> Call {
    Call::Status { message_id: message_id.into() }
}

fn untracked() -> Status {
    Status { tracked: false, activity: None, can_untrack: false, regarding: None }
}

fn view(app: &MailApp) -> &View {
    app.riser.view.as_ref().unwrap()
}

/// Opened, RISER says who is signed in, and the email isn't tracked yet.
fn signed_in(app: &mut MailApp, jobs: &Jobs) {
    app.execute(COMMAND, json!({})).unwrap();
    drive(app, NOW);
    reply(jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
    drive(app, NOW);
    reply(jobs, &status("<a1@mail.example.org>"), Ok(Answer::Status(untracked())));
    drive(app, NOW);
}

fn targets() -> Vec<Target> {
    vec![Target { entity: "opportunity".into(), label: "Opportunity".into() }, Target { entity: "account".into(), label: "Account".into() }]
}

fn page(titles: &[(&str, &str)], page: u32, total: u64) -> Records {
    Records { records: titles.iter().map(|(id, title)| Record { id: (*id).into(), title: (*title).into() }).collect(), page, total }
}

#[test]
fn who_then_status_then_the_picker_then_track_then_untrack() {
    let (mut app, account, _, jobs) = app();
    // Nothing is asked before the window is open.
    drive(&mut app, NOW);
    assert!(asked(&jobs).is_empty());
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    let job = reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
    assert_eq!((job.refresh.as_str(), job.held.is_none(), job.interactive, job.login_hint.as_str()), ("account-refresh", true, false, EMAIL));
    drive(&mut app, NOW);
    // The status first, with the Message-ID in its angle brackets, and the token now held.
    let job = reply(&jobs, &status("<a1@mail.example.org>"), Ok(Answer::Status(untracked())));
    assert_eq!(job.held, Some(held("riser-token")));
    drive(&mut app, NOW);
    reply(&jobs, &Call::Targets, Ok(Answer::Targets(targets())));
    drive(&mut app, NOW);
    assert!(asked(&jobs).is_empty(), "no table chosen: no search");
    choose_table(&mut app, "opportunity");
    drive(&mut app, NOW);
    let first = Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 };
    reply(&jobs, &first, Ok(Answer::Records(page(&[(RECORD, "Warehouse B"), (OTHER, "Warehouse C")], 1, 12))));
    drive(&mut app, NOW);
    assert_eq!(view(&app).records.as_ref().unwrap().records.len(), 2);
    // Typing waits for the owner to stop, and drops what was chosen.
    choose_record(&mut app, RECORD);
    assert!(view(&app).choice.is_some());
    edit_search(&mut app, "ware", NOW);
    assert!(view(&app).choice.is_none());
    drive(&mut app, NOW + 100.0);
    assert!(asked(&jobs).is_empty());
    drive(&mut app, NOW + DEBOUNCE_MS);
    let search = Call::Records { entity: "opportunity".into(), search: "ware".into(), page: 1 };
    reply(&jobs, &search, Ok(Answer::Records(page(&[(RECORD, "Warehouse B")], 1, 11))));
    drive(&mut app, NOW + DEBOUNCE_MS);
    // The next page, and back.
    turn_page(&mut app, true);
    drive(&mut app, NOW + DEBOUNCE_MS);
    let second = Call::Records { entity: "opportunity".into(), search: "ware".into(), page: 2 };
    reply(&jobs, &second, Ok(Answer::Records(page(&[(OTHER, "Warehouse C")], 2, 11))));
    drive(&mut app, NOW + DEBOUNCE_MS);
    turn_page(&mut app, true);
    assert_eq!(view(&app).page, 2, "11 records: two pages");
    turn_page(&mut app, false);
    drive(&mut app, NOW + DEBOUNCE_MS);
    reply(&jobs, &search, Ok(Answer::Records(page(&[(RECORD, "Warehouse B")], 1, 11))));
    drive(&mut app, NOW + DEBOUNCE_MS);
    // A record that isn't shown can't be chosen; one that is, can, and Track files on it.
    choose_record(&mut app, "not-shown");
    assert!(view(&app).choice.is_none());
    track(&mut app);
    drive(&mut app, NOW + DEBOUNCE_MS);
    assert!(asked(&jobs).is_empty(), "nothing chosen: nothing tracked");
    choose_record(&mut app, RECORD);
    track(&mut app);
    drive(&mut app, NOW + DEBOUNCE_MS);
    let track_call = Call::Track { message_id: "<a1@mail.example.org>".into(), entity: "opportunity".into(), record: RECORD.into() };
    let tracked = Tracked { already: false, activity: ACTIVITY.into(), created_by: USER.into(), regarding: Some(regarding(Some("Warehouse B"))) };
    reply(&jobs, &track_call, Ok(Answer::Tracked(tracked)));
    drive(&mut app, NOW + DEBOUNCE_MS);
    let v = view(&app);
    let notice = v.notice.clone().unwrap();
    assert_eq!(notice.tone, Tone::Done);
    assert_eq!(notice.link.unwrap().title, "Opportunity: Warehouse B");
    assert!(v.status.as_ref().is_some_and(|s| s.tracked && s.can_untrack));
    // Untrack takes two clicks.
    untrack(&mut app);
    drive(&mut app, NOW + DEBOUNCE_MS);
    assert!(view(&app).confirm_untrack);
    assert!(asked(&jobs).is_empty());
    untrack(&mut app);
    drive(&mut app, NOW + DEBOUNCE_MS);
    reply(&jobs, &Call::Untrack { activity: ACTIVITY.into() }, Ok(Answer::Untracked));
    drive(&mut app, NOW + DEBOUNCE_MS);
    let v = view(&app);
    assert_eq!(v.status, Some(untracked()));
    assert!(v.notice.is_none() && !v.confirm_untrack);
    // The table is remembered for the account.
    assert_eq!(app.riser.accounts[&account].table.as_deref(), Some("opportunity"));
}

#[test]
fn already_tracked_by_someone_else_says_so_and_offers_no_untrack() {
    let (mut app, _, _, jobs) = app();
    signed_in(&mut app, &jobs);
    reply(&jobs, &Call::Targets, Ok(Answer::Targets(targets())));
    drive(&mut app, NOW);
    choose_table(&mut app, "opportunity");
    drive(&mut app, NOW);
    reply(&jobs, &Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 }, Ok(Answer::Records(page(&[(RECORD, "B")], 1, 1))));
    drive(&mut app, NOW);
    choose_record(&mut app, RECORD);
    track(&mut app);
    drive(&mut app, NOW);
    let call = Call::Track { message_id: "<a1@mail.example.org>".into(), entity: "opportunity".into(), record: RECORD.into() };
    let tracked = Tracked { already: true, activity: ACTIVITY.into(), created_by: OTHER.into(), regarding: Some(regarding(None)) };
    reply(&jobs, &call, Ok(Answer::Tracked(tracked)));
    drive(&mut app, NOW);
    let v = view(&app);
    let notice = v.notice.clone().unwrap();
    assert_eq!(notice.tone, Tone::Already);
    assert!(notice.text.contains("Opportunity record you do not have access to"), "{}", notice.text);
    assert_eq!(notice.link, None);
    assert!(!v.status.as_ref().unwrap().can_untrack);
    untrack(&mut app);
    assert!(!view(&app).confirm_untrack);
}

#[test]
fn a_refused_track_is_said_and_the_choice_kept() {
    let (mut app, _, _, jobs) = app();
    signed_in(&mut app, &jobs);
    reply(&jobs, &Call::Targets, Ok(Answer::Targets(targets())));
    drive(&mut app, NOW);
    choose_table(&mut app, "opportunity");
    drive(&mut app, NOW);
    reply(&jobs, &Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 }, Ok(Answer::Records(page(&[(RECORD, "B")], 1, 1))));
    drive(&mut app, NOW);
    choose_record(&mut app, RECORD);
    track(&mut app);
    drive(&mut app, NOW);
    let call = Call::Track { message_id: "<a1@mail.example.org>".into(), entity: "opportunity".into(), record: RECORD.into() };
    reply(&jobs, &call, Err(Failure::Refused("That email could not be found in your mailbox.".into())));
    drive(&mut app, NOW);
    let v = view(&app);
    assert_eq!(v.notice.as_ref().map(|n| (n.tone, n.text.as_str())), Some((Tone::Failed, "That email could not be found in your mailbox.")));
    assert!(v.choice.is_some() && v.status == Some(untracked()));
}

#[test]
fn the_window_follows_the_selection_and_lets_go_of_answers_for_another_email() {
    let (mut app, account, first, jobs) = app();
    let second = add(&mut app, account, "b2@mail.example.org", "Another");
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
    drive(&mut app, NOW);
    // The first email's status is on its way when the owner moves on.
    assert_eq!(asked(&jobs), vec![status("<a1@mail.example.org>")]);
    app.execute("mail.select", json!({"id": second})).unwrap();
    drive(&mut app, NOW);
    assert_eq!(view(&app).message, second);
    let tracked = Status { tracked: true, activity: Some(ACTIVITY.into()), can_untrack: true, regarding: Some(regarding(Some("B"))) };
    reply(&jobs, &status("<a1@mail.example.org>"), Ok(Answer::Status(tracked)));
    drive(&mut app, NOW);
    // Not taken for the second; whose own status is asked next.
    assert_eq!(view(&app).status, None);
    reply(&jobs, &status("<b2@mail.example.org>"), Ok(Answer::Status(untracked())));
    drive(&mut app, NOW);
    assert_eq!(view(&app).status, Some(untracked()));
    // Back to the first: asked afresh, nothing of before kept.
    app.execute("mail.select", json!({"id": first})).unwrap();
    drive(&mut app, NOW);
    let v = view(&app);
    assert!(v.message == first && v.status.is_none() && v.notice.is_none() && v.search.is_empty());
    // Nothing selected: nothing shown, nothing asked.
    app.session.sel = Default::default();
    drive(&mut app, NOW);
    assert!(app.riser.view.is_none());
}

#[test]
fn emails_it_cant_track_say_why_and_ask_nothing() {
    let (mut app, account, message, jobs) = app();
    let why = |app: &MailApp, id: Id| why_not(app, app.session.mailbox.message(id).unwrap());
    assert_eq!(why(&app, message), None);
    // A draft.
    Arc::make_mut(app.session.mailbox.messages.get_mut(&message).unwrap()).draft = true;
    assert_eq!(why(&app, message), Some("Drafts can't be tracked. Send the email first."));
    Arc::make_mut(app.session.mailbox.messages.get_mut(&message).unwrap()).draft = false;
    // No Message-ID.
    let none = add(&mut app, account, "", "No id");
    assert_eq!(why(&app, none), Some("This email has no Message-ID, so RISER can't find it."));
    // A shared mailbox.
    let shared = app.execute("account.addSharedMailbox", json!({"account": account, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    let in_shared = add(&mut app, shared, "s1@mail.example.org", "Shared");
    assert_eq!(why(&app, in_shared), Some("Email in a shared mailbox can't be tracked from here. Track it from your own mailbox."));
    // A personal Microsoft account, and one that doesn't sign in with Microsoft.
    let personal = app.execute("account.add", json!({"email": "pat@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    app.session.mailbox.accounts.iter_mut().find(|a| a.id == personal).unwrap().oauth.as_mut().unwrap().directory = Directory::Personal;
    app.tokens.insert(personal, Tokens { refresh: "r".into(), ..Default::default() });
    let in_personal = add(&mut app, personal, "p1@mail.example.org", "Personal");
    let imap =
        app.execute("account.add", json!({"email": "lee@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    let in_imap = add(&mut app, imap, "i1@mail.example.org", "Imap");
    for id in [in_personal, in_imap] {
        assert_eq!(why(&app, id), Some("Only email in your own Microsoft 365 work mailbox can be tracked in RISER."));
    }
    // No sign-in to mint a token from.
    app.tokens.clear();
    assert_eq!(why(&app, message), Some("Sign in to this account first (Send/Receive)."));
    app.execute(COMMAND, json!({})).unwrap();
    for id in [message, none, in_shared, in_personal, in_imap] {
        app.execute("mail.select", json!({"id": id})).unwrap();
        drive(&mut app, NOW);
    }
    assert!(asked(&jobs).is_empty());
}

#[test]
fn riser_signed_in_as_somebody_else_asks_nothing_more() {
    let (mut app, account, _, jobs) = app();
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who("someone.else@example.org"))));
    drive(&mut app, NOW);
    assert!(asked(&jobs).is_empty());
    let a = app.session.mailbox.account(account).unwrap();
    assert!(!same_person(a, &who("someone.else@example.org")));
    assert!(same_person(a, &who("DANA@example.org")));
    assert!(!same_person(a, &who("")));
}

#[test]
fn a_rotated_refresh_token_goes_where_the_accounts_is_kept_and_the_riser_token_stays_in_memory() {
    let (mut app, account, _, jobs) = app();
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    let outcome = Outcome { answer: Ok(Answer::WhoAmI(who(EMAIL))), held: Some(held("minted")), refresh: Some(Secret("rotated".into())) };
    reply_with(&jobs, &Call::WhoAmI, outcome);
    drive(&mut app, NOW);
    assert_eq!(app.tokens[&account].refresh, "rotated");
    // The next call goes with the token held and the rotated refresh token.
    let (job, _) = jobs.lock().unwrap().remove(0);
    assert_eq!((job.refresh.as_str(), job.held), ("rotated", Some(held("minted"))));
    // Nothing of the RISER token reaches what is saved.
    let saved = serde_json::to_string(&app.prefs()).unwrap() + &serde_json::to_string(&app.session.mailbox).unwrap();
    assert!(!saved.contains("minted"));
    // A rotation for a sign-in that has changed meanwhile is not taken.
    app.riser.accounts.get_mut(&account).unwrap().who = None;
    app.riser.job = None;
    drive(&mut app, NOW);
    app.tokens.get_mut(&account).unwrap().refresh = "signed-in-again".into();
    let outcome = Outcome { answer: Ok(Answer::WhoAmI(who(EMAIL))), held: Some(held("minted")), refresh: Some(Secret("late".into())) };
    reply_with(&jobs, &Call::WhoAmI, outcome);
    drive(&mut app, NOW);
    assert_eq!(app.tokens[&account].refresh, "signed-in-again");
}

#[test]
fn a_sign_in_that_doesnt_cover_riser_is_asked_on_microsofts_page_and_kept_for_the_session() {
    let (mut app, account, _, jobs) = app();
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    reply_with(&jobs, &Call::WhoAmI, Outcome { answer: Err(Failure::Consent), held: None, refresh: None });
    drive(&mut app, NOW);
    assert!(asked(&jobs).is_empty(), "no loop: the owner is asked");
    sign_in(&mut app);
    let outcome = Outcome { answer: Ok(Answer::WhoAmI(who(EMAIL))), held: Some(held("page")), refresh: Some(Secret("own-refresh".into())) };
    let job = reply_with(&jobs, &Call::WhoAmI, outcome);
    assert!(job.interactive && job.refresh.is_empty() && job.held.is_none());
    drive(&mut app, NOW);
    // The account's own sign-in is left as it was; RISER's goes with the next call.
    assert_eq!(app.tokens[&account].refresh, "account-refresh");
    let (job, _) = jobs.lock().unwrap().remove(0);
    assert_eq!(job.call, status("<a1@mail.example.org>"));
    assert_eq!(job.refresh, "own-refresh");
    // Somebody else signed in on the page: none of it is kept.
    app.riser = Riser { open: true, opening: app.session.openings(), ..Default::default() };
    app.riser.accounts.entry(account).or_default().trouble = Some(Failure::Consent);
    follow(&mut app);
    sign_in(&mut app);
    let outcome =
        Outcome { answer: Ok(Answer::WhoAmI(who("other@example.org"))), held: Some(held("page")), refresh: Some(Secret("their-refresh".into())) };
    reply_with(&jobs, &Call::WhoAmI, outcome);
    drive(&mut app, NOW);
    let kept = &app.riser.accounts[&account];
    assert!(kept.own_refresh.is_none() && kept.held.is_none());
}

#[test]
fn trouble_stops_the_asking_until_try_again() {
    let (mut app, _, _, jobs) = app();
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    reply(&jobs, &Call::WhoAmI, Err(Failure::Unreachable));
    for _ in 0..3 {
        drive(&mut app, NOW);
    }
    assert!(asked(&jobs).is_empty());
    try_again(&mut app);
    drive(&mut app, NOW);
    assert_eq!(asked(&jobs), vec![Call::WhoAmI]);
}

#[test]
fn only_a_build_that_names_riser_offers_it() {
    let (mut app, _, _, _) = app();
    app.services.riser = None;
    assert!(app.execute(COMMAND, json!({})).is_err());
    assert!(!crate::ribbon::describe(&app).items().any(|i| i.key == COMMAND));
    let _ = host(&mut app);
    assert!(crate::ribbon::describe(&app).items().any(|i| i.key == COMMAND));
    assert_eq!(mailcraft_engine::agent::access(COMMAND), Some(mailcraft_engine::agent::Access::Never));
}

fn window(app: MailApp) -> Harness<'static, MailApp> {
    let mut harness = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    harness.run_steps(4);
    harness
}

#[test]
fn the_window_shows_the_record_and_untrack_asks_twice() {
    let (app, _, _, jobs) = app();
    let mut h = window(app);
    h.state_mut().execute(COMMAND, json!({})).unwrap();
    h.run_steps(3);
    assert!(h.state().riser.open);
    reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
    h.run_steps(3);
    let tracked = Status { tracked: true, activity: Some(ACTIVITY.into()), can_untrack: true, regarding: Some(regarding(Some("Warehouse B"))) };
    reply(&jobs, &status("<a1@mail.example.org>"), Ok(Answer::Status(tracked)));
    h.run_steps(3);
    assert!(h.query_by_label("This email is tracked. It lives on the record timeline:").is_some());
    assert!(h.query_by_label("Opportunity: Warehouse B").is_some());
    assert!(h.query_by_label("Signed in to RISER as Dana Example").is_some());
    h.get_by_label("Untrack").click();
    h.run_steps(3);
    assert!(h.query_by_label("Click again to confirm").is_some());
    assert!(asked(&jobs).is_empty());
}

/// A Graph job that brought tokens without a refresh token leaves an entry that holds none: the
/// window passes over it to the session's newest sign-in, and never takes the credential store's
/// (which another program filing under the same name may have written) while the session has one.
#[test]
fn an_entry_without_a_refresh_token_is_passed_over_for_the_sessions_newest() {
    let (mut app, account, _, jobs) = app();
    app.tokens.insert(account, Tokens { access: "mail-access".into(), ..Default::default() });
    app.graph_tokens.insert(account, Tokens { refresh: "graph-refresh".into(), ..Default::default() });
    app.ui.remember_sign_in = true;
    let key = MailApp::secret_key("refresh", app.session.mailbox.account(account).unwrap());
    app.secret_cache.insert(key, "store-refresh".into());
    app.execute(COMMAND, json!({})).unwrap();
    drive(&mut app, NOW);
    let job = reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
    assert_eq!(job.refresh, "graph-refresh");
    // With nothing in the session, the store's is taken.
    app.tokens.clear();
    app.graph_tokens.clear();
    assert_eq!(account_refresh(&app, account).as_deref(), Some("store-refresh"));
}

#[test]
fn the_panes_width_is_the_owners_within_what_the_mail_view_leaves() {
    // Nothing (or nonsense) kept: the width it starts at.
    for saved in [0.0, -5.0, f32::NAN, f32::INFINITY] {
        assert_eq!(pane_width(saved, 1400.0), (PANE_WIDTH, 1400.0 - 520.0));
    }
    assert_eq!(pane_width(500.0, 1400.0).0, 500.0);
    assert_eq!(pane_width(2000.0, 1400.0).0, 880.0, "never more than leaves the mail its room");
    assert_eq!(pane_width(100.0, 1400.0).0, PANE_MIN);
    assert_eq!(pane_width(500.0, 600.0), (PANE_MIN, PANE_MIN), "a narrow window: the narrowest pane");
}

/// The pane is docked at the right edge of the mail view, beside the reading pane (which gives
/// it room, never under it), at the width kept in `ui.json`; its ✕ closes it, and opened again it
/// comes back docked at the same width.
#[test]
fn the_pane_docks_at_the_right_of_the_reading_pane_and_its_x_closes_it() {
    let (mut app, _, _, _) = app();
    app.ui.riser_width = 420.0;
    let mut h = window(app);
    assert!(h.state().hit.rect("riserPane", 0).is_none(), "not until it is opened");
    h.state_mut().execute(COMMAND, json!({})).unwrap();
    h.run_steps(4);
    let pane = h.state().hit.rect("riserPane", 0).expect("docked");
    assert!((pane.width() - 420.0).abs() < 2.0, "{pane:?}");
    assert!(pane.right() > 1380.0, "at the right edge: {pane:?}");
    // The reading pane ends where the pane starts: the subject it shows is left of the pane.
    let subject = h.get_all_by_label("Quote for Warehouse B").map(|n| n.rect()).filter(|r| r.right() <= pane.left() + 1.0).count();
    assert!(subject >= 1, "the list and the reading pane keep to the left of the pane");
    h.get_by_label("✕").click();
    h.run_steps(3);
    assert!(!h.state().riser.open && h.state().hit.rect("riserPane", 0).is_none());
    h.state_mut().execute(COMMAND, json!({})).unwrap();
    h.run_steps(4);
    let again = h.state().hit.rect("riserPane", 0).expect("docked again");
    assert!((again.width() - 420.0).abs() < 2.0, "{again:?}");
    assert!((h.state().ui.riser_width - 420.0).abs() < 2.0);
}

/// Shots of the mail view with the pane docked, untracked (the picker) and tracked, in light and
/// dark, with the ribbon's Track in RISER button, when `MAILCRAFT_SHOTS_DIR` says where.
#[test]
fn shots_of_the_docked_pane() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    for theme in ["light", "dark"] {
        for tracked in [false, true] {
            let (mut app, _, _, jobs) = app();
            // The tracked shots show the classic ribbon, with the button's label under its icon.
            app.ui.ribbon_mode = if tracked { crate::ribbon::Mode::Classic } else { crate::ribbon::Mode::Simplified };
            app.ui.theme = if theme == "dark" { crate::theme::Appearance::Dark } else { crate::theme::Appearance::Light };
            let mut h = window(app);
            h.state_mut().execute(COMMAND, json!({})).unwrap();
            h.run_steps(3);
            reply(&jobs, &Call::WhoAmI, Ok(Answer::WhoAmI(who(EMAIL))));
            h.run_steps(3);
            let status_now = if tracked {
                Status { tracked: true, activity: Some(ACTIVITY.into()), can_untrack: true, regarding: Some(regarding(Some("Warehouse B"))) }
            } else {
                untracked()
            };
            reply(&jobs, &status("<a1@mail.example.org>"), Ok(Answer::Status(status_now)));
            h.run_steps(3);
            if !tracked {
                reply(&jobs, &Call::Targets, Ok(Answer::Targets(targets())));
                h.run_steps(3);
                choose_table(h.state_mut(), "opportunity");
                h.run_steps(3);
                let first = Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 };
                reply(&jobs, &first, Ok(Answer::Records(page(&[(RECORD, "Warehouse B"), (OTHER, "Warehouse C")], 1, 2))));
                h.run_steps(3);
                choose_record(h.state_mut(), RECORD);
            }
            h.run_steps(6);
            let state = if tracked { "tracked" } else { "untracked" };
            h.render().unwrap().save(std::path::Path::new(&dir).join(format!("riser-{state}-{theme}.png"))).unwrap();
        }
    }
}
