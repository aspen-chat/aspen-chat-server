//! Reading the app's accessibility tree as a screen reader on Linux does: through AT-SPI, from
//! AccessKit's Unix adapter, the one GPUI's Linux windows hand their tree to. The headless window
//! hands its tree to an adapter made here (`Window::attach_a11y_adapter`, a change of Aspen's
//! GPUI fork), and `atspi_audit.py` reads it back over the AT-SPI bus and audits it.
//!
//! Everything runs inside a D-Bus session of its own, which [`own_session`] starts by running the
//! example again under `dbus-run-session`, so neither the adapter nor the auditor ever reaches the
//! desktop's own session bus or its accessibility bus.

use gpui_kit::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The session bus's configuration: a session bus's, with no directory of services to start on
/// request.
const SESSION_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <keep_umask/>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// Set in the environment of the run inside the session of its own.
const OWN_SESSION: &str = "ASPEN_A11Y_BUS";

/// Runs this example again inside a D-Bus session of its own and exits with its status, unless
/// this is that run. The run inside has no display, its own runtime directory (where the AT-SPI
/// bus puts its socket), and no AT-SPI bus address from outside, so it reaches nothing of the
/// desktop's. Its bus starts no service on request ([`SESSION_CONFIG`]), so what the app asks of
/// the desktop's services (its portal) finds the auditor's stand-in or nothing.
pub fn own_session() {
    if std::env::var_os(OWN_SESSION).is_some() {
        return;
    }
    let runtime = std::env::temp_dir().join(format!("aspen-a11y-{}", std::process::id()));
    std::fs::create_dir_all(&runtime).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let config = runtime.join("session.conf");
    std::fs::write(&config, SESSION_CONFIG).unwrap();
    let status = Command::new("dbus-run-session")
        .arg(format!("--config-file={}", config.display()))
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(std::env::args_os().skip(1))
        .env(OWN_SESSION, "1")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("AT_SPI_BUS_ADDRESS")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .status()
        .expect("running dbus-run-session");
    let _ = std::fs::remove_dir_all(&runtime);
    std::process::exit(status.code().unwrap_or(1));
}

/// The auditor: `atspi_audit.py`, reading this process's tree over the session's AT-SPI bus.
pub struct Auditor {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// Every violation found so far, each line naming its screen.
    pub violations: Vec<String>,
}

/// A control the keyboard is to reach.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stop {
    /// Its own for as long as it is in the tree, where names repeat.
    pub path: String,
    pub role: String,
    pub name: String,
}

impl Stop {
    fn of(node: &Value) -> Stop {
        let text = |field: &str| node[field].as_str().unwrap_or_default().to_owned();
        Stop {
            path: text("path"),
            role: text("role"),
            name: text("name"),
        }
    }
}

impl Auditor {
    /// Starts the auditor, which starts the session's AT-SPI bus and turns accessibility on.
    pub fn start() -> Auditor {
        assert!(
            std::env::var_os(OWN_SESSION).is_some(),
            "the auditor runs only inside the session `own_session` starts"
        );
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/support/atspi_audit.py");
        let mut child = Command::new("python3")
            .arg("-I")
            .arg(script)
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("starting the AT-SPI auditor");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut auditor = Auditor {
            child,
            input,
            output,
            violations: Vec::new(),
        };
        let ready = auditor.answer();
        assert_eq!(ready["ready"], json!(true), "the auditor is ready: {ready}");
        auditor
    }

    fn answer(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "the auditor ended");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("the auditor answered {line:?}: {error}"))
    }

    fn ask(&mut self, request: Value) -> Value {
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        let answer = self.answer();
        if let Some(error) = answer.get("error") {
            panic!("the auditor: {error}");
        }
        answer
    }

    /// The tree as AT-SPI gives it.
    pub fn dump(&mut self) -> Value {
        self.ask(json!({ "cmd": "dump" }))["tree"].clone()
    }

    /// Audits the tree as it stands, keeping its violations under `screen`'s name and the tree
    /// beside its screenshot in `directory`, and answers the tree.
    pub fn audit(&mut self, directory: &Path, screen: &str, expect: Value) -> Value {
        let answer = self.ask(json!({ "cmd": "audit", "expect": expect }));
        std::fs::write(
            directory.join(format!("{screen}.json")),
            serde_json::to_string_pretty(&answer["tree"]).unwrap(),
        )
        .unwrap();
        let found = answer["violations"].as_array().unwrap();
        println!("audited {screen}: {} violations", found.len());
        for violation in found {
            self.violations
                .push(format!("{screen}: {}", violation.as_str().unwrap()));
        }
        answer["tree"].clone()
    }

    /// Presses the control of AT-SPI `role` named `name` by its action, as a screen reader's
    /// activate does, panicking when there is none.
    pub fn press(&mut self, role: &str, name: &str) {
        let answer = self.ask(json!({ "cmd": "press", "role": role, "name": name }));
        assert_eq!(answer["pressed"], true, "pressing the {role} {name:?}");
    }

    /// Moves to the node at `at` among those of AT-SPI `role`, counted from the last when negative,
    /// as a screen reader does: giving it focus, or only having it brought into view.
    pub fn reach(&mut self, role: &str, at: isize, focus: bool) {
        let answer = self.ask(json!({ "cmd": "reach", "role": role, "at": at, "focus": focus }));
        assert_eq!(answer["reached"], true, "reaching the {role} at {at}");
    }

    /// Has the auditor hold every node on screen, as a screen reader holds what it has spoken of,
    /// for [`Auditor::held`] to look at after the app has changed. An audit ends it.
    pub fn hold(&mut self) {
        let answer = self.ask(json!({ "cmd": "hold" }));
        assert!(answer["held"].as_u64().unwrap() > 10, "held: {answer}");
    }

    /// Checks nothing in the tree is defunct to a reader that has held it since [`Auditor::hold`],
    /// keeping a violation under `step` for what is: a screen reader says nothing of it, however
    /// it is reached.
    pub fn held(&mut self, step: &str) {
        let answer = self.ask(json!({ "cmd": "held" }));
        let dead = answer["defunct"].as_array().unwrap();
        println!(
            "held after {step}: {} nodes; defunct: {}",
            answer["held"], answer["defunct"]
        );
        if let Some(first) = dead.first() {
            self.violations.push(format!(
                "{step}: defunct: {} nodes on screen are dead to a screen reader, among them {}",
                dead.len(),
                first.as_str().unwrap()
            ));
        }
    }

    /// The node focus is on, as AT-SPI gives it.
    pub fn focused(&mut self) -> Option<Value> {
        fn within(node: &Value) -> Option<&Value> {
            let children = node["children"].as_array().unwrap();
            children.iter().find_map(within).or_else(|| {
                let states = node["states"].as_array().unwrap();
                states.contains(&json!("focused")).then_some(node)
            })
        }
        within(&self.dump()).cloned()
    }

    /// What the keyboard ought to reach in the window, or in the modal open in it, and the one of
    /// them focus is on, `None` while it is on none of them.
    pub fn stops(&mut self) -> (Vec<Stop>, Option<Stop>) {
        let answer = self.ask(json!({ "cmd": "stops" }));
        let stops = answer["stops"].as_array().unwrap().iter().map(Stop::of);
        let focused = &answer["focused"];
        (
            stops.collect(),
            (!focused.is_null()).then(|| Stop::of(focused)),
        )
    }

    /// Whether keyboard focus is on `stop` or on something beneath it.
    pub fn focus_within(&mut self, stop: &Stop) -> bool {
        self.ask(json!({ "cmd": "within", "path": stop.path }))["within"] == true
    }

    /// Sets the contrast the stand-in desktop portal asks for, telling whoever listens.
    pub fn ask_contrast(&mut self, high: bool) {
        self.ask(json!({ "cmd": "contrast", "value": u32::from(high) }));
    }

    /// What was announced since the last call, waiting `seconds` for it: each with its text and
    /// politeness.
    pub fn heard(&mut self, seconds: f64) -> Vec<Value> {
        self.ask(json!({ "cmd": "heard", "seconds": seconds }))["heard"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Ends the auditor, which stops the session's AT-SPI bus, and answers every violation.
    pub fn finish(mut self) -> Vec<String> {
        drop(self.input);
        let status = self.child.wait().unwrap();
        assert!(status.success(), "the auditor exited with {status}");
        self.violations
    }
}

/// Hands `window`'s accessibility to AccessKit's Unix adapter, as GPUI's Linux windows do their
/// own, the window focused.
pub fn attach(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let delivered = Arc::new(AtomicBool::new(false));
    let attached = cx
        .update_window(window, |_, window, _| {
            let delivered = delivered.clone();
            window.attach_a11y_adapter(|callbacks| {
                let mut adapter = accesskit_unix::Adapter::new(
                    Activation(callbacks.activation),
                    Actions(callbacks.action),
                    Deactivation(callbacks.deactivation),
                );
                adapter.update_window_focus_state(true);
                Box::new(move |update| {
                    adapter.update_if_active(|| {
                        delivered.store(true, Ordering::Release);
                        update
                    })
                })
            })
        })
        .unwrap();
    assert!(attached, "the window takes an adapter");
    // The adapter asks for the tree from its own thread once the AT-SPI bus is up, and has only
    // the window's root until a frame drawn after that sends it the rest; frames drawn before are
    // dropped. The window may be active already (`HeadlessAppContext::read_accessibility`), so
    // what is waited on is a frame's tree reaching the adapter, each turn drawing another.
    crate::support::drive::settle_on(cx, window, "the adapter's first tree", |window| {
        window.refresh();
        delivered.load(Ordering::Acquire)
    });
}

struct Activation(Box<dyn Fn() -> Option<accesskit::TreeUpdate> + Send>);

impl accesskit::ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        (self.0)()
    }
}

struct Actions(Box<dyn Fn(accesskit::ActionRequest) + Send>);

impl accesskit::ActionHandler for Actions {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        (self.0)(request)
    }
}

struct Deactivation(Box<dyn Fn() + Send>);

impl accesskit::DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        (self.0)()
    }
}
