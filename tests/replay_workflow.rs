use iracing_shot_planner::{
    backend::{Command, Speed},
    domain::{Event, Group, Interval, Node, Project, Recorder, Settings, Shortcut, Target},
    engine::Engine,
    storage,
    worker::{Intent, Status, Worker},
};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

fn cut(camera: &str) -> Node {
    Node {
        enabled: true,
        event: Event::Cut {
            car: 12,
            target: Target::Camera(camera.into()),
        },
    }
}

fn command(camera: &str) -> Command {
    Command::Cut {
        car: 12,
        camera: camera.into(),
    }
}

fn group_project(interval: Interval) -> Project {
    let mut project = Project::default();
    project.groups.insert(
        "rotation".into(),
        Group {
            cameras: ["Trackside", "Chase", "Cockpit"].map(str::to_owned).into(),
            interval,
        },
    );
    project.nodes.insert(
        0,
        Node {
            enabled: true,
            event: Event::Cut {
                car: 12,
                target: Target::Group("rotation".into()),
            },
        },
    );
    project
}

#[test]
fn sorted_cuts_run_once_even_when_a_telemetry_sample_is_missed() {
    let now = Instant::now();
    let mut project = Project::default();
    project.nodes.insert(30, cut("Trackside"));
    project.nodes.insert(10, cut("Chase"));
    project.nodes.insert(
        20,
        Node {
            enabled: false,
            ..cut("Cockpit")
        },
    );
    let mut engine = Engine::new(project, 0, 42).unwrap();
    assert!(
        engine
            .tick(9, Speed::PLAY, now)
            .unwrap()
            .commands
            .is_empty()
    );
    let step = engine.tick(35, Speed::PLAY, now).unwrap();
    assert_eq!(step.commands, [command("Chase"), command("Trackside")]);
    assert!(step.final_cut);
    assert!(
        engine
            .tick(35, Speed::PLAY, now)
            .unwrap()
            .commands
            .is_empty()
    );
    assert!(engine.tick(34, Speed::PLAY, now).is_err());
}

#[test]
fn skip_waits_for_paused_telemetry_at_destination_and_detects_timeout() {
    let now = Instant::now();
    let mut project = Project::default();
    let skip = Node {
        enabled: true,
        event: Event::Skip,
    };
    project.nodes.insert(25, skip.clone());
    project.nodes.insert(45, skip.clone());
    project.nodes.insert(
        70,
        Node {
            enabled: false,
            ..cut("Cockpit")
        },
    );
    project.nodes.insert(90, cut("Chase"));
    project.nodes.insert(110, skip);
    assert_eq!(project.skip_destination(25), Some(90));
    assert_eq!(project.skip_destination(110), None);
    let mut engine = Engine::new(project.clone(), 20, 42).unwrap();
    assert_eq!(
        engine.tick(26, Speed::PLAY, now).unwrap().commands,
        [Command::Speed(Speed::PAUSE), Command::Seek(90)]
    );
    for (frame, speed) in [(26, Speed::PAUSE), (90, Speed::PLAY), (89, Speed::PAUSE)] {
        assert!(
            engine
                .tick(frame, speed, now + Duration::from_secs(1))
                .unwrap()
                .commands
                .is_empty()
        );
    }
    let result = engine
        .tick(90, Speed::PAUSE, now + Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        result.commands,
        [command("Chase"), Command::Speed(Speed::PLAY)]
    );
    assert!(result.final_cut);
    assert!(!engine.waiting_for_seek());
    assert!(
        engine
            .tick(110, Speed::PLAY, now + Duration::from_secs(3))
            .unwrap()
            .commands
            .is_empty()
    );

    let mut engine = Engine::new(project, 20, 42).unwrap();
    engine.tick(26, Speed::PLAY, now).unwrap();
    let error = engine
        .tick(31, Speed::PAUSE, now + Duration::from_secs(9))
        .unwrap_err();
    assert!(error.contains("90"));
}

#[test]
fn starting_inside_timeline_restores_shot_without_replaying_past_skip() {
    let now = Instant::now();
    let mut project = Project::default();
    project.nodes.insert(10, cut("Chase"));
    project.nodes.insert(
        20,
        Node {
            enabled: true,
            event: Event::Skip,
        },
    );
    project.nodes.insert(30, cut("Cockpit"));
    let mut engine = Engine::new(project, 25, 42).unwrap();
    assert_eq!(
        engine.tick(25, Speed::PLAY, now).unwrap().commands,
        [command("Chase")]
    );
    assert_eq!(
        engine.tick(30, Speed::PLAY, now).unwrap().commands,
        [command("Cockpit")]
    );
}

#[test]
fn fixed_rotation_wraps_and_a_timeline_cut_wins_at_the_same_frame() {
    let now = Instant::now();
    let mut project = group_project(Interval::Fixed { seconds: 3 });
    project.nodes.insert(720, cut("Helicopter"));
    let mut engine = Engine::new(project, 0, 42).unwrap();
    for (frame, expected) in [
        (0, "Trackside"),
        (180, "Chase"),
        (360, "Cockpit"),
        (540, "Trackside"),
        (720, "Helicopter"),
    ] {
        assert_eq!(
            engine.tick(frame, Speed::PLAY, now).unwrap().commands,
            [command(expected)]
        );
    }
    assert!(engine.rotation().is_none());
}

#[test]
fn random_rotation_uses_replay_time_and_resamples_between_three_and_six_seconds() {
    let now = Instant::now();
    let mut engine = Engine::new(group_project(Interval::Random), 0, 3).unwrap();
    let mut delays = Vec::new();
    let mut previous = 0;
    let expected = ["Trackside", "Chase", "Cockpit"];
    engine.tick(0, Speed::PLAY, now).unwrap();
    for frame in 1..=6000 {
        assert!(
            engine
                .tick(frame, Speed::PAUSE, now + Duration::from_secs(120))
                .unwrap()
                .commands
                .is_empty()
        );
        let step = engine
            .tick(frame, Speed::PLAY, now + Duration::from_secs(120))
            .unwrap();
        if !step.commands.is_empty() {
            let delay = frame - previous;
            assert!((180..=360).contains(&delay));
            delays.push(delay);
            assert_eq!(step.commands, [command(expected[delays.len() % 3])]);
            previous = frame;
        }
    }
    assert!(delays.len() > 15);
    assert!(delays.windows(2).any(|pair| pair[0] != pair[1]));
}

#[test]
fn long_timeline_processes_each_due_frame_without_reapplying_shots() {
    let now = Instant::now();
    let mut project = Project::default();
    for second in 0..6000 {
        project.nodes.insert(second * 60, cut("Trackside"));
    }
    let mut engine = Engine::new(project, 0, 42).unwrap();
    let sent = (0..360_000)
        .map(|frame| engine.tick(frame, Speed::PLAY, now).unwrap().commands.len())
        .sum::<usize>();
    assert_eq!(sent, 6000);
}

#[test]
fn project_and_hotkeys_round_trip_and_invalid_updates_keep_prior_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions/42.shotplan.json");
    let mut project = group_project(Interval::Random);
    project.session_id = Some(42);
    storage::save_project(&path, &project).unwrap();
    assert_eq!(storage::load_project(&path).unwrap(), project);
    let mut invalid = project.clone();
    invalid.groups.get_mut("rotation").unwrap().interval = Interval::Fixed { seconds: 7 };
    assert!(storage::save_project(&path, &invalid).is_err());
    assert_eq!(storage::load_project(&path).unwrap(), project);
    fs::write(dir.path().join("corrupt.json"), b"{").unwrap();
    assert!(storage::load_project(&dir.path().join("corrupt.json")).is_err());

    let key = Shortcut {
        ctrl: true,
        shift: false,
        alt: true,
        win: false,
        key: "F12".into(),
    };
    let settings = Settings {
        recorder: Recorder::Obs,
        start: Some(key.clone()),
        stop: Some(key.clone()),
        ..Settings::default()
    };
    let path = dir.path().join("settings.json");
    storage::save_settings(&path, &settings).unwrap();
    let restored = storage::load_settings(&path).unwrap();
    assert_eq!(restored.recording_shortcut(true).unwrap(), key);
    assert_eq!(restored.recording_shortcut(false).unwrap(), key);
    assert_eq!(key.virtual_key().unwrap(), 0x7b);
    let invalid = Settings {
        start: Some(Shortcut {
            key: "Delete".into(),
            ..key
        }),
        ..restored
    };
    assert!(storage::save_settings(&path, &invalid).is_err());
    assert_eq!(storage::load_settings(&path).unwrap().start, settings.start);
}

#[test]
fn imports_legacy_numbers_and_custom_camera_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("28.timeline");
    fs::write(
        &path,
        br#"{"SessionID":28,"Nodes":[
        {"Enabled":false,"Frame":400,"NodeType":1,"DriverNumber":0,"CameraName":null},
        {"Enabled":true,"Frame":510,"NodeType":0,"DriverNumber":2007,"CameraName":"Custom TV"}
    ]}"#,
    )
    .unwrap();
    let project = storage::import_legacy(&path).unwrap();
    assert_eq!(project.session_id, Some(28));
    assert_eq!(project.skip_destination(400), Some(510));
    assert_eq!(
        project.nodes[&510].event,
        Event::Cut {
            car: 2007,
            target: Target::Camera("Custom TV".into())
        }
    );
}

fn wait(worker: &Worker, test: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = worker.status();
        if test(&status) {
            return status;
        }
        assert!(Instant::now() < deadline, "last worker state: {status:?}");
        thread::sleep(Duration::from_millis(8));
    }
}

#[test]
fn worker_previews_skips_cuts_records_and_restores_simulator_ui() {
    let worker = Worker::spawn(true).unwrap();
    wait(&worker, |status| status.snapshot.is_some());
    worker
        .send(Intent::PreviewNode {
            frame: 20,
            cut: Some((27, "Chase".into())),
        })
        .unwrap();
    wait(&worker, |status| {
        status
            .snapshot
            .as_ref()
            .is_some_and(|s| s.frame == 20 && s.car == Some(1) && s.camera == Some(2))
    });

    let mut project = Project::default();
    project.nodes.insert(
        26,
        Node {
            enabled: true,
            event: Event::Skip,
        },
    );
    project.nodes.insert(300, cut("Cockpit"));
    let settings = Settings {
        recorder: Recorder::InSim,
        ..Settings::default()
    };
    worker
        .send(Intent::Start {
            project,
            settings,
            record: true,
        })
        .unwrap();
    wait(&worker, |status| {
        status
            .snapshot
            .as_ref()
            .is_some_and(|s| s.native_active && s.camera_state == Some(8))
    });
    let after = wait(&worker, |status| {
        status.snapshot.as_ref().is_some_and(|s| {
            s.frame >= 300
                && s.speed == Speed::PAUSE
                && !s.native_active
                && s.camera_state == Some(0)
        }) && !status.running
            && status.recording.is_none()
    });
    let snap = after.snapshot.unwrap();
    assert_eq!((snap.car, snap.camera), (Some(0), Some(3)));
    assert!(after.error.is_none());
}

#[test]
fn worker_reports_invalid_recording_and_recovers_without_starting_transport() {
    let worker = Worker::spawn(true).unwrap();
    wait(&worker, |status| status.snapshot.is_some());
    worker
        .send(Intent::Start {
            project: Project::demo(),
            settings: Settings::default(),
            record: true,
        })
        .unwrap();
    let status = wait(&worker, |status| status.error.is_some());
    assert!(!status.running);
    assert_eq!(status.snapshot.unwrap().speed, Speed::PAUSE);
    let settings = Settings {
        recorder: Recorder::Obs,
        ..Settings::default()
    };
    worker
        .send(Intent::Start {
            project: Project::demo(),
            settings,
            record: true,
        })
        .unwrap();
    wait(&worker, |status| {
        status.running && status.recording == Some("Simulated recording") && status.error.is_none()
    });
    worker.send(Intent::Stop).unwrap();
    wait(&worker, |status| {
        !status.running && status.recording.is_none()
    });
}
