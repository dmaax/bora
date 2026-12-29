//! Uploading a log: port of `GuiUtil::uploadPaste` over `bora_engine::paste` —
//! the confirmation, the offer to cut long logs for mclo.gs, the upload, and
//! the link placed in the clipboard.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use bora_engine::paste;
use slint::ComponentHandle;

use crate::{MainWindow, PasteState};

/// What became of an upload.
pub enum Outcome {
    Uploaded(String),
    Failed(String),
    Canceled,
}

type Done = Box<dyn FnOnce(&MainWindow, Outcome)>;

struct Pending {
    data: PathBuf,
    text: String,
    service: paste::Service,
    done: Done,
}

#[derive(Default)]
struct State {
    pending: Option<Pending>,
    /// The X11 clipboard only serves its text while this lives.
    clipboard: Option<copypasta::ClipboardContext>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

const CONFIRM: i32 = 0;
const TRUNCATE: i32 = 1;
const BUSY: i32 = 2;
const FINISHED: i32 = 3;

fn finish(ui: &MainWindow, outcome: Outcome) {
    let g = ui.global::<PasteState>();
    match &outcome {
        Outcome::Canceled => g.set_shown(false),
        Outcome::Failed(e) => {
            g.set_title("Failed to upload logs!".into());
            g.set_message(e.as_str().into());
            g.set_link("".into());
            g.set_stage(FINISHED);
        }
        Outcome::Uploaded(link) => {
            use copypasta::ClipboardProvider;
            let copied = STATE.with_borrow_mut(|s| {
                if s.clipboard.is_none() {
                    s.clipboard = copypasta::ClipboardContext::new().ok();
                }
                s.clipboard.as_mut().is_some_and(|c| c.set_contents(link.clone()).is_ok())
            });
            g.set_title("Upload finished".into());
            g.set_message(if copied { "The link to the uploaded log has been placed in your clipboard." } else { "The log was uploaded; it could not be copied to the clipboard." }.into());
            g.set_link(link.as_str().into());
            g.set_stage(FINISHED);
        }
    }
    if let Some(p) = STATE.with_borrow_mut(|s| s.pending.take()) {
        (p.done)(ui, outcome);
    }
}

/// Asks to upload `text` (named `name` in the question), then uploads it;
/// `done` learns the outcome.
pub fn upload(ui: &MainWindow, data: &Path, name: &str, text: String, done: impl FnOnce(&MainWindow, Outcome) + 'static) {
    let g = ui.global::<PasteState>();
    if STATE.with_borrow(|s| s.pending.is_some()) {
        return;
    }
    let service = paste::service(Some(data)).and_then(|s| Ok((s.host()?, s)));
    let (host, service) = match service {
        Ok(found) => found,
        Err(e) => return done(ui, Outcome::Failed(format!("{e:#}"))),
    };
    STATE.with_borrow_mut(|s| s.pending = Some(Pending { data: data.to_owned(), text, service, done: Box::new(done) }));
    g.set_title("Confirm Upload".into());
    g.set_message(format!("You are about to upload \"{name}\" to {host}.\nYou should double-check for personal information.\n\nAre you sure?").into());
    g.set_link("".into());
    g.set_stage(CONFIRM);
    g.set_shown(true);
}

fn start(ui: &MainWindow, truncate: bool) {
    let g = ui.global::<PasteState>();
    let Some((data, text)) = STATE.with_borrow(|s| s.pending.as_ref().map(|p| (p.data.clone(), p.text.clone()))) else { return };
    g.set_title("Uploading".into());
    g.set_message("Uploading the log…".into());
    g.set_stage(BUSY);
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || tx.send(crate::accounts::block_on(paste::upload(Some(&data), &text, truncate))));
    let weak = ui.as_weak();
    let _ = slint::spawn_local(async move {
        let (result, Some(ui)) = (rx.await, weak.upgrade()) else { return };
        match result.unwrap_or_else(|_| Err(anyhow::anyhow!("stopped unexpectedly"))) {
            Ok(link) => finish(&ui, Outcome::Uploaded(link)),
            Err(e) => finish(&ui, Outcome::Failed(format!("{e:#}"))),
        }
    });
}

pub fn setup(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.global::<PasteState>().on_answer(move |answer| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<PasteState>();
        match (g.get_stage(), answer) {
            (CONFIRM, 0) => {
                let lines = STATE.with_borrow(|s| s.pending.as_ref().filter(|p| p.service.may_truncate(&p.text)).map(|p| p.text.matches('\n').count()));
                let Some(lines) = lines else { return start(&ui, false) };
                g.set_title("Confirm Truncation".into());
                g.set_message(
                    format!(
                        "The log has {lines} lines, exceeding mclo.gs' limit of {max}.\nThe launcher can keep the first 10000 and last 14900 lines, trimming the middle.\n\n\
                         If you choose 'No', mclo.gs will only keep the first {max} lines, cutting off potentially useful info like crashes at the end.\n\n\
                         Proceed with truncation?",
                        max = paste::MAX_MCLOGS_LINES
                    )
                    .into(),
                );
                g.set_stage(TRUNCATE);
            }
            (TRUNCATE, 0 | 1) => start(&ui, answer == 0),
            (CONFIRM | TRUNCATE, _) => finish(&ui, Outcome::Canceled),
            (FINISHED, _) => g.set_shown(false),
            _ => {}
        }
    });
}
