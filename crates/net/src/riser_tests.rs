// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Blackhawk build's release source and keys. Nothing here reaches GitHub.

use super::*;
use crate::fake::{FakeHttp, json_answer};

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
