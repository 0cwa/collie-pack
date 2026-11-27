//! One supervised child process: started, restarted when it exits, stopped on request.
use crate::proto::SidecarStatus;
use std::{
    fs::OpenOptions,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
    pub clear_env: bool,
    /// stdout and stderr are appended here.
    pub log: PathBuf,
    /// Wait before the first restart; doubles while the child keeps dying quickly, up to `max_backoff`.
    pub backoff: Duration,
    pub max_backoff: Duration,
}

#[derive(Default)]
struct State {
    wanted: bool,
    shutdown: bool,
    pid: Option<u32>,
    restarts: u32,
    started_once: bool,
    last_exit: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Sidecar {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Sidecar {
    pub fn new(spec: Spec, wanted: bool) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                wanted,
                ..State::default()
            }),
            wake: Condvar::new(),
        });
        let s = shared.clone();
        let handle = thread::Builder::new()
            .name("sidecar".into())
            .spawn(move || run(s, spec))
            .expect("thread");
        Sidecar {
            shared,
            thread: Mutex::new(Some(handle)),
        }
    }

    /// Start it (if stopped) and keep it running.
    pub fn start(&self) {
        self.set_wanted(true);
    }

    pub fn set_wanted(&self, wanted: bool) {
        self.shared.state.lock().unwrap().wanted = wanted;
        self.shared.wake.notify_all();
    }

    pub fn wanted(&self) -> bool {
        self.shared.state.lock().unwrap().wanted
    }

    pub fn snapshot(&self) -> (Option<u32>, u32, Option<String>, bool) {
        let s = self.shared.state.lock().unwrap();
        (s.pid, s.restarts, s.last_exit.clone(), s.wanted)
    }

    pub fn status(&self, responding: bool) -> SidecarStatus {
        let (pid, restarts, last_exit, wanted) = self.snapshot();
        let state = if !wanted {
            "stopped"
        } else if pid.is_some() {
            "running"
        } else {
            "restarting"
        };
        SidecarStatus {
            state: state.into(),
            pid,
            restarts,
            last_exit,
            responding: responding && wanted && pid.is_some(),
        }
    }

    /// SIGTERM, then SIGKILL after three seconds; waits for the child and the watcher thread.
    pub fn stop(&self) {
        {
            let mut s = self.shared.state.lock().unwrap();
            s.shutdown = true;
            s.wanted = false;
        }
        self.shared.wake.notify_all();
        if let Some(h) = self.thread.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn(spec: &Spec) -> std::io::Result<Child> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&spec.log)?;
    let mut cmd = Command::new(&spec.program);
    if spec.clear_env {
        cmd.env_clear();
    }
    cmd.args(&spec.args)
        // A provider gets a subscriber token only from its explicit sidecar configuration.
        .env_remove("WHISTLE_TOKEN")
        .envs(spec.envs.iter().cloned())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // Die with the supervisor if it is killed, but never with the window: the window is not our parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    cmd.spawn()
}

fn describe(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(c), _) => format!("exited with {c}"),
        (None, Some(sig)) => format!("killed by signal {sig}"),
        _ => "exited".into(),
    }
}

fn run(shared: Arc<Shared>, spec: Spec) {
    let mut backoff = spec.backoff;
    loop {
        // Wait until we are wanted.
        {
            let mut s = shared.state.lock().unwrap();
            while !s.wanted && !s.shutdown {
                s = shared.wake.wait(s).unwrap();
            }
            if s.shutdown {
                return;
            }
        }
        let started = Instant::now();
        let mut child = match spawn(&spec) {
            Ok(c) => c,
            Err(e) => {
                let mut s = shared.state.lock().unwrap();
                s.last_exit = Some(format!("could not start {}: {e}", spec.program.display()));
                drop(s);
                if sleep_or_shutdown(&shared, backoff) {
                    return;
                }
                backoff = (backoff * 2).min(spec.max_backoff);
                continue;
            }
        };
        {
            let mut s = shared.state.lock().unwrap();
            if s.started_once {
                s.restarts += 1;
            }
            s.started_once = true;
            s.pid = Some(child.id());
        }
        // Poll for exit so a stop request can interrupt.
        let exit = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(describe(st)),
                Ok(None) => {}
                Err(e) => break Some(format!("wait failed: {e}")),
            }
            let s = shared.state.lock().unwrap();
            if s.shutdown || !s.wanted {
                drop(s);
                terminate(&mut child);
                let mut s = shared.state.lock().unwrap();
                s.pid = None;
                s.last_exit = Some("stopped".into());
                break None;
            }
            let (guard, _) = shared
                .wake
                .wait_timeout(s, Duration::from_millis(100))
                .unwrap();
            drop(guard);
        };
        let Some(exit) = exit else {
            backoff = spec.backoff;
            continue;
        };
        {
            let mut s = shared.state.lock().unwrap();
            s.pid = None;
            s.last_exit = Some(exit);
        }
        // A child that ran a while is restarted at the base delay; quick deaths wait twice as long each time.
        if started.elapsed() > Duration::from_secs(30) {
            backoff = spec.backoff;
        }
        if sleep_or_shutdown(&shared, backoff) {
            return;
        }
        backoff = (backoff * 2).min(spec.max_backoff);
    }
}

/// Returns true if asked to shut down meanwhile.
fn sleep_or_shutdown(shared: &Shared, d: Duration) -> bool {
    let deadline = Instant::now() + d;
    let mut s = shared.state.lock().unwrap();
    while !s.shutdown && s.wanted {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        s = shared.wake.wait_timeout(s, deadline - now).unwrap().0;
    }
    s.shutdown
}

fn terminate(child: &mut Child) {
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(dir: &std::path::Path, script: &str) -> Spec {
        Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            envs: vec![("SIDECAR_TEST".into(), "yes".into())],
            clear_env: false,
            log: dir.join("log"),
            backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
        }
    }

    fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..100 {
            if f() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }

    #[test]
    fn restarts_after_it_is_killed() {
        let d = tempfile::tempdir().unwrap();
        let sc = Sidecar::new(spec(d.path(), "echo $SIDECAR_TEST; exec sleep 60"), true);
        assert!(wait_for(|| sc.snapshot().0.is_some()));
        let first = sc.snapshot().0.unwrap();
        unsafe { libc::kill(first as i32, libc::SIGKILL) };
        assert!(
            wait_for(|| matches!(sc.snapshot().0, Some(p) if p != first)),
            "no restart"
        );
        let (_, restarts, last_exit, _) = sc.snapshot();
        assert_eq!(restarts, 1);
        assert_eq!(last_exit.as_deref(), Some("killed by signal 9"));
        assert!(
            std::fs::read_to_string(d.path().join("log"))
                .unwrap()
                .contains("yes"),
            "env and log"
        );
    }

    #[test]
    fn waits_until_wanted_and_stops_the_child() {
        let d = tempfile::tempdir().unwrap();
        let sc = Sidecar::new(spec(d.path(), "exec sleep 60"), false);
        thread::sleep(Duration::from_millis(300));
        assert!(sc.snapshot().0.is_none());
        assert_eq!(sc.status(true).state, "stopped");
        sc.start();
        assert!(wait_for(|| sc.snapshot().0.is_some()));
        let pid = sc.snapshot().0.unwrap();
        sc.stop();
        assert!(sc.snapshot().0.is_none());
        assert!(
            unsafe { libc::kill(pid as i32, 0) } != 0,
            "child still alive"
        );
    }

    #[test]
    fn missing_program_is_reported_not_fatal() {
        let d = tempfile::tempdir().unwrap();
        let mut s = spec(d.path(), "");
        s.program = d.path().join("nope");
        let sc = Sidecar::new(s, true);
        assert!(wait_for(|| sc.snapshot().2.is_some()));
        assert!(sc.snapshot().2.unwrap().starts_with("could not start"));
        assert_eq!(sc.status(false).state, "restarting");
    }
}
