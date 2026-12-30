//! The launch lifecycle in the window: the running instances
//! (`Application::launch`/`kill`, `LaunchController::abort`'s "Kill
//! Minecraft?"), the launch's message boxes, the status bar
//! (`MainWindow::instanceChanged`, `updateStatusCenter`), the profilers of the
//! launch menu (`MinecraftInstance::populateLaunchMenu`), and the main window
//! hidden and shown again (`CloseAfterLaunch`), or the launcher quitting
//! (`QuitAfterGameStop`, `Application::controllerFinished`'s `shouldExitNow`).
//! Over `bora_engine::lifecycle`.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bora_engine::lifecycle::{Live, Running};
use bora_engine::{Answer, Buttons, CancellationToken, Question};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::downloads::Selected;
use crate::{LifecycleState, MainWindow, ProfilerItem, QuestionButtons};

/// Where an answer goes.
enum Reply {
    /// Back to the launch that asked.
    Launch(tokio::sync::oneshot::Sender<Answer>),
    /// A question of the window itself.
    Local(Box<dyn FnOnce(Answer)>),
}

pub struct Lifecycle {
    pub running: Running,
    /// `BaseInstance::hasCrashed`, in memory like Prism's.
    crashed: HashSet<String>,
    /// The main window was hidden by `CloseAfterLaunch`.
    hidden: bool,
    questions: VecDeque<(Question, Reply)>,
    current: Option<Reply>,
    data: PathBuf,
    /// The profilers shown in the launch menu, by key.
    menu: Vec<&'static str>,
}

pub type Shared = Rc<RefCell<Lifecycle>>;

pub fn setup(ui: &MainWindow, data: &Path, selected: Rc<dyn Fn() -> Option<Selected>>) -> Shared {
    let state: Shared = Rc::new(RefCell::new(Lifecycle {
        running: Running::default(),
        crashed: HashSet::new(),
        hidden: false,
        questions: VecDeque::new(),
        current: None,
        data: data.to_owned(),
        menu: Vec::new(),
    }));
    let lc = ui.global::<LifecycleState>();

    let (weak, shared) = (ui.as_weak(), state.clone());
    lc.on_answer(move |yes| {
        let Some(ui) = weak.upgrade() else { return };
        let lc = ui.global::<LifecycleState>();
        let answer = Answer { yes, checked: lc.get_question_checked() };
        let reply = shared.borrow_mut().current.take();
        lc.set_question_shown(false);
        match reply {
            Some(Reply::Launch(tx)) => {
                let _ = tx.send(answer);
            }
            Some(Reply::Local(f)) => f(answer),
            None => {}
        }
        next_question(&ui, &shared);
    });

    let (weak, shared, picked) = (ui.as_weak(), state.clone(), selected.clone());
    lc.on_open_launch_menu(move || {
        let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) else { return };
        let dir = shared.borrow().data.clone();
        match bora_engine::lifecycle::profiler_menu(Some(&dir), &instance.id) {
            Ok(menu) => {
                let items: Vec<ProfilerItem> = menu.iter().map(|c| ProfilerItem { name: c.name.into(), enabled: c.enabled, checked: c.checked }).collect();
                ui.global::<LifecycleState>().set_profilers(ModelRc::new(VecModel::from(items)));
                shared.borrow_mut().menu = menu.iter().map(|c| c.key).collect();
            }
            Err(e) => ui.set_status_text(format!("{e:#}").into()),
        }
    });

    let (weak, shared, picked) = (ui.as_weak(), state.clone(), selected.clone());
    lc.on_pick_profiler(move |i| {
        let (Some(ui), Some(instance)) = (weak.upgrade(), picked()) else { return };
        let (dir, key) = {
            let s = shared.borrow();
            (s.data.clone(), s.menu.get(i as usize).copied())
        };
        let Some(key) = key else { return };
        if let Err(e) = bora_engine::lifecycle::set_profiler(Some(&dir), &instance.id, key) {
            ui.set_status_text(format!("{e:#}").into());
        }
        // MainWindow refreshes on profilerChanged.
        ui.global::<LifecycleState>().invoke_open_launch_menu();
    });

    // MainWindow::closeEvent: the window closes; the launcher quits once no
    // instance runs any more (Application::shouldExitNow).
    let (shared, weak) = (state.clone(), ui.as_weak());
    ui.window().on_close_requested(move || {
        if weak.upgrade().is_some_and(|ui| crate::setup_wizard::reject_if_shown(&ui)) {
            return slint::CloseRequestResponse::KeepWindowShown;
        }
        let mut s = shared.borrow_mut();
        if s.running.count() == 0 {
            let _ = slint::quit_event_loop();
        } else {
            s.hidden = true;
        }
        slint::CloseRequestResponse::HideWindow
    });
    state
}

/// Queues a message box; one is shown at a time.
fn ask(ui: &MainWindow, state: &Shared, question: Question, reply: Reply) {
    state.borrow_mut().questions.push_back((question, reply));
    if state.borrow().current.is_none() {
        next_question(ui, state);
    }
}

fn next_question(ui: &MainWindow, state: &Shared) {
    let Some((q, reply)) = state.borrow_mut().questions.pop_front() else { return };
    let lc = ui.global::<LifecycleState>();
    lc.set_question_title(q.title.into());
    lc.set_question_text(q.text.into());
    let (buttons, default_yes) = match q.buttons {
        Buttons::YesNo { default_yes } => (QuestionButtons::YesNo, default_yes),
        Buttons::Launch => (QuestionButtons::Launch, true),
        Buttons::Ok => (QuestionButtons::Ok, true),
    };
    lc.set_question_buttons(buttons);
    lc.set_question_default_yes(default_yes);
    lc.set_question_checkbox(q.checkbox.unwrap_or_default().into());
    lc.set_question_checked(false);
    lc.set_question_shown(true);
    // A hidden window cannot be answered.
    if state.borrow().hidden {
        let _ = ui.show();
        state.borrow_mut().hidden = false;
    }
    state.borrow_mut().current = Some(reply);
}

/// A message box of the window itself; `then` gets the answer.
pub fn message(ui: &MainWindow, state: &Shared, title: &str, text: &str, buttons: Buttons, then: impl FnOnce(Answer) + 'static) {
    let question = Question { instance: String::new(), title: title.into(), text: text.into(), buttons, checkbox: None };
    ask(ui, state, question, Reply::Local(Box::new(then)));
}

/// A question of a launch (`EventSink::ask`).
pub fn ask_for_launch(ui: &MainWindow, state: &Shared, question: Question, reply: tokio::sync::oneshot::Sender<Answer>) {
    ask(ui, state, question, Reply::Launch(reply));
}

/// `Application::launch`: the kill switch of a new launch task, `None` when
/// the instance is already running. The crashed mark is cleared
/// (`LaunchTask::executeTask`).
pub fn launched(state: &Shared, id: &str) -> Option<CancellationToken> {
    let mut s = state.borrow_mut();
    let token = s.running.start(id)?;
    s.crashed.remove(id);
    Some(token)
}

/// `LaunchTask::emitFailed`
pub fn crashed(state: &Shared, id: &str) {
    state.borrow_mut().crashed.insert(id.to_owned());
}

pub fn has_crashed(state: &Shared, id: &str) -> bool {
    state.borrow().crashed.contains(id)
}

/// `Application::controllerFinished`: the instance stops running; with the
/// main window closed (or hidden by CloseAfterLaunch and not shown again) and
/// nothing running any more, the launcher exits.
pub fn finished(state: &Shared, id: &str) {
    let mut s = state.borrow_mut();
    s.running.finish(id);
    if s.hidden && s.running.count() == 0 {
        let _ = slint::quit_event_loop();
    }
}

/// `MainWindow::on_actionKillInstance_triggered` → `Application::kill` →
/// `LaunchController::abort`: "Kill Minecraft?", Yes by default.
pub fn kill(ui: &MainWindow, state: &Shared, id: &str) {
    if !state.borrow().running.is_running(id) {
        bora_engine::applog::warning(&format!("Attempted to kill instance {id} , which isn't running."));
        return;
    }
    let question = Question {
        instance: id.to_owned(),
        title: "Kill Minecraft?".into(),
        text: "This can cause the instance to get corrupted and should only be used if Minecraft is frozen for some reason".into(),
        buttons: Buttons::YesNo { default_yes: true },
        checkbox: None,
    };
    let (weak, shared, id) = (ui.as_weak(), state.clone(), id.to_owned());
    let reply = move |answer: Answer| {
        if answer.yes && shared.borrow().running.kill(&id)
            && let Some(ui) = weak.upgrade()
        {
            ui.set_status_text("Killing the game…".into());
        }
    };
    ask(ui, state, question, Reply::Local(Box::new(reply)));
}

/// `APPLICATION->closeAllWindows()` (CloseAfterLaunch).
pub fn close_windows(ui: &MainWindow, state: &Shared) {
    // A message box waiting for an answer keeps the window.
    if state.borrow().current.is_some() {
        return;
    }
    let _ = ui.hide();
    state.borrow_mut().hidden = true;
}

/// `APPLICATION->showMainWindow()` (CloseAfterLaunch, the game exited).
pub fn show_window(ui: &MainWindow, state: &Shared) {
    let _ = ui.show();
    state.borrow_mut().hidden = false;
}

/// `QuitAfterGameStop`: `APPLICATION->quit()`.
pub fn quit() {
    bora_engine::applog::info("Quitting: QuitAfterGameStop");
    let _ = slint::quit_event_loop();
}

/// `MainWindow::instanceChanged`/`refreshCurrentInstance`: the status bar,
/// and Launch/Kill follow the selected instance (`canLaunch`, `isRunning`).
pub fn refresh(ui: &MainWindow, state: &Shared, selected: Option<&str>) {
    let s = state.borrow();
    let running_for = |id: &str| s.running.get(id).map(|r| r.started.elapsed().as_secs() as i64);
    let live = selected.map(|id| Live { running_for: running_for(id), crashed: s.crashed.contains(id) }).unwrap_or_default();
    ui.set_status_instance(bora_engine::lifecycle::status_description(Some(&s.data), selected, live).into());
    let center = bora_engine::lifecycle::status_center(Some(&s.data), &running_for).ok().flatten();
    ui.set_status_center(center.unwrap_or_default().into());
    ui.set_busy(selected.is_some_and(|id| s.running.is_running(id)));
}
