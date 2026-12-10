// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Track in RISER, the host's side (the Blackhawk build, `riser` feature): each call of the
//! window's on a thread of its own (`mailcraft_net::riser`), which wakes the window when it is
//! done. A sign-in on Microsoft's page, when the window asks for one, opens in the system's
//! browser as every sign-in does. Nothing here is stored or logged.

use std::sync::mpsc::Receiver;

use mailcraft_net::riser::{Outcome, Settings};
use mailcraft_ui_egui::riser::{Host, RiserJob};

/// The host's side of Track in RISER, in a build that names a RISER; `None` otherwise, and the
/// window then offers no Track in RISER.
pub(crate) fn host(ctx: &egui::Context) -> Option<Host> {
    let settings = mailcraft_net::riser::settings()?;
    let base = settings.base.clone();
    let ctx = ctx.clone();
    let run = move |job: RiserJob| -> Receiver<Outcome> {
        let (settings, wake) = (settings.clone(), ctx.clone());
        crate::background(&ctx, "riser", move || run(&settings, job, &wake))
    };
    Some(Host { base, run: Box::new(run) })
}

/// One job: signed in on Microsoft's page first when it asks for that.
fn run(settings: &Settings, job: RiserJob, wake: &egui::Context) -> Outcome {
    if job.interactive {
        let open = |url: &str| {
            let _ = crate::open_in_browser(url);
            wake.request_repaint();
        };
        return mailcraft_net::riser::run_signing_in(settings, &job.oauth, &job.login_hint, &open, &job.cancel, &job.call);
    }
    mailcraft_net::riser::run(settings, &job.oauth, &job.refresh, job.held, &job.call)
}
