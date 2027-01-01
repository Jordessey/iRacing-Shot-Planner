//! Serializes simulator operations and keeps automation off the UI thread.
use crate::{
    backend::{Command, Demo, Replay, Snapshot, Speed, checked_seek},
    domain::{
        DriverFocus, Event, Frame, ObsSettings, Project, REPLAY_FPS, Recorder, Settings, Target,
    },
    engine::{Effect, Engine},
    obs::ObsSession,
};
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);
const START_TIMEOUT: Duration = Duration::from_secs(3);

pub enum Intent {
    Connect {
        demo: bool,
    },
    Transport(Command),
    PreviewNode {
        frame: Frame,
        cut: Option<(DriverFocus, String)>,
    },
    Start {
        project: Project,
        settings: Settings,
        record: bool,
    },
    SetPreview {
        project: Project,
        settings: Settings,
    },
    TestObs {
        id: u64,
        settings: ObsSettings,
    },
    Stop,
    StopCapture,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub demo: bool,
    pub snapshot: Option<Snapshot>,
    pub running: bool,
    pub recording: Option<&'static str>,
    pub waiting: bool,
    pub active_node: Option<Frame>,
    pub rotation: Option<(String, usize)>,
    pub rotation_delayed: bool,
    pub error: Option<String>,
    pub obs_test: Option<(u64, Result<(), String>)>,
    pub screenshot_requested: Option<Instant>,
}

pub struct Worker {
    tx: Option<SyncSender<Intent>>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(demo: bool) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(32);
        let status = Arc::new(Mutex::new(Status {
            demo,
            ..Status::default()
        }));
        let shared = Arc::clone(&status);
        let thread = thread::Builder::new()
            .name("replay-control".into())
            .spawn(move || {
                run(rx, shared, demo);
            })?;
        Ok(Self {
            tx: Some(tx),
            status,
            thread: Some(thread),
        })
    }

    pub fn send(&self, intent: Intent) -> Result<(), String> {
        self.tx
            .as_ref()
            .ok_or("Replay worker is stopped")?
            .try_send(intent)
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => "Replay controls are busy. Try again.".into(),
                mpsc::TrySendError::Disconnected(_) => "Replay worker stopped".into(),
            })
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.thread.take()
            && worker.join().is_err()
        {
            log::error!("Replay worker panicked");
        }
    }
}

struct Run {
    engine: Engine,
    start_deadline: Instant,
    started: bool,
    camera_sample_at: Option<Instant>,
    recording: Option<Settings>,
}

enum Capture {
    Starting(Instant),
    Native,
    Stopping(Instant),
    StopUnconfirmed,
    External(Settings),
    SimulatedObs,
}

struct Preview {
    frame: Frame,
    cut: Option<(DriverFocus, String)>,
    deadline: Instant,
}

struct Controller {
    replay: Box<dyn Replay>,
    status: Status,
    run: Option<Run>,
    preview: Option<Preview>,
    capture: Option<Capture>,
    obs: Option<ObsSession>,
    prior_ui: Option<bool>,
    auto_preview: Option<(Project, Settings)>,
    preview_updated: bool,
}

fn platform(demo: bool) -> Box<dyn Replay> {
    #[cfg(windows)]
    if !demo {
        return Box::new(crate::backend::WindowsReplay::default());
    }
    let _ = demo;
    Box::<Demo>::default()
}

fn run(rx: Receiver<Intent>, shared: Arc<Mutex<Status>>, demo: bool) {
    let mut controller = Controller {
        replay: platform(demo),
        status: Status {
            demo,
            ..Status::default()
        },
        run: None,
        preview: None,
        capture: None,
        obs: None,
        prior_ui: None,
        auto_preview: None,
        preview_updated: false,
    };
    let mut next_poll = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_poll {
            if let Err(error) = controller.poll(now) {
                controller.fail(error, now);
            }
            next_poll = now
                + if controller.status.snapshot.is_some() {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(350)
                };
            controller.publish(&shared);
        }
        match rx.recv_timeout(next_poll.saturating_duration_since(Instant::now())) {
            Ok(intent) => {
                let now = Instant::now();
                if let Err(error) = controller.intent(intent, now) {
                    controller.report(error);
                }
                controller.publish(&shared);
                next_poll = now;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                controller
                    .stop(Instant::now(), controller.run.is_some())
                    .unwrap_or_else(|error| log::error!("{error}"));
                return;
            }
        }
    }
}

impl Controller {
    fn publish(&mut self, shared: &Mutex<Status>) {
        self.status.running = self.run.is_some();
        self.status.waiting = self.preview.is_some()
            || self
                .run
                .as_ref()
                .is_some_and(|run| run.engine.waiting_for_seek());
        self.status.active_node = self.run.as_ref().and_then(|run| run.engine.active_node);
        self.status.rotation = self
            .run
            .as_ref()
            .and_then(|run| run.engine.rotation())
            .map(|(name, index)| (name.to_owned(), index));
        self.status.rotation_delayed = self
            .run
            .as_ref()
            .is_some_and(|run| run.engine.rotation_switch_delayed());
        self.status.recording = match &self.capture {
            Some(Capture::Starting(_)) => Some("Starting iRacing capture"),
            Some(Capture::Native) if self.status.demo => Some("Simulated recording"),
            Some(Capture::Native) => Some("iRacing recording"),
            Some(Capture::Stopping(_)) => Some("Stopping iRacing capture"),
            Some(Capture::StopUnconfirmed) => Some("iRacing capture stop unconfirmed"),
            Some(Capture::SimulatedObs) => Some("Simulated recording"),
            Some(Capture::External(_)) if self.status.demo => Some("Simulated recording"),
            Some(Capture::External(settings)) => Some(match settings.recorder {
                Recorder::ShadowPlay => "ShadowPlay recording requested",
                _ => "iRacing recording shortcut sent",
            }),
            None => self.obs.as_ref().and_then(ObsSession::recording_label),
        };
        *shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = self.status.clone();
    }

    fn report(&mut self, error: String) {
        if self.status.error.as_deref() != Some(&error) {
            log::warn!("{error}");
        }
        self.status.error = Some(error);
    }

    fn fail(&mut self, error: String, now: Instant) {
        let cleanup = self.stop(now, self.run.is_some());
        self.report(match cleanup {
            Ok(()) => error,
            Err(cleanup) => format!("{error}. Cleanup: {cleanup}"),
        });
    }

    fn intent(&mut self, intent: Intent, now: Instant) -> Result<(), String> {
        match intent {
            Intent::SetPreview { project, settings } => {
                self.auto_preview = (!project.nodes.is_empty()).then_some((project, settings));
                self.preview_updated = true;
                return Ok(());
            }
            Intent::TestObs { id, settings } => {
                let result =
                    ObsSession::connect(settings).and_then(|mut obs| obs.is_active().map(|_| ()));
                self.status.obs_test = Some((id, result));
                return Ok(());
            }
            Intent::Connect { demo } => {
                self.stop(now, self.run.is_some())?;
                if self.has_capture() {
                    return Err("Wait for capture to stop before switching replay sources".into());
                }
                #[cfg(not(windows))]
                if !demo {
                    return Err("Live iRacing requires Windows".into());
                }
                self.replay = platform(demo);
                self.status = Status {
                    demo,
                    ..Status::default()
                };
                self.prior_ui = None;
                return Ok(());
            }
            Intent::Stop => {
                self.stop(now, true)?;
                self.status.error = None;
                return Ok(());
            }
            Intent::StopCapture => {
                self.stop_capture(now)?;
                self.status.error = None;
                return Ok(());
            }
            _ => {}
        }
        let snapshot = self
            .status
            .snapshot
            .clone()
            .ok_or("Open an iRacing replay to use the transport")?;
        if !snapshot.session.replay {
            return Err("Open a saved replay to enable editing and transport".into());
        }
        match intent {
            Intent::Transport(Command::Screenshot) => {
                if !snapshot.native_available {
                    return Err(
                        "Enable video and screen capture in iRacing to take screenshots".into(),
                    );
                }
                self.replay.send(&Command::Screenshot)?;
                self.status.screenshot_requested = Some(now);
            }
            Intent::Transport(
                command @ (Command::Cut { .. }
                | Command::SwitchDriver(_)
                | Command::SwitchCamera(_)),
            ) => {
                self.replay.send(&command)?;
                if let Some(run) = &mut self.run {
                    run.camera_sample_at = None;
                }
            }
            Intent::Transport(command @ Command::UiHidden(_)) => self.replay.send(&command)?,
            Intent::Transport(command) => {
                self.stop(now, self.run.is_some())?;
                self.replay.send(&command)?;
            }
            Intent::PreviewNode { frame, cut } => {
                let seek = checked_seek(frame)?;
                self.stop(now, true)?;
                self.replay.send(&seek)?;
                self.preview = Some(Preview {
                    frame,
                    cut,
                    deadline: now + Duration::from_secs(8),
                });
            }
            Intent::Start {
                project,
                settings,
                record,
            } => {
                self.start(project, settings, record, false, &snapshot, now)?;
            }
            _ => {}
        }
        self.status.error = None;
        Ok(())
    }

    fn start(
        &mut self,
        project: Project,
        settings: Settings,
        record: bool,
        follow: bool,
        snap: &Snapshot,
        now: Instant,
    ) -> Result<(), String> {
        settings.validate()?;
        project.validate()?;
        if !self.status.demo
            && project.session_id.is_some()
            && project.session_id != snap.session.id
        {
            return Err("This project belongs to a different replay".into());
        }
        for node in project.nodes.values().filter(|node| node.enabled) {
            if let Event::Cut { car, target } = &node.event {
                if let DriverFocus::Car(number) = car
                    && !snap
                        .session
                        .drivers
                        .iter()
                        .any(|driver| driver.raw_number == *number)
                {
                    return Err(format!("Car {number} is unavailable in this replay"));
                }
                let cameras = match target {
                    Target::Camera(name) => std::slice::from_ref(name),
                    Target::Group(name) => &project.groups[name].cameras[..],
                };
                for camera in cameras {
                    if !snap.session.cameras.iter().any(|view| &view.name == camera) {
                        return Err(format!("Camera ‘{camera}’ is unavailable in this replay"));
                    }
                }
            }
        }
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let engine = Engine::new(project, snap.frame, seed)?;
        if record && !engine.has_recording_start() {
            return Err("Add an enabled Start Recording event at or after the playhead".into());
        }
        if self.has_capture() {
            return Err("Stop the current recording before starting another sequence".into());
        }
        let obs = if record && settings.recorder == Recorder::Obs && !self.status.demo {
            let mut session = ObsSession::connect(settings.obs.clone())?;
            session.require_idle()?;
            Some(session)
        } else {
            if record && settings.recorder != Recorder::Obs {
                self.replay.recording_ready(&settings, snap)?;
                if settings.recorder == Recorder::ShadowPlay {
                    self.replay.focus_simulator()?;
                }
            }
            None
        };
        self.stop(now, false)?;

        if !follow && (record && settings.hide_ui_recording || !record && settings.hide_ui_playback)
        {
            let state = snap
                .camera_state
                .ok_or("Simulator camera state is unavailable")?;
            self.replay.send(&Command::UiHidden(true))?;
            self.prior_ui = Some(state & 8 != 0);
        }
        self.obs = obs;
        self.run = Some(Run {
            engine,
            start_deadline: now.max(Instant::now()) + START_TIMEOUT,
            started: follow,
            camera_sample_at: None,
            recording: record.then_some(settings),
        });

        if !follow && let Err(error) = self.replay.send(&Command::Speed(Speed::PLAY)) {
            self.stop(now, true)
                .unwrap_or_else(|error| log::error!("{error}"));
            return Err(error);
        }
        Ok(())
    }

    fn has_capture(&self) -> bool {
        self.capture.is_some()
            || self
                .obs
                .as_ref()
                .and_then(ObsSession::recording_label)
                .is_some()
    }

    fn start_capture(
        &mut self,
        settings: Settings,
        snap: &Snapshot,
        now: Instant,
    ) -> Result<(), String> {
        match self.capture {
            Some(Capture::Stopping(_) | Capture::StopUnconfirmed) => {
                return Err("The previous iRacing capture has not confirmed its stop".into());
            }
            Some(_) => return Ok(()),
            None => {}
        }
        if settings.recorder == Recorder::Obs {
            if self.status.demo {
                self.capture = Some(Capture::SimulatedObs);
                return Ok(());
            }
            return self
                .obs
                .as_mut()
                .ok_or("OBS WebSocket is disconnected")?
                .start();
        }
        self.replay.recording_ready(&settings, snap)?;
        if settings.recorder == Recorder::InSim && !settings.native_hotkeys {
            self.replay.send(&Command::NativeCapture(true))?;
            self.capture = Some(Capture::Starting(now + CAPTURE_TIMEOUT));
        } else {
            self.replay
                .external_capture(settings.recording_shortcut(true)?)?;
            self.capture = Some(Capture::External(settings));
        }
        Ok(())
    }

    fn stop_capture(&mut self, now: Instant) -> Result<(), String> {
        if let Some(obs) = &mut self.obs {
            obs.stop()?;
        }
        match &self.capture {
            Some(Capture::Starting(_) | Capture::Native | Capture::StopUnconfirmed) => {
                self.replay.send(&Command::NativeCapture(false))?;
                self.capture = Some(Capture::Stopping(now + CAPTURE_TIMEOUT));
            }
            Some(Capture::External(settings)) => {
                if settings.recorder != Recorder::InSim {
                    self.replay.external_ready(settings.recorder)?;
                }
                self.replay
                    .external_capture(settings.recording_shortcut(false)?)?;
                self.capture = None;
            }
            Some(Capture::SimulatedObs) => self.capture = None,
            _ => {}
        }
        Ok(())
    }

    fn stop(&mut self, now: Instant, pause: bool) -> Result<(), String> {
        self.run = None;
        self.preview = None;
        let paused = if pause
            && self
                .status
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.session.replay)
        {
            self.replay.send(&Command::Speed(Speed::PAUSE))
        } else {
            Ok(())
        };
        let stopped = self.stop_capture(now);
        if stopped.is_ok() {
            self.obs = None;
        }
        let restored = if let Some(hidden) = self.prior_ui
            && self
                .status
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.session.replay)
        {
            self.replay
                .send(&Command::UiHidden(hidden))
                .inspect(|()| self.prior_ui = None)
        } else {
            Ok(())
        };
        paused.and(stopped).and(restored)
    }

    fn disconnect(&mut self) {
        self.prior_ui = None;
        if !matches!(self.capture, Some(Capture::External(_))) {
            self.capture = None;
        }
    }

    fn poll(&mut self, now: Instant) -> Result<(), String> {
        let sample = self.replay.poll(now);
        if let Err(error) = &sample {
            self.status.snapshot = None;
            self.disconnect();
            return Err(error.clone());
        }
        let previous = self.status.snapshot.take();
        self.status.snapshot = sample?;
        let Some(snap) = self.status.snapshot.clone() else {
            if previous.is_some() {
                self.disconnect();
                return Err(
                    "Replay disconnected. Check the recorder if a capture was active".into(),
                );
            }
            return Ok(());
        };
        if let Some(old) = &previous
            && (old.session.id != snap.session.id || old.session.replay != snap.session.replay)
        {
            self.prior_ui = None;
            if !matches!(self.capture, Some(Capture::External(_))) {
                self.capture = None;
            }
            self.stop(now, false)?;
            return Ok(());
        }
        if let Some(obs) = &mut self.obs
            && obs.refresh(now)?
        {
            self.report("OBS ended recording outside Shot Planner".into());
        }
        match self.capture {
            Some(Capture::Starting(_)) if snap.native_active => {
                self.capture = Some(Capture::Native);
            }
            Some(Capture::Starting(deadline)) if now >= deadline => {
                return Err("iRacing did not confirm capture start".into());
            }
            Some(Capture::Native) if !snap.native_active => {
                self.capture = None;
                return Err("iRacing stopped recording".into());
            }
            Some(Capture::Stopping(_) | Capture::StopUnconfirmed) if !snap.native_active => {
                self.capture = None
            }
            Some(Capture::Stopping(deadline)) if now >= deadline => {
                self.capture = Some(Capture::StopUnconfirmed);
                self.report(
                    "iRacing did not confirm capture stop. Check iRacing or retry Stop recording"
                        .into(),
                );
            }
            _ => {}
        }
        if let Some(preview) = &self.preview {
            if snap.frame == preview.frame && snap.speed == Speed::PAUSE {
                let cut = self.preview.take().and_then(|preview| preview.cut);
                if let Some((car, camera)) = cut {
                    self.replay.send(&Command::Cut { car, camera })?;
                }
            } else if now >= preview.deadline {
                return Err(format!("Replay did not reach frame {}", preview.frame));
            }
        }
        if self.run.is_none()
            && self.preview.is_none()
            && snap.session.replay
            && snap.speed.value > 0
        {
            let beginning = previous.as_ref().filter(|sample| sample.speed.value <= 0);
            if (self.preview_updated || beginning.is_some())
                && let Some((project, settings)) = &self.auto_preview
                && (project.session_id.is_none()
                    || self.status.demo
                    || project.session_id == snap.session.id)
            {
                self.preview_updated = false;
                let mut start = snap.clone();
                if let Some(sample) = beginning {
                    start.frame = sample.frame.min(snap.frame);
                }
                self.start(project.clone(), settings.clone(), false, true, &start, now)?;
            }
        }
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        self.preview_updated = false;
        let waiting = run.engine.waiting_for_seek();
        if !waiting && snap.speed.value <= 0 {
            if run.started {
                self.stop(now, false)?;
            } else if now >= run.start_deadline {
                return Err("iRacing did not confirm playback start".into());
            }
            return Ok(());
        }
        if !waiting {
            run.started = true;
        }
        if let Some(sample_at) = run.camera_sample_at.take()
            && let Some(previous) = &previous
            && let Some(camera) =
                observed_sub_camera_cut(previous, &snap, now.saturating_duration_since(sample_at))
        {
            run.engine
                .postpone_rotation_after_sub_camera_cut(camera, snap.frame);
        }
        let advance = run.engine.tick(snap.frame, snap.speed, now)?;
        if waiting && !run.engine.waiting_for_seek() {
            run.started = false;
            run.start_deadline = now + START_TIMEOUT;
        }
        if !waiting
            && !run.engine.waiting_for_seek()
            && run.engine.rotation().is_some()
            && !advance
                .iter()
                .any(|effect| matches!(effect, Effect::Replay(Command::Cut { .. })))
        {
            run.camera_sample_at = Some(now);
        }
        let recording_enabled = run.recording.is_some();
        for effect in advance {
            match effect {
                Effect::Replay(command) => self.replay.send(&command)?,
                Effect::Recording(true) => {
                    if let Some(settings) = self.run.as_ref().and_then(|run| run.recording.clone())
                    {
                        self.start_capture(settings, &snap, now)?;
                    }
                }
                Effect::Recording(false) if recording_enabled => self.stop_capture(now)?,
                Effect::Recording(false) => {}
            }
        }
        Ok(())
    }
}

fn observed_sub_camera_cut<'a>(
    previous: &Snapshot,
    current: &'a Snapshot,
    elapsed: Duration,
) -> Option<&'a str> {
    let group = current.camera?;
    if previous.camera != Some(group)
        || previous.car != current.car
        || previous.session_number != current.session_number
        || previous.sub_camera? == current.sub_camera?
        || previous.speed != current.speed
        || current.speed.value <= 0
    {
        return None;
    }
    let frames = current.frame.checked_sub(previous.frame)?;
    let speed = f64::from(current.speed.value);
    let rate = f64::from(REPLAY_FPS)
        * if current.speed.slow {
            speed.recip()
        } else {
            speed
        };
    // Tolerate sampling and frame rounding jitter, but ignore discontinuities from scrubbing.
    if f64::from(frames) > elapsed.as_secs_f64() * rate + 4.0 {
        return None;
    }
    current
        .session
        .cameras
        .iter()
        .find(|camera| camera.number == group)
        .map(|camera| camera.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Interval, Node, Shortcut};

    #[derive(Debug, PartialEq, Eq)]
    enum ReplayCall {
        Focus,
        Command(Command),
        Shortcut(Shortcut),
    }

    #[derive(Default)]
    struct TestReplay {
        demo: Demo,
        disconnected: bool,
        focus_error: Option<&'static str>,
        sub_camera: Arc<Mutex<Option<u16>>>,
        calls: Arc<Mutex<Vec<ReplayCall>>>,
    }

    impl Replay for TestReplay {
        fn poll(&mut self, now: Instant) -> Result<Option<Snapshot>, String> {
            if self.disconnected {
                Ok(None)
            } else {
                let mut snap = self.demo.poll(now)?;
                if let Some(snap) = &mut snap {
                    snap.sub_camera = *self.sub_camera.lock().unwrap();
                }
                Ok(snap)
            }
        }

        fn send(&mut self, command: &Command) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(ReplayCall::Command(command.clone()));
            self.demo.send(command)
        }

        fn external_ready(&mut self, _: Recorder) -> Result<(), String> {
            Ok(())
        }

        fn external_capture(&mut self, shortcut: &Shortcut) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(ReplayCall::Shortcut(shortcut.clone()));
            Ok(())
        }

        fn focus_simulator(&mut self) -> Result<(), String> {
            self.calls.lock().unwrap().push(ReplayCall::Focus);
            self.focus_error.map_or(Ok(()), |error| Err(error.into()))
        }
    }

    #[test]
    fn an_internal_camera_cut_extends_rotation_without_delaying_timeline_actions() {
        for switch_delay in [true, false] {
            check_internal_camera_cut(switch_delay);
        }
    }

    fn check_internal_camera_cut(switch_delay: bool) {
        let now = Instant::now();
        let mut project = Project::demo();
        let group_cut = project.nodes.remove(&360).unwrap();
        project.nodes.clear();
        project.nodes.insert(0, group_cut);
        project.nodes.insert(
            360,
            Node {
                enabled: true,
                event: Event::StopRecording,
            },
        );
        let group = project.groups.get_mut("Broadcast rotation").unwrap();
        group.switch_delay = switch_delay;
        group.interval = Interval::Random {
            min_seconds: 5,
            max_seconds: 5,
        };
        let mut backend = TestReplay::default();
        *backend.sub_camera.lock().unwrap() = Some(1);
        let sub_camera = Arc::clone(&backend.sub_camera);
        let snapshot = backend.poll(now).unwrap();
        let mut controller = Controller {
            replay: Box::new(backend),
            status: Status {
                demo: true,
                snapshot,
                ..Default::default()
            },
            run: None,
            preview: None,
            capture: None,
            obs: None,
            prior_ui: None,
            auto_preview: None,
            preview_updated: false,
        };
        controller
            .intent(
                Intent::Start {
                    project,
                    settings: Settings::default(),
                    record: false,
                },
                now,
            )
            .unwrap();
        controller.poll(now).unwrap();
        controller.poll(now + Duration::from_millis(4_950)).unwrap();
        let shared = Mutex::new(Status::default());
        let rotation_status = |controller: &mut Controller| {
            controller.publish(&shared);
            let status = shared.lock().unwrap();
            let member = status.rotation.as_ref().unwrap().1;
            (member, status.rotation_delayed)
        };
        assert_eq!(rotation_status(&mut controller), (0, false));

        *sub_camera.lock().unwrap() = Some(2);
        controller.poll(now + Duration::from_millis(5_050)).unwrap();
        assert_eq!(
            rotation_status(&mut controller),
            (usize::from(!switch_delay), switch_delay)
        );

        controller.poll(now + Duration::from_millis(6_050)).unwrap();
        assert_eq!(
            controller.run.as_ref().unwrap().engine.active_node,
            Some(360)
        );
        if !switch_delay {
            return;
        }
        controller.poll(now + Duration::from_millis(8_010)).unwrap();
        assert_eq!(rotation_status(&mut controller), (0, true));
        controller.poll(now + Duration::from_millis(8_080)).unwrap();
        assert_eq!(rotation_status(&mut controller), (1, false));
    }

    #[test]
    fn only_continuous_replay_in_the_same_group_and_car_counts_as_a_sub_camera_cut() {
        let mut previous = Demo::default().poll(Instant::now()).unwrap().unwrap();
        previous.speed = Speed::PLAY;
        previous.frame = 100;
        previous.sub_camera = Some(5);
        let current = Snapshot {
            frame: 101,
            sub_camera: Some(6),
            ..previous.clone()
        };
        let elapsed = Duration::from_millis(16);
        assert_eq!(
            observed_sub_camera_cut(&previous, &current, elapsed),
            Some("Trackside")
        );
        for different in [
            Snapshot {
                sub_camera: Some(5),
                ..current.clone()
            },
            Snapshot {
                sub_camera: None,
                ..current.clone()
            },
            Snapshot {
                camera: Some(2),
                ..current.clone()
            },
            Snapshot {
                car: Some(1),
                ..current.clone()
            },
            Snapshot {
                session_number: 1,
                ..current.clone()
            },
            Snapshot {
                speed: Speed::PAUSE,
                ..current.clone()
            },
            Snapshot {
                frame: 20_000,
                ..current.clone()
            },
            Snapshot {
                frame: 99,
                ..current
            },
        ] {
            assert_eq!(
                observed_sub_camera_cut(&previous, &different, elapsed),
                None
            );
        }
    }

    #[test]
    fn recording_timeline_starts_and_stops_obs_over_websocket() {
        use crate::obs::tests::{mock_obs, status};
        use serde_json::json;

        let (obs, server) = mock_obs(vec![
            ("GetRecordStatus", 100, status(false)),
            ("GetRecordStatus", 100, status(false)),
            ("StartRecord", 100, serde_json::Value::Null),
            ("GetRecordStatus", 100, status(true)),
            ("GetRecordStatus", 100, status(true)),
            ("StopRecord", 100, json!({"outputPath": "timeline.mkv"})),
            ("GetRecordStatus", 100, status(false)),
        ]);
        let now = Instant::now();
        let mut backend = Demo::default();
        let snapshot = backend.poll(now).unwrap().unwrap();
        let mut worker = Controller {
            replay: Box::new(backend),
            status: Status {
                snapshot: Some(snapshot.clone()),
                ..Default::default()
            },
            run: None,
            preview: None,
            capture: None,
            obs: None,
            prior_ui: None,
            auto_preview: None,
            preview_updated: false,
        };
        let mut project = Project::default();
        project.nodes.insert(
            1,
            Node {
                enabled: true,
                event: Event::StartRecording,
            },
        );
        project.nodes.insert(
            20,
            Node {
                enabled: true,
                event: Event::StopRecording,
            },
        );
        let settings = Settings {
            recorder: Recorder::Obs,
            obs,
            ..Default::default()
        };
        worker
            .start(project, settings, true, false, &snapshot, now)
            .unwrap();
        assert!(!worker.has_capture());
        worker.poll(now + Duration::from_millis(100)).unwrap();
        assert_eq!(
            worker.obs.as_ref().unwrap().recording_label(),
            Some("OBS recording")
        );
        let screenshot_time = now + Duration::from_millis(101);
        worker
            .intent(Intent::Transport(Command::Screenshot), screenshot_time)
            .unwrap();
        assert_eq!(worker.status.screenshot_requested, Some(screenshot_time));
        assert!(worker.run.is_some() && worker.has_capture());
        worker.poll(now + Duration::from_millis(400)).unwrap();
        assert!(!worker.has_capture());
        assert!(worker.run.is_some());
        assert_eq!(worker.status.snapshot.as_ref().unwrap().speed, Speed::PLAY);
        server.join().unwrap();
    }

    #[test]
    fn shadowplay_focuses_before_playback_and_waits_for_the_recording_node() {
        let now = Instant::now();
        let mut project = Project::default();
        project.nodes.insert(
            12,
            Node {
                enabled: true,
                event: Event::StartRecording,
            },
        );
        let settings = Settings {
            recorder: Recorder::ShadowPlay,
            ..Settings::default()
        };

        for focus_error in [Some("Could not focus iRacing"), None] {
            let mut backend = TestReplay {
                focus_error,
                ..Default::default()
            };
            let snapshot = backend.poll(now).unwrap();
            let calls = Arc::clone(&backend.calls);
            let mut controller = Controller {
                replay: Box::new(backend),
                status: Status {
                    snapshot,
                    ..Default::default()
                },
                run: None,
                preview: None,
                capture: None,
                obs: None,
                prior_ui: None,
                auto_preview: None,
                preview_updated: false,
            };
            let result = controller.intent(
                Intent::Start {
                    project: project.clone(),
                    settings: settings.clone(),
                    record: true,
                },
                now,
            );
            if let Some(error) = focus_error {
                assert_eq!(result, Err(error.into()));
                assert_eq!(*calls.lock().unwrap(), [ReplayCall::Focus]);
                assert!(controller.run.is_none() && !controller.has_capture());
                continue;
            }
            result.unwrap();
            controller.poll(now + Duration::from_millis(100)).unwrap();
            assert_eq!(
                *calls.lock().unwrap(),
                [
                    ReplayCall::Focus,
                    ReplayCall::Command(Command::UiHidden(true)),
                    ReplayCall::Command(Command::Speed(Speed::PLAY)),
                ]
            );
            assert!(!controller.has_capture());
            controller.poll(now + Duration::from_millis(250)).unwrap();
            assert_eq!(
                calls.lock().unwrap().last(),
                Some(&ReplayCall::Shortcut(
                    settings.recording_shortcut(true).unwrap().clone()
                ))
            );
            assert!(controller.has_capture());
        }
    }

    #[test]
    fn disconnect_stops_the_external_recorder_using_the_saved_stop_binding() {
        let now = Instant::now();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut backend = TestReplay {
            calls: Arc::clone(&calls),
            ..Default::default()
        };
        let snapshot = backend.poll(now).unwrap();
        backend.disconnected = true;
        let default = Settings::default();
        let stop = Shortcut {
            key: "F10".into(),
            ..default.shadowplay_stop.unwrap()
        };
        let settings = Settings {
            recorder: Recorder::ShadowPlay,
            shadowplay_stop: Some(stop.clone()),
            ..Settings::default()
        };
        let mut worker = Controller {
            replay: Box::new(backend),
            status: Status {
                snapshot,
                ..Status::default()
            },
            run: None,
            preview: None,
            capture: Some(Capture::External(settings)),
            obs: None,
            prior_ui: Some(false),
            auto_preview: None,
            preview_updated: false,
        };
        let error = worker.poll(now).unwrap_err();
        assert!(error.contains("disconnected"));
        worker.fail(error, now);
        assert_eq!(*calls.lock().unwrap(), [ReplayCall::Shortcut(stop)]);
        assert!(worker.capture.is_none());
        assert!(worker.prior_ui.is_none());
        assert!(worker.status.error.is_some());
    }
}
