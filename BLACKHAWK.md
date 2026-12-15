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
pwsh packaging/windows/package.ps1 -Arch x64 -Edition blackhawk -Features mailcraft/riser
```

`-Features` builds both programs with the feature (and `+crt-static`, as always); `-Edition
blackhawk` gives the MSI Blackhawk's names and codes (`packaging/windows/blackhawk.wxi`, below).
The workflow builds exactly this, with the settings above, after it has set the version
("Versions").

Tests: `cargo xtask ci` checks the upstream build. With the feature, run
`cargo clippy --workspace --all-targets --features mailcraft/riser -- -D warnings` and
`cargo nextest run --workspace --features mailcraft/riser` (the feature's own tests alone:
`cargo test -p mailcraft-net -p mailcraft-ui-egui --features mailcraft-net/riser,mailcraft-ui-egui/riser riser`).

## Installed beside MailCraft

The Blackhawk MSI is another product: it installs beside upstream's MailCraft, and neither's
installer, uninstaller or updates touch the other.

It installs **per user** (`Scope = "perUser"` in `blackhawk.wxi`): into the user's own folder and
registry, so neither the install nor the updates the program installs itself (`msiexec /i …
/passive`) ask for an administrator. Each Windows user who uses it installs it. Two Windows
settings would stop it: the Windows Installer policy "Prohibit User Installs", and an AppLocker
or WDAC rule against unsigned programs in user folders (the build is unsigned).

| | MailCraft | MailCraft for Blackhawk |
|---|---|---|
| Product name, Start menu entry | MailCraft | MailCraft for Blackhawk |
| MSI UpgradeCode, component GUIDs | upstream's | `blackhawk.wxi`'s |
| Installs for | every user of the computer (administrator prompt) | the user installing it (no prompt) |
| Install folder | `Program Files\MailCraft\mailcraft.exe` | `%LOCALAPPDATA%\Programs\MailCraft for Blackhawk\mailcraft-blackhawk.exe` |
| App Paths entry (how the program knows it came from the MSI and may update itself) | `mailcraft.exe`, in HKLM | `mailcraft-blackhawk.exe`, in HKCU |
| Toast AppUserModelID | `MailCraft.MailCraft` | `Blackhawk.MailCraft` |
| Update policy (`DisableAutomaticUpdates`) | `HKLM\Software\Policies\MailCraft`, also set by `DISABLEAUTOMATICUPDATES=1` at install | `HKLM\Software\Policies\MailCraft for Blackhawk`, by Group Policy only |
| Default-apps registration, ProgIds | `MailCraft`, `MailCraft.*`, in HKLM | `MailCraft for Blackhawk`, `MailCraftBlackhawk.*`, in HKCU |
| Settings, mailbox, logs; attachment cache | `%APPDATA%\MailCraft`; a `MailCraft` cache folder | `%APPDATA%\MailCraft for Blackhawk`; a `MailCraft for Blackhawk` cache folder |
| Credential store entries | `MailCraft` | `MailCraft for Blackhawk` |
| Updates from | UCSLabs/mailcraft, upstream's keys | this repository, Blackhawk's keys |

The program reads the App Paths name and hive, the AppUserModelID and the policy key under the
`riser` feature; `blackhawk.wxi` and those constants must change together.

What is still shared: the `.mailcraft` file type's default. Blackhawk's is the user's
(`HKCU\Software\Classes\.mailcraft`), which Windows prefers to MailCraft's machine-wide one, so
for a user with both installed a mailbox file opens in MailCraft for Blackhawk until it is
uninstalled. The window title, tray tooltip and About box say "MailCraft". The MSI's Publisher
stays "MailCraft contributors".

## Versions

Blackhawk's build of upstream `X.Y.Z` is version **`X.Y.(1000 + 100·Z + N)`**, tagged `vX.Y.P`,
where N = 1 for the first build and goes up by one for each Blackhawk-only rebuild of the same
upstream version: upstream `0.17.0` gives `0.17.1001`, `0.17.1002`, …; upstream `0.17.2` gives
`0.17.1201`.

- The updater reads only `vMAJOR.MINOR.PATCH` as a release; anything after a `-` is a
  pre-release it passes over, and `+build` isn't a version. So the build number has to live in
  the three numbers.
- It orders as it should: after the upstream version it is built on, after every earlier
  Blackhawk build, and before the build of any later upstream version (up to Z = 9 the digits
  read as `1`, Z, then N in two places).
- No upstream tag has a patch number that high, so Blackhawk's tags never meet upstream's.
- MSI versions allow at most 255.255.65535, so Z can go to 644 and N to 99.

The version is set by a commit that only the release tag carries (`cargo xtask version set`, and
`repository` in `[workspace.package]` set to this repository): the program reports it, the MSI
and its file name carry it, and the updater compares it. That commit also points the help pages,
problem reports and What's New at this repository. The `blackhawk` branch keeps upstream's
version, so it rebases without conflicts. `cargo xtask ci` isn't run on the release commit: the
Android version-code test refuses a patch number over 99, and the commit changes nothing else.

## Releases

`.github/workflows/blackhawk.yml` runs every day at 09:17 UTC and by hand (Actions › Blackhawk ›
Run workflow; tick **force** for a Blackhawk-only rebuild of the same upstream version).

1. **guard** disables every other workflow: upstream's come with each rebase, and a release tag
   would start upstream's release workflow.
2. **plan** finds upstream's newest `vX.Y.Z` tag and the stack's base, the newest upstream tag the
   branch is built on (nothing records it: the branch is that tag plus the stack). If that tag
   has a Blackhawk release and **force** isn't ticked, it stops. Otherwise it replays the stack
   (every commit from the base to `blackhawk`, which must contain no merge) onto the new tag and
   makes the release commit.
3. **ci** runs `cargo xtask ci` on the replayed stack, then clippy and the whole test suite with
   the riser feature. `cargo xtask ci` runs with `blackhawk.yml` set aside, and zizmor checks it
   instead: upstream's workflow rules are its own release process, and newer ones (on upstream's
   `main` after v0.17.0) require a release started by hand on `main` by an allow-listed
   maintainer, which a scheduled release can't be. **windows** builds the MSI from the release
   commit, checks that the program carries Blackhawk's settings and none of upstream's, and
   installs, checks and uninstalls it.
4. **publish** (environment `blackhawk-release`) makes `SHA256SUMS.txt`, signs it with
   `packaging/sign-sums.sh` and the `MAILCRAFT_RELEASE_KEY` secret, checks that the signature
   verifies by one of `MAILCRAFT_RELEASE_KEYS`, pushes the tag and the replayed `blackhawk` in one
   atomic push (refused if `blackhawk` moved since **plan**), and makes the release "MailCraft for
   Blackhawk X.Y.P" with the MSI, the sums and the signature. The MSI is not Authenticode-signed.
5. **report** opens, or comments on, the one open issue labelled `sync-failed` when anything
   failed, and closes it after a release.

The translations are generated, so the replay leaves each commit's changes to
`crates/i18n/po` out, even where they conflict, and adds one commit at the top ("Carry the
Blackhawk build's texts into the vX.Y.Z catalogue"): upstream's catalogue, the entries the stack
had added, regenerated with `cargo xtask i18n`. Upstream's `.github/dependabot.yml` goes the
same way: left out of every commit, then removed by a commit of its own at the top, because this
build takes its dependencies from upstream's releases and Dependabot's weekly pull requests
against `blackhawk` aren't wanted. Any other conflict stops the run.

The push uses a deploy key (`BLACKHAWK_DEPLOY_KEY`): GitHub refuses pushes made with the
workflow's own token when they change workflow files, and every upstream release changes some.

### When the sync fails

The issue names the failing job and step, links the run, and for a conflict lists the stack
commit, the files and upstream's commits that changed them. Nothing was released, the branch
wasn't pushed, and everyone stays on the last release. Fix it on a branch made from the new tag:

```sh
git fetch https://github.com/UCSLabs/mailcraft tag vNEW
git rebase --onto vNEW vOLD blackhawk   # resolve, keep each commit to its concern
cargo xtask i18n && cargo xtask ci      # and the riser clippy and tests above
git push --force-with-lease origin blackhawk
```

then run the workflow by hand. A failure after the push (making the release) is safe to run
again: the release commit is made the same way from the same branch, so it pushes the same tag.

## Patch boundaries

New files (no upstream conflicts):

- `crates/net/src/riser.rs` and `riser_tests.rs`: the RISER client, the build settings and
  Blackhawk's release source and keys. The tests run it against a RISER stand-in on loopback.
- `crates/ui-egui/src/riser.rs` and `riser_tests.rs`: the window, its per-email state machine and
  the rules for when Track is disabled.
- `apps/mailcraft/src/riser.rs`: the host side, which runs each call on a thread of its own.
- `BLACKHAWK.md`.

Small hunks in upstream files, each behind `#[cfg(feature = "riser")]` unless said:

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
  drafts marked `#, fuzzy`. The sync carries them in one commit of their own ("Releases").
- `crates/control-key` (a `riser` feature), `apps/mailcraft/src/secrets.rs`, `opened_files.rs`
  and `wipe.rs`: the folders and the credential store entries of their own.
- `apps/mailcraft/src/install.rs`, `alerts.rs` and `updater.rs`: the App Paths entry, the
  AppUserModelID and the update policy key of the Blackhawk MSI.
- `packaging/windows/mailcraft.wxs`: every name and code is a WiX variable, MailCraft's by
  default; `package.ps1 -Edition blackhawk` reads Blackhawk's from `blackhawk.wxi` (new).
  `package.ps1` also takes `-Features`. The scope is one too (`Scope`, MailCraft's
  `perMachine` by default): a per-user package writes its registry values in HKCU instead of
  HKLM and installs under `%LOCALAPPDATA%\Programs`, without the machine's update policy. Not
  feature-gated: without the parameters, the MSI's tables are upstream's, bar the ProductCode
  each build draws.
- `.github/workflows/blackhawk.yml` and `.github/blackhawk/sync.sh` (new): the sync.
- `xtask/src/workflows.rs`: leaves `blackhawk.yml` out of `cargo xtask workflows`. Not
  feature-gated. Those checks hold upstream's release process (started by hand on `main`, its
  `release` environment and gate); the Blackhawk workflow releases on a schedule from
  `blackhawk`, guarded by the `blackhawk-release` environment ("Releases").
- `Cargo.lock` and `fuzz/Cargo.lock`: `ecdsa` 0.17.0 → 0.17.1 (RUSTSEC-2026-0675), ahead of
  upstream's release. The change is exactly upstream's (UCSLabs/mailcraft#2884), so the sync's
  rebase drops the commit once an upstream tag carries it; if it conflicts instead, drop it.

The RISER window is not a `Dialog`. Every dialog is a modal layer, and this window has to let you
go on selecting email.
