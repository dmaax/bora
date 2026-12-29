//! The launch lifecycle end to end, offline, with a shell script for Java
//! (it answers the Java check, waits for `launch` like NewLaunch, then does
//! what the instance's `mode` file says): several instances at once, kill,
//! crashes, CloseAfterLaunch, QuitAfterGameStop, EnsureAvailableMemory and
//! the profilers.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bora_engine::{Answer, Buttons, CancellationToken, EventSink, LaunchOptions, Player, Question};

const JAVA: &str = r#"#!/bin/sh
case "$*" in *JavaCheck.jar*) echo os.arch=amd64; echo java.version=21.0.5; echo java.vendor=Test; exit 0;; esac
while read l; do [ "$l" = launch ] && break; [ "$l" = abort ] && exit 1; done
[ "$l" = launch ] || exit 1
EXIT=0; SLEEP=0; SAY=
[ -f ../mode ] && . ../mode
[ -n "$SAY" ] && echo "$SAY"
sleep "$SLEEP"
exit "$EXIT"
"#;

struct World {
    dir: tempfile::TempDir,
    jars: PathBuf,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let java = dir.path().join("java");
        std::fs::write(&java, JAVA).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let jars = dir.path().join("jars");
        std::fs::create_dir_all(&jars).unwrap();
        for jar in ["NewLaunch.jar", "NewLaunchLegacy.jar", "JavaCheck.jar"] {
            std::fs::write(jars.join(jar), "").unwrap();
        }
        std::fs::write(
            dir.path().join("prismlauncher.cfg"),
            format!("[General]\nConfigVersion=1.3\nJavaPath={}\nAutomaticJavaSwitch=false\nAutomaticJavaDownload=false\nMaxMemAlloc=512\nMinMemAlloc=256\n", java.display()),
        )
        .unwrap();
        World { dir, jars }
    }

    fn data(&self) -> &Path {
        self.dir.path()
    }

    /// An instance whose game does what `mode` says (`EXIT`, `SLEEP`, `SAY`).
    fn instance(&self, id: &str, cfg: &str, mode: &str) {
        let root = self.data().join("instances").join(id);
        std::fs::create_dir_all(root.join("patches")).unwrap();
        std::fs::write(root.join("instance.cfg"), format!("[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname={id}\n{cfg}")).unwrap();
        std::fs::write(root.join("mmc-pack.json"), r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.0-test","important":true}]}"#).unwrap();
        std::fs::write(
            root.join("patches/net.minecraft.json"),
            r#"{"formatVersion":1,"uid":"net.minecraft","version":"1.0-test","name":"Minecraft","type":"release","mainClass":"net.minecraft.client.Main","minecraftArguments":"--username ${auth_player_name}"}"#,
        )
        .unwrap();
        std::fs::write(root.join("mode"), mode).unwrap();
    }

    fn cfg(&self, id: &str) -> String {
        std::fs::read_to_string(self.data().join("instances").join(id).join("instance.cfg")).unwrap()
    }

    fn options(&self, id: &str, kill: Option<CancellationToken>) -> LaunchOptions {
        LaunchOptions {
            dir: Some(self.data().to_owned()),
            instance: id.into(),
            player: Player::Offline("Tester".into()),
            net_offline: true,
            jars: Some(self.jars.clone()),
            join_server: None,
            join_world: None,
            kill,
        }
    }
}

/// Everything the launch reported, and the answers it gets.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<String>>,
    questions: Mutex<Vec<Question>>,
    answer: Mutex<Answer>,
}

impl Recorder {
    fn answering(yes: bool, checked: bool) -> Arc<Recorder> {
        let r = Recorder::default();
        *r.answer.lock().unwrap() = Answer { yes, checked };
        Arc::new(r)
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn has(&self, prefix: &str) -> bool {
        self.events().iter().any(|e| e.starts_with(prefix))
    }
}

impl EventSink for Recorder {
    fn launcher_line(&self, text: String) {
        self.events.lock().unwrap().push(format!("launcher: {text}"));
    }
    fn game_line(&self, _instance: &str, line: bora_api::LogLine) {
        self.events.lock().unwrap().push(format!("game {:?}: {}", line.level, line.text));
    }
    fn crashed(&self, instance: &str) {
        self.events.lock().unwrap().push(format!("crashed {instance}"));
    }
    fn ask(&self, question: Question) -> tokio::sync::oneshot::Receiver<Answer> {
        self.questions.lock().unwrap().push(question);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(*self.answer.lock().unwrap());
        rx
    }
    fn close_windows(&self, instance: &str) {
        self.events.lock().unwrap().push(format!("close {instance}"));
    }
    fn show_main_window(&self, instance: &str) {
        self.events.lock().unwrap().push(format!("show {instance}"));
    }
    fn quit(&self, instance: &str) {
        self.events.lock().unwrap().push(format!("quit {instance}"));
    }
}

async fn run(world: &World, id: &str, sink: &Arc<Recorder>, kill: Option<CancellationToken>) -> Result<i32, String> {
    let sink: Arc<dyn EventSink> = sink.clone();
    bora_engine::launch(world.options(id, kill), sink).await.map_err(|e| format!("{e:#}"))
}

#[tokio::test]
async fn two_instances_run_at_once_and_one_is_killed() {
    let world = World::new();
    world.instance("a", "", "SLEEP=2\n");
    world.instance("b", "", "SLEEP=30\n");
    let mut running = bora_engine::lifecycle::Running::default();
    let (kill_a, kill_b) = (running.start("a").unwrap(), running.start("b").unwrap());
    let (sa, sb) = (Recorder::answering(true, false), Recorder::answering(true, false));
    let started = Instant::now();
    let killer = {
        let kill_b = kill_b.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            kill_b.cancel();
        }
    };
    let (a, b, ()) = tokio::join!(run(&world, "a", &sa, Some(kill_a)), run(&world, "b", &sb, Some(kill_b)), killer);
    // b was killed while a still ran: both took less than a's 2 s plus slack.
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(a, Ok(0));
    assert_eq!(b, Err("Game crashed.".to_owned()));
    assert!(sb.has("launcher: killing the game") && sb.has("launcher: Process crashed.") && sb.has("crashed b"));
    assert!(!sa.has("crashed") && sa.has("launcher: Process exited with code 0."));
    running.finish("b");
    assert!(running.is_running("a") && running.count() == 1);
    // RecordGameTime: lastLaunchTime was set when `launch` was written.
    assert!(world.cfg("a").contains("lastLaunchTime="));
}

#[tokio::test]
async fn crash_and_close_after_launch() {
    let world = World::new();
    world.instance("c", "OverrideMiscellaneous=true\nCloseAfterLaunch=true\nQuitAfterGameStop=true\n", "SAY='[main/INFO]: Setting user: Tester'\nEXIT=1\n");
    let sink = Recorder::answering(true, false);
    assert_eq!(run(&world, "c", &sink, None).await, Err("Game crashed.".to_owned()));
    let events = sink.events();
    let at = |e: &str| events.iter().position(|x| x == e).unwrap_or_else(|| panic!("{e} in {events:?}"));
    // hidden on the "Setting user" line, shown again on exit; a crash does not quit
    assert!(at("close c") < at("launcher: Process exited with code 1.") && at("launcher: Process exited with code 1.") < at("show c"));
    assert!(sink.has("crashed c") && !sink.has("quit"));

    // QuitAfterGameStop after a good exit
    world.instance("c", "OverrideMiscellaneous=true\nQuitAfterGameStop=true\n", "");
    let sink = Recorder::answering(true, false);
    assert_eq!(run(&world, "c", &sink, None).await, Ok(0));
    assert!(sink.has("quit c") && !sink.has("close") && !sink.has("show") && !sink.has("crashed"));
}

#[tokio::test]
async fn low_memory_asks_before_the_launch() {
    let world = World::new();
    // More than any test machine has free.
    let cfg = "OverrideMemory=true\nMinMemAlloc=512\nMaxMemAlloc=104857600\n";
    world.instance("m", cfg, "");
    let no = Recorder::answering(false, false);
    assert_eq!(run(&world, "m", &no, None).await, Err("Not enough RAM available to launch this instance".to_owned()));
    let question = no.questions.lock().unwrap()[0].clone();
    assert_eq!((question.title.as_str(), question.buttons), ("Low free memory", Buttons::YesNo { default_yes: false }));
    assert!(question.text.contains("Maximum allocated: 104857600 MiB\nFree: "), "{}", question.text);
    assert!(no.has("game Fatal: Not enough RAM available to launch this instance") && no.has("crashed m"));
    assert!(!no.has("launcher: Minecraft process ID"));

    let yes = Recorder::answering(true, false);
    assert_eq!(run(&world, "m", &yes, None).await, Ok(0));
    assert!(yes.has("game Warning: Not enough RAM available to launch this instance"));

    // LowMemWarning off: no question, only the warning.
    world.instance("m", &format!("{cfg}LowMemWarning=false\n"), "");
    let quiet = Recorder::answering(false, false);
    assert_eq!(run(&world, "m", &quiet, None).await, Ok(0));
    assert!(quiet.questions.lock().unwrap().is_empty() && quiet.has("game Warning: Not enough RAM"));
}

#[tokio::test]
async fn profilers_hold_the_launch() {
    let world = World::new();
    world.instance("p", "Profiler=generic\n", "");
    let sink = Recorder::answering(true, true);
    assert_eq!(run(&world, "p", &sink, None).await, Ok(0));
    let question = sink.questions.lock().unwrap()[0].clone();
    assert_eq!((question.title.as_str(), question.buttons, question.checkbox.as_deref()), ("Waiting.", Buttons::Launch, Some("Disable profiler on next launch")));
    assert!(question.text.starts_with("The game launch is delayed until you press the button. This is the right time to setup the profiler, as the profiler server is running now.\n\nStarted process: "));
    // "Disable profiler on next launch"
    assert!(world.cfg("p").contains("Profiler=\n"), "{}", world.cfg("p"));

    // JProfiler without an install: the check fails, the game is aborted.
    world.instance("p", "Profiler=jprofiler\n", "");
    let sink = Recorder::answering(true, false);
    assert_eq!(run(&world, "p", &sink, None).await, Err("Profiler startup failed!".to_owned()));
    let question = sink.questions.lock().unwrap()[0].clone();
    assert_eq!((question.title.as_str(), question.text.as_str(), question.buttons), ("Error!", "Profiler check for JProfiler failed: Empty path", Buttons::Ok));
    assert!(sink.has("crashed p") && !sink.has("launcher: Process exited"));
}
