// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The RISER client against a stand-in RISER on this machine: each call and its answer, the
//! token minted again on a 401, and answers that aren't one. Nothing here reaches RISER or
//! Microsoft.

use std::cell::Cell;

use mailcraft_model::sync::Tokens;
use proptest::prelude::*;
use serde_json::Value;

use super::*;
use crate::fake::{FakeHttp, json_answer};

const NOW: i64 = 1_800_000_000;
const MESSAGE: &str = "<a1b2.c3@mail.example.org>";
const RECORD: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const ACTIVITY: &str = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
const USER: &str = "16fd2706-8baf-433b-82eb-8c7fada847da";

/// A token as the token endpoint mints it: `access`, good for an hour, with `refresh`.
fn minted(access: &str, refresh: &str) -> Tokens {
    Tokens { access: access.into(), refresh: refresh.into(), expires_at: NOW + 3600, ..Default::default() }
}

fn held(access: &str) -> Held {
    Held { access: Secret(access.into()), expires_at: NOW + 3600 }
}

/// `call` to the stand-in with the token `held`, minting `minted("new", "rotated")` when one
/// is wanted; and how many were minted.
fn ask(fake: &FakeHttp, held: Option<Held>, call: &Call) -> (Outcome, usize) {
    let mints = Cell::new(0);
    let outcome = run_at(&fake.url(""), held, call, NOW, &mut || {
        mints.set(mints.get() + 1);
        Ok(minted("new", "rotated"))
    });
    (outcome, mints.get())
}

fn head_and_body(request: &str) -> (String, String) {
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    (head.to_string(), body.to_string())
}

#[test]
fn the_status_is_asked_by_message_id_with_the_bearer_token_alone() {
    let fake = FakeHttp::answering(json_answer(
        "200 OK",
        &format!(
            r#"{{"tracked":true,"activityId":"{ACTIVITY}","canUntrack":true,"regarding":{{"entity":"opportunity","entityLabel":"Opportunity","recordId":"{RECORD}","recordTitle":"Warehouse B"}}}}"#
        ),
    ));
    let (outcome, mints) = ask(&fake, Some(held("kept")), &Call::Status { message_id: MESSAGE.into() });
    assert_eq!(mints, 0, "a token still good is used");
    let Ok(Answer::Status(status)) = outcome.answer else { panic!("{:?}", outcome.answer) };
    assert!(status.tracked && status.can_untrack);
    assert_eq!(status.activity.as_deref(), Some(ACTIVITY));
    let regarding = status.regarding.unwrap();
    assert_eq!(
        (regarding.entity.as_str(), regarding.entity_label.as_str(), regarding.title.as_deref()),
        ("opportunity", "Opportunity", Some("Warehouse B"))
    );
    assert_eq!(outcome.held, Some(held("kept")));
    assert_eq!(outcome.refresh, None);
    let (head, body) = head_and_body(&fake.request(0));
    assert!(head.starts_with("GET /v1/email/track/status?internetMessageId=%3Ca1b2.c3%40mail.example.org%3E HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("Authorization: Bearer kept\r\n"), "{head}");
    assert!(head.contains("Accept: application/json\r\n"), "{head}");
    for never in ["cookie:", "referer:"] {
        assert!(!head.to_ascii_lowercase().contains(never), "{never} in {head}");
    }
    assert!(body.is_empty());
}

#[test]
fn untracked_mail_points_nowhere_and_a_hidden_record_has_no_title() {
    let fake = FakeHttp::answering(json_answer("200 OK", r#"{"tracked":false,"activityId":null,"canUntrack":false,"regarding":null}"#));
    let (outcome, _) = ask(&fake, Some(held("t")), &Call::Status { message_id: MESSAGE.into() });
    assert_eq!(outcome.answer, Ok(Answer::Status(Status { tracked: false, activity: None, can_untrack: false, regarding: None })));
    let fake = FakeHttp::answering(json_answer(
        "200 OK",
        &format!(
            r#"{{"tracked":true,"activityId":"{ACTIVITY}","canUntrack":false,"regarding":{{"entity":"account","entityLabel":"Account","recordId":"{RECORD}","recordTitle":null}}}}"#
        ),
    ));
    let (outcome, _) = ask(&fake, Some(held("t")), &Call::Status { message_id: MESSAGE.into() });
    let Ok(Answer::Status(status)) = outcome.answer else { panic!() };
    assert_eq!(status.regarding.unwrap().title, None);
    // Untracked mail that names a record is no answer of RISER's.
    let fake =
        FakeHttp::answering(json_answer("200 OK", &format!(r#"{{"tracked":false,"activityId":"{ACTIVITY}","canUntrack":false,"regarding":null}}"#)));
    assert_eq!(ask(&fake, Some(held("t")), &Call::Status { message_id: MESSAGE.into() }).0.answer, Err(Failure::Garbled));
}

#[test]
fn tracking_sends_the_message_id_and_the_record_and_tells_new_from_already() {
    let activity = format!(
        r#"{{"id":"{ACTIVITY}","createdBy":"{USER}","subject":"Quote","regarding":{{"entity":"opportunity","entityLabel":"Opportunity","recordId":"{RECORD}","recordTitle":"Warehouse B"}}}}"#
    );
    let fake = FakeHttp::answering(json_answer("201 Created", &format!(r#"{{"activity":{activity},"alreadyTracked":false}}"#)));
    let call = Call::Track { message_id: MESSAGE.into(), entity: "opportunity".into(), record: RECORD.into() };
    let (outcome, _) = ask(&fake, Some(held("t")), &call);
    let Ok(Answer::Tracked(tracked)) = outcome.answer else { panic!("{:?}", outcome.answer) };
    assert!(!tracked.already);
    assert_eq!((tracked.activity.as_str(), tracked.created_by.as_str()), (ACTIVITY, USER));
    let (head, body) = head_and_body(&fake.request(0));
    assert!(head.starts_with("POST /v1/email/track HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("Content-Type: application/json\r\n"), "{head}");
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json, serde_json::json!({"internetMessageId": MESSAGE, "regarding": {"entity": "opportunity", "recordId": RECORD}}));
    // Tracked before, by anyone: 200.
    let fake = FakeHttp::answering(json_answer("200 OK", &format!(r#"{{"activity":{activity},"alreadyTracked":true}}"#)));
    let Ok(Answer::Tracked(tracked)) = ask(&fake, Some(held("t")), &call).0.answer else { panic!() };
    assert!(tracked.already);
    // A status that says one thing and a body that says the other.
    let fake = FakeHttp::answering(json_answer("201 Created", &format!(r#"{{"activity":{activity},"alreadyTracked":true}}"#)));
    assert_eq!(ask(&fake, Some(held("t")), &call).0.answer, Err(Failure::Garbled));
}

#[test]
fn the_tables_and_a_page_of_records_are_read() {
    let fake = FakeHttp::answering(json_answer(
        "200 OK",
        r#"[{"entity":"opportunity","label":"Opportunity"},{"entity":"account","label":"Account\u202e\n"},{"entity":"opportunity","label":"Twice"}]"#,
    ));
    let (outcome, _) = ask(&fake, Some(held("t")), &Call::Targets);
    assert_eq!(
        outcome.answer,
        Ok(Answer::Targets(vec![
            Target { entity: "opportunity".into(), label: "Opportunity".into() },
            Target { entity: "account".into(), label: "Account".into() },
        ]))
    );
    assert!(fake.request(0).starts_with("GET /v1/email/track/targets HTTP/1.1\r\n"));
    let fake = FakeHttp::answering(json_answer(
        "200 OK",
        &format!(r#"{{"records":[{{"id":"{RECORD}","title":"Warehouse B"}}],"page":2,"pageSize":10,"totalCount":11}}"#),
    ));
    let call = Call::Records { entity: "opportunity".into(), search: "ware house*".into(), page: 2 };
    let (outcome, _) = ask(&fake, Some(held("t")), &call);
    assert_eq!(
        outcome.answer,
        Ok(Answer::Records(Records { records: vec![Record { id: RECORD.into(), title: "Warehouse B".into() }], page: 2, total: 11 }))
    );
    assert!(
        fake.request(0).starts_with("GET /v1/email/track/records?entity=opportunity&search=ware%20house%2A&page=2&pageSize=10 HTTP/1.1\r\n"),
        "{}",
        fake.request(0)
    );
    // No search: the table's first records.
    let fake = FakeHttp::answering(json_answer("200 OK", r#"{"records":[],"page":1,"pageSize":10,"totalCount":0}"#));
    ask(&fake, Some(held("t")), &Call::Records { entity: "opportunity".into(), search: "  ".into(), page: 1 });
    assert!(fake.request(0).starts_with("GET /v1/email/track/records?entity=opportunity&page=1&pageSize=10 HTTP/1.1\r\n"));
}

#[test]
fn untracking_deletes_the_activity() {
    for answer in [json_answer("200 OK", r#"{"ok":true}"#), b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_vec()] {
        let fake = FakeHttp::answering(answer);
        let (outcome, _) = ask(&fake, Some(held("t")), &Call::Untrack { activity: ACTIVITY.into() });
        assert_eq!(outcome.answer, Ok(Answer::Untracked));
        assert!(fake.request(0).starts_with(&format!("DELETE /v1/activities/{ACTIVITY} HTTP/1.1\r\n")));
    }
    let fake = FakeHttp::answering(json_answer("200 OK", r#"{"ok":false}"#));
    assert_eq!(ask(&fake, Some(held("t")), &Call::Untrack { activity: ACTIVITY.into() }).0.answer, Err(Failure::Garbled));
    let fake = FakeHttp::answering(json_answer(
        "403 Forbidden",
        r#"{"statusCode":403,"error":"Forbidden","message":"Only the person who tracked it may untrack it."}"#,
    ));
    assert_eq!(
        ask(&fake, Some(held("t")), &Call::Untrack { activity: ACTIVITY.into() }).0.answer,
        Err(Failure::Refused("Only the person who tracked it may untrack it.".into()))
    );
}

#[test]
fn a_held_token_refused_with_401_is_minted_again_once() {
    let fake = FakeHttp::start(|n, _| if n == 0 { json_answer("401 Unauthorized", "{}") } else { json_answer("200 OK", "[]") });
    let (outcome, mints) = ask(&fake, Some(held("stale")), &Call::Targets);
    assert_eq!(outcome.answer, Ok(Answer::Targets(Vec::new())));
    assert_eq!((mints, fake.asked()), (1, 2));
    assert!(fake.request(0).contains("Authorization: Bearer stale\r\n"));
    assert!(fake.request(1).contains("Authorization: Bearer new\r\n"));
    // The new token is the one held now, and the rotated refresh token goes back to the window.
    assert_eq!(outcome.held, Some(held("new")));
    assert_eq!(outcome.refresh, Some(Secret("rotated".into())));
}

#[test]
fn a_new_token_refused_is_not_minted_again() {
    let fake = FakeHttp::answering(json_answer("401 Unauthorized", "{}"));
    let (outcome, mints) = ask(&fake, None, &Call::Targets);
    assert_eq!(outcome.answer, Err(Failure::SignIn));
    assert_eq!(outcome.held, None);
    assert_eq!((mints, fake.asked()), (1, 1));
    // Held, refused, minted, refused again: twice and no more.
    let fake = FakeHttp::answering(json_answer("401 Unauthorized", "{}"));
    let (outcome, mints) = ask(&fake, Some(held("stale")), &Call::Targets);
    assert_eq!(outcome.answer, Err(Failure::SignIn));
    assert_eq!((mints, fake.asked()), (1, 2));
}

#[test]
fn a_token_about_to_run_out_is_not_sent() {
    let fake = FakeHttp::answering(json_answer("200 OK", "[]"));
    let (outcome, mints) = ask(&fake, Some(Held { access: Secret("old".into()), expires_at: NOW + 60 }), &Call::Targets);
    assert_eq!(mints, 1);
    assert!(fake.request(0).contains("Authorization: Bearer new\r\n"));
    assert_eq!(outcome.held, Some(held("new")));
}

#[test]
fn a_token_that_cant_be_had_sends_nothing_and_says_why() {
    let fake = FakeHttp::answering(json_answer("200 OK", "[]"));
    let errors: [(fn() -> NetError, Failure); 3] = [
        (|| NetError::ConsentNeeded("the sign-in doesn't cover RISER".into()), Failure::Consent),
        (|| NetError::Proto(mailcraft_proto::ProtoError::Auth("over".into())), Failure::SignInOver),
        (|| NetError::Proto(mailcraft_proto::ProtoError::Protocol("nonsense".into())), Failure::Unavailable),
    ];
    for (error, want) in errors {
        let outcome = run_at(&fake.url(""), None, &Call::Targets, NOW, &mut || Err(error()));
        assert_eq!((outcome.answer, outcome.held), (Err(want), None));
    }
    assert_eq!(fake.asked(), 0);
}

#[test]
fn what_riser_wouldnt_take_is_never_sent() {
    let fake = FakeHttp::answering(json_answer("200 OK", "{}"));
    for call in [
        Call::Status { message_id: "a1b2@mail.example.org".into() },
        Call::Status { message_id: "<a b@mail.example.org>".into() },
        Call::Status { message_id: format!("<{}@example.org>", "x".repeat(MAX_MESSAGE_ID)) },
        Call::Track { message_id: MESSAGE.into(), entity: "../admin".into(), record: RECORD.into() },
        Call::Track { message_id: MESSAGE.into(), entity: "opportunity".into(), record: "../../v1/admin".into() },
        Call::Records { entity: "opportunity".into(), search: "x".repeat(MAX_SEARCH + 1), page: 1 },
        Call::Records { entity: "opportunity".into(), search: String::new(), page: 0 },
        Call::Untrack { activity: format!("{ACTIVITY}?x=1") },
    ] {
        let (outcome, mints) = ask(&fake, Some(held("t")), &call);
        assert_eq!((outcome.answer, mints), (Err(Failure::NotSent), 0), "{call:?}");
    }
    assert_eq!(fake.asked(), 0);
}

#[test]
fn answers_that_arent_risers_are_garbled_and_refusals_are_cleaned() {
    let status = Call::Status { message_id: MESSAGE.into() };
    for (answer, want) in [
        (json_answer("200 OK", "not json"), Failure::Garbled),
        (json_answer("200 OK", r#"{"tracked":"yes"}"#), Failure::Garbled),
        (json_answer("200 OK", r#"{"tracked":true,"activityId":"../x","canUntrack":true,"regarding":null}"#), Failure::Garbled),
        (json_answer("302 Found", "{}"), Failure::Garbled),
        (json_answer("503 Service Unavailable", "{}"), Failure::Unavailable),
        (json_answer("429 Too Many Requests", "{}"), Failure::Unavailable),
        (
            json_answer("404 Not Found", r#"{"message":"That email could not be found\n in your mailbox.\u0007"}"#),
            Failure::Refused("That email could not be found in your mailbox.".into()),
        ),
        (json_answer("400 Bad Request", "<html>"), Failure::Refused(String::new())),
        (json_answer("200 OK", &format!(r#"{{"tracked":false,"pad":"{}"}}"#, "x".repeat(MAX_ANSWER))), Failure::Garbled),
    ] {
        let fake = FakeHttp::answering(answer);
        assert_eq!(ask(&fake, Some(held("t")), &status).0.answer, Err(want));
    }
    // A long reason is cut for showing.
    let fake = FakeHttp::answering(json_answer("409 Conflict", &format!(r#"{{"message":"{}"}}"#, "y".repeat(5000))));
    let Err(Failure::Refused(said)) = ask(&fake, Some(held("t")), &status).0.answer else { panic!() };
    assert!(said.chars().count() <= 200, "{}", said.len());
    // More records than a page holds.
    let many: Vec<String> = (0..11).map(|_| format!(r#"{{"id":"{RECORD}","title":"r"}}"#)).collect();
    let fake = FakeHttp::answering(json_answer("200 OK", &format!(r#"{{"records":[{}],"page":1,"pageSize":10,"totalCount":11}}"#, many.join(","))));
    let call = Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 };
    assert_eq!(ask(&fake, Some(held("t")), &call).0.answer, Err(Failure::Garbled));
}

#[test]
fn who_is_signed_in_is_read_from_a_long_answer() {
    let permissions: Vec<String> = (0..8000).map(|n| format!(r#""capability:{n}""#)).collect();
    let body = format!(
        r#"{{"userId":"{USER}","displayName":"Dana Example","email":"dana@example.org","isSystemAdmin":false,"roleIds":[],"capabilities":[{}],"entities":{{}},"lockedEntities":[]}}"#,
        permissions.join(",")
    );
    assert!(body.len() > MAX_ANSWER);
    let fake = FakeHttp::answering(json_answer("200 OK", &body));
    let (outcome, _) = ask(&fake, Some(held("t")), &Call::WhoAmI);
    assert_eq!(
        outcome.answer,
        Ok(Answer::WhoAmI(Identity { user_id: USER.into(), name: "Dana Example".into(), email: "dana@example.org".into(), admin: false }))
    );
    assert!(fake.request(0).starts_with("GET /v1/meta/whoami HTTP/1.1\r\n"));
    let fake = FakeHttp::answering(json_answer("200 OK", &format!(r#"{{"userId":"{USER}","displayName":"Dana","email":null}}"#)));
    let Ok(Answer::WhoAmI(who)) = ask(&fake, Some(held("t")), &Call::WhoAmI).0.answer else { panic!() };
    assert_eq!(who.email, "");
}

#[test]
fn no_secret_shows_in_debug() {
    let fake = FakeHttp::start(|n, _| if n == 0 { json_answer("401 Unauthorized", "{}") } else { json_answer("200 OK", "[]") });
    let mut mint = || Ok(minted("access-secret-2", "refresh-secret-2"));
    let outcome = run_at(&fake.url(""), Some(held("access-secret-1")), &Call::Targets, NOW, &mut mint);
    let shown = format!("{outcome:?}");
    for secret in ["access-secret-1", "access-secret-2", "refresh-secret-2"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[test]
fn a_riser_that_isnt_there_is_unreachable() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let outcome = run_at(&format!("http://127.0.0.1:{port}"), Some(held("t")), &Call::Targets, NOW, &mut || Ok(minted("n", "")));
    assert_eq!(outcome.answer, Err(Failure::Unreachable));
}

#[test]
fn the_build_settings_take_an_https_address_one_scope_and_one_directory() {
    let scope = "api://0f8fad5b-d9cb-469f-a165-70867728950e/access_as_user";
    let s = Settings::from_build(Some(" https://riser.example.org/ "), Some(scope), Some(" Example.ORG ")).unwrap();
    assert_eq!((s.base.as_str(), s.scope.as_str(), s.tenant.as_str()), ("https://riser.example.org", scope, "example.org"));
    assert_eq!(s.record_page("opportunity", RECORD).unwrap(), format!("https://riser.example.org/e/opportunity/{RECORD}"));
    assert_eq!(s.record_page("../x", RECORD), None);
    assert_eq!(s.record_page("opportunity", "a/b"), None);
    let guid = Settings::from_build(Some("https://riser.example.org"), Some(scope), Some(USER)).unwrap();
    assert_eq!(guid.tenant, USER);
    let ok = (Some("https://riser.example.org"), Some(scope), Some("example.org"));
    for (url, scope, tenant) in [
        (None, ok.1, ok.2),
        (ok.0, None, ok.2),
        (ok.0, ok.1, None),
        (Some(""), ok.1, ok.2),
        (Some("http://riser.example.org"), ok.1, ok.2),
        (Some("https://riser.example.org/?x=1"), ok.1, ok.2),
        (Some("https://user@riser.example.org"), ok.1, ok.2),
        (ok.0, Some(""), ok.2),
        (ok.0, Some("two scopes"), ok.2),
        (ok.0, ok.1, Some("")),
        (ok.0, ok.1, Some("common")),
        (ok.0, ok.1, Some("Organizations")),
        (ok.0, ok.1, Some("consumers")),
        (ok.0, ok.1, Some("example.org/../x")),
        (ok.0, ok.1, Some("-example.org")),
        (ok.0, ok.1, Some("example..org")),
    ] {
        assert_eq!(Settings::from_build(url, scope, tenant), None, "{url:?} {scope:?} {tenant:?}");
    }
}

#[test]
fn release_keys_are_read_from_a_comma_separated_list() {
    assert_eq!(key_of("a,b", 0), "a");
    assert_eq!(key_of(" a , b ,c", 1), "b");
    assert_eq!(key_of(" a , b ,c", 2), "c");
    assert_eq!(key_of("a", 1), "");
    assert_eq!(key_of("", 0), "");
    assert!(same("abc", "abc") && !same("abc", "abd") && !same("ab", "abc"));
    // Whatever the build was given, upstream's keys are never Blackhawk's.
    for key in RELEASE_KEYS {
        assert!(!UPSTREAM_KEYS.contains(&key), "{key}");
        assert!(key.is_empty() || mailcraft_charset::base64::STANDARD.decode(key).is_ok_and(|k| k.len() == 32), "{key}");
    }
}

#[test]
fn updates_come_from_blackhawks_releases_alone() {
    assert_eq!(crate::update::ASKED, &[RELEASES]);
    assert_eq!(crate::update::RELEASE_KEYS, RELEASE_KEYS);
    let upstream: Vec<[u8; 32]> = crate::update_download::keys_of(&UPSTREAM_KEYS);
    assert_eq!(upstream.len(), 2);
    assert!(crate::update_download::release_keys().iter().all(|key| !upstream.contains(key)));
    // Blackhawk's newest release is read, and of its files only those of Blackhawk's repository.
    let release = serde_json::json!({
        "tag_name": "v0.18.0",
        "prerelease": false,
        "html_url": "https://github.com/ChrisFontanini/blackhawk-mailcraft/releases/tag/v0.18.0",
        "body": "",
        "assets": [
            {"name": "MailCraft-0.18.0-x64.msi", "size": 10, "browser_download_url": "https://github.com/ChrisFontanini/blackhawk-mailcraft/releases/download/v0.18.0/MailCraft-0.18.0-x64.msi"},
            {"name": "SHA256SUMS.txt", "size": 1, "browser_download_url": "https://github.com/UCSLabs/mailcraft/releases/download/v0.18.0/SHA256SUMS.txt"},
        ],
    });
    let fake = FakeHttp::answering(json_answer("200 OK", &release.to_string()));
    let found = crate::update::latest_of(&fake.url(""), crate::update::ASKED, false).unwrap();
    assert_eq!(fake.asked(), 1);
    assert!(fake.request(0).starts_with("GET /repos/ChrisFontanini/blackhawk-mailcraft/releases/latest HTTP/1.1\r\n"), "{}", fake.request(0));
    assert_eq!(found.page, "https://github.com/ChrisFontanini/blackhawk-mailcraft/releases/tag/v0.18.0");
    assert_eq!(found.assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["MailCraft-0.18.0-x64.msi"]);
    // No release of Blackhawk's: nothing else is asked.
    let fake = FakeHttp::answering(json_answer("404 Not Found", "{}"));
    assert!(crate::update::latest_of(&fake.url(""), crate::update::ASKED, false).is_err());
    assert_eq!(fake.asked(), 1);
}

proptest! {
    #[test]
    fn arbitrary_answers_never_panic(status in 100u16..600, bytes in proptest::collection::vec(any::<u8>(), 0..300), json in "\\PC{0,200}") {
        let calls = [
            Call::WhoAmI,
            Call::Status { message_id: MESSAGE.into() },
            Call::Track { message_id: MESSAGE.into(), entity: "opportunity".into(), record: RECORD.into() },
            Call::Targets,
            Call::Records { entity: "opportunity".into(), search: String::new(), page: 1 },
            Call::Untrack { activity: ACTIVITY.into() },
        ];
        for call in &calls {
            let _ = answer(call, status, &bytes, MAX_ANSWER);
            let _ = answer(call, status, json.as_bytes(), MAX_ANSWER);
        }
    }
}

#[test]
fn only_microsofts_code_is_logged_of_a_refusal() {
    let refused = NetError::Proto(mailcraft_proto::ProtoError::Auth("AADSTS700082: The refresh token for dana@example.org has expired".into()));
    assert_eq!(code_of(&refused), "AADSTS700082");
    let bare = NetError::Proto(mailcraft_proto::ProtoError::Auth("the earlier sign-in is no longer good".into()));
    assert_eq!(code_of(&bare), "refused, no AADSTS code");
    assert_eq!(code_of(&NetError::ConsentNeeded("AADSTS65001".into())), "AADSTS65001");
}

/// RISER's API is single-tenant: Microsoft refuses its tokens at `/common` (AADSTS50194). They are
/// minted, and its sign-in page opened, at the directory the build names, whatever directory (or
/// none) the account's own settings name; a stand-in endpoint that refuses `/common` answers there.
#[test]
fn riser_tokens_are_asked_for_at_the_builds_directory() {
    let tenant = "example.org";
    let settings = Settings::from_build(Some("https://riser.example.org"), Some("api://riser/access_as_user"), Some(tenant)).unwrap();
    for named in ["", "common", "other.example.org"] {
        let account = mailcraft_model::OAuth { client_id: "client".into(), tenant: named.into(), ..Default::default() };
        let at = settings.at_riser(&account);
        assert_eq!(at.tenant, tenant);
        let token = Endpoints::for_resource(&at, Resource::Graph).token;
        assert_eq!(token, format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"));
        assert!(Endpoints::for_resource(&at, Resource::Graph).authorize.contains(&format!("/{tenant}/oauth2/v2.0/authorize")));
    }
    let fake = FakeHttp::start(move |_, request| {
        if request.starts_with(&format!("POST /{tenant}/oauth2/v2.0/token ")) {
            json_answer("200 OK", r#"{"token_type":"Bearer","access_token":"riser-access","refresh_token":"rotated","expires_in":3600}"#)
        } else {
            json_answer(
                "400 Bad Request",
                r#"{"error":"invalid_request","error_description":"AADSTS50194: Application is not configured as a multi-tenant application.","error_codes":[50194]}"#,
            )
        }
    });
    let at = |oauth: &mailcraft_model::OAuth| Endpoints {
        token: fake.url(&format!("/{}/oauth2/v2.0/token", oauth.tenant)),
        ..Endpoints::for_resource(oauth, Resource::Graph)
    };
    let common = mailcraft_model::OAuth { client_id: "client".into(), tenant: "common".into(), ..Default::default() };
    let refused = mint_at(&at(&common), &settings.scope, &common, "refresh").unwrap_err();
    assert_eq!((code_of(&refused), token_failure(&refused)), ("AADSTS50194".to_string(), Failure::SignInOver));
    let own = settings.at_riser(&common);
    let tokens = mint_at(&at(&own), &settings.scope, &own, "refresh").unwrap();
    assert_eq!((tokens.access.as_str(), tokens.refresh.as_str()), ("riser-access", "rotated"));
    assert!(fake.request(1).contains("scope=api%3A%2F%2Friser%2Faccess_as_user%20offline_access"), "{}", fake.request(1));
}
