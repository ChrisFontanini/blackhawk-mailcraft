// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Blackhawk build of MailCraft (the `riser` feature): where its updates come from, and
//! the keys its releases are signed with. Nothing here is fetched or stored.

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

#[cfg(test)]
#[path = "riser_tests.rs"]
mod tests;
