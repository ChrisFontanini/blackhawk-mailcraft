# The Blackhawk build of MailCraft

This branch is an upstream MailCraft release tag with a small patch stack on top. The stack adds
**Track in RISER** and makes the build update itself from Blackhawk's releases only. Everything
in it sits behind one cargo feature, `riser`, which is off by default. A build without the feature
behaves exactly like upstream.

## What the feature does

- **Track in RISER.** You file the email you are reading on a RISER record, the way the Outlook
  add-in does. The command is on Home › RISER › Track in RISER, in the message list's right-click
  menu and in command search; all three run `ui.riserTrack`. Agents may never run it
  (`agent::NEVER`).
  - The window is not modal and follows the selection. It first asks RISER whether the email is
    tracked. A tracked email shows its record, as a link that opens RISER in the browser, and
    Untrack, which takes two clicks. An untracked email shows a picker: a Table (remembered per
    account), a record search (sent 250 ms after you stop typing, 10 results a page) and Track.
  - MailCraft sends only the email's Internet Message-ID and the chosen record. RISER finds the
    email in your own mailbox, and it sets and clears the "Tracked to RISER" category itself.
  - Track is disabled, with the reason shown, for shared mailboxes, online archives, personal
    Microsoft accounts and accounts that don't sign in with Microsoft. It is also disabled for
    drafts, for email without a Message-ID, when you work offline, and when RISER's signed-in
    email isn't the mailbox's address.
- **Sign-in to RISER.** MailCraft trades the account's existing Microsoft refresh token for a
  token with RISER's scope, without asking you. The RISER token stays in memory only. If Microsoft
  hands back a new refresh token, it replaces the account's own in the place that already holds
  it (memory, and the credential store when you chose to remember sign-ins); nothing new is
  stored. If the sign-in doesn't cover RISER, the window offers **Sign in to RISER**, which opens
  Microsoft's page. The refresh token from that page is kept for the session only.
- **Updates.** The build asks only `github.com/ChrisFontanini/blackhawk-mailcraft` for new
  releases. It accepts a download only when Blackhawk's release keys signed it. Upstream's keys
  are never accepted, even when the build is handed them.

## Build settings

The workflow sets these as environment variables at compile time. None of them is committed;
`.cargo/config.toml` stays upstream's.

| Variable | Value |
|---|---|
| `MAILCRAFT_RISER_URL` | RISER's address, `https://…`. The API is under `/v1` and record pages under `/e/<table>/<id>`. |
| `MAILCRAFT_RISER_SCOPE` | `api://<RISER_Backend application id>/access_as_user` |
| `MAILCRAFT_RISER_TENANT` | The directory RISER_Backend is registered in: its tenant GUID or a verified domain (`common`, `organizations` and `consumers` are refused). RISER's API is single-tenant, so RISER tokens are always asked for at `https://login.microsoftonline.com/<tenant>/oauth2/v2.0/…`, for the silent token and the Sign in to RISER page alike, whatever directory the account names. |
| `MAILCRAFT_RELEASE_KEYS` | Blackhawk's ed25519 public keys in base64, comma-separated: the key in use, then the spare (`cargo xtask release-key new`). Only the first two are read. |
| `MAILCRAFT_MS_CLIENT_ID` | The "MailCraft (Blackhawk)" Entra registration. |
| `MAILCRAFT_REPORT_URL` | `none`, so no problem report goes to the upstream relay and Help › Report a Problem offers Open on GitHub only. Use `none` rather than an empty value: a Windows runner may drop an empty variable, and then `.cargo/config.toml` would put upstream's relay back. |
| `MAILCRAFT_GOOGLE_CLIENT_ID`, `MAILCRAFT_GOOGLE_CLIENT_SECRET` | Empty. |

- If `MAILCRAFT_RISER_URL`, `MAILCRAFT_RISER_SCOPE` or `MAILCRAFT_RISER_TENANT` is missing or invalid, the build offers no
  Track in RISER. It doesn't fail.
- If `MAILCRAFT_RELEASE_KEYS` is missing, the build downloads no update at all.

## Building

```sh
cargo build --release --locked -p mailcraft -p mailcraft-cli --features mailcraft/riser --target x86_64-pc-windows-msvc
pwsh packaging/windows/package.ps1 -Arch x64 -SkipBuild
```

`package.ps1` builds without features, so build first with the feature and the same
`+crt-static` flag (`CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C target-feature=+crt-static`),
then package with `-SkipBuild`.

Tests: `cargo xtask ci` checks the upstream build. For the feature's own tests, run
`cargo test -p mailcraft-net -p mailcraft-ui-egui --features mailcraft-net/riser,mailcraft-ui-egui/riser riser`,
and `cargo clippy --workspace --all-targets --features mailcraft/riser -- -D warnings`.

## Patch boundaries

New files (no upstream conflicts):

- `crates/net/src/riser.rs` and `riser_tests.rs`: the RISER client, the build settings and
  Blackhawk's release source and keys. The tests run it against a RISER stand-in on loopback.
- `crates/ui-egui/src/riser.rs` and `riser_tests.rs`: the window, its per-email state machine and
  the rules for when Track is disabled.
- `apps/mailcraft/src/riser.rs`: the host side, which runs each call on a thread of its own.
- `BLACKHAWK.md`.

Small hunks in upstream files, each behind `#[cfg(feature = "riser")]`:

- `Cargo.toml` of `net`, `ui-egui` and `apps/mailcraft`: the `riser` feature. `ui-egui` gets an
  optional dependency on `mailcraft-net`, for the client's types. No new crate enters the lock
  file.
- `crates/net/src/lib.rs`: `pub mod riser`.
- `crates/net/src/update.rs`: `RELEASE_KEYS` and the repositories `latest` asks.
- `crates/ui-egui/src/updates.rs`: the repository whose release pages are linked.
- `crates/ui-egui/src/lib.rs`: the module, the `UI_COMMANDS` entry, the command dispatch, the
  `Services::riser` hook, the window's state on `MailApp` and its draw call.
- `crates/ui-egui/src/ribbon.rs` (`describe_tab`) and `crates/ui-egui/src/mail_view.rs`
  (`clicks`): the Home button and the menu entry.
- `apps/mailcraft/src/main.rs`: the module and filling `Services::riser`.
- `crates/engine/src/agent.rs`: `ui.riserTrack` in `NEVER`. This hunk isn't feature-gated: the
  engine has no feature, and listing an id that doesn't exist changes nothing.
- `crates/i18n/po/*`: the window's text, regenerated with `cargo xtask i18n`. The translations are
  drafts marked `#, fuzzy`.

The RISER window is not a `Dialog`. Every dialog is a modal layer, and this window has to let you
go on selecting email.
