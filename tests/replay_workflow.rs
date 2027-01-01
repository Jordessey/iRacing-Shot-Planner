use iracing_shot_planner::{
    backend::{Command, Search, Speed},
    domain::{
        CameraOrder, DriverFocus, Event, Group, Interval, Node, ObsSettings, Project, Recorder,
        Settings, Shortcut, Target,
    },
    engine::{Effect, Engine},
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
            car: DriverFocus::Car(12),
            target: Target::Camera(camera.into()),
        },
    }
}

fn command(camera: &str) -> Effect {
    Effect::Replay(Command::Cut {
        car: DriverFocus::Car(12),
        camera: camera.into(),
    })
}

fn group_project(interval: Interval) -> Project {
    let mut project = Project::default();
    project.groups.insert(
        "rotation".into(),
        Group {
            cameras: ["Trackside", "Chase", "Cockpit"].map(str::to_owned).into(),
            interval,
            order: CameraOrder::Sequential,
            switch_delay: true,
        },
    );
    project.nodes.insert(
        0,
        Node {
            enabled: true,
            event: Event::Cut {
                car: DriverFocus::Car(12),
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
    assert!(engine.tick(9, Speed::PLAY, now).unwrap().is_empty());
    let step = engine.tick(35, Speed::PLAY, now).unwrap();
    assert_eq!(step, [command("Chase"), command("Trackside")]);
    assert!(engine.tick(35, Speed::PLAY, now).unwrap().is_empty());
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
        engine.tick(26, Speed::PLAY, now).unwrap(),
        [Command::Speed(Speed::PAUSE), Command::Seek(90)].map(Effect::Replay)
    );
    for (frame, speed) in [(26, Speed::PAUSE), (90, Speed::PLAY), (89, Speed::PAUSE)] {
        assert!(
            engine
                .tick(frame, speed, now + Duration::from_secs(1))
                .unwrap()
                .is_empty()
        );
    }
    let result = engine
        .tick(90, Speed::PAUSE, now + Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        result,
        [
            command("Chase"),
            Effect::Replay(Command::Speed(Speed::PLAY))
        ]
    );
    assert!(!engine.waiting_for_seek());
    assert!(
        engine
            .tick(110, Speed::PLAY, now + Duration::from_secs(3))
            .unwrap()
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
        engine.tick(25, Speed::PLAY, now).unwrap(),
        [command("Chase")]
    );
    assert_eq!(
        engine.tick(30, Speed::PLAY, now).unwrap(),
        [command("Cockpit")]
    );
}

#[test]
fn fixed_sixty_second_rotation_wraps_and_a_timeline_cut_wins_at_the_same_frame() {
    let now = Instant::now();
    let mut project = group_project(Interval::Fixed { seconds: 60 });
    project.nodes.insert(14400, cut("Helicopter"));
    let mut engine = Engine::new(project, 0, 42).unwrap();
    for (frame, expected) in [
        (0, "Trackside"),
        (3600, "Chase"),
        (7200, "Cockpit"),
        (10800, "Trackside"),
        (14400, "Helicopter"),
    ] {
        assert_eq!(
            engine.tick(frame, Speed::PLAY, now).unwrap(),
            [command(expected)]
        );
    }
    assert!(engine.rotation().is_none());
}

#[test]
fn random_rotation_uses_replay_time_and_resamples_between_configured_bounds() {
    let now = Instant::now();
    let mut engine = Engine::new(
        group_project(Interval::Random {
            min_seconds: 15,
            max_seconds: 90,
        }),
        0,
        3,
    )
    .unwrap();
    let mut delays = Vec::new();
    let mut previous = 0;
    let expected = ["Trackside", "Chase", "Cockpit"];
    engine.tick(0, Speed::PLAY, now).unwrap();
    for frame in 1..=70_000 {
        assert!(
            engine
                .tick(frame, Speed::PAUSE, now + Duration::from_secs(120))
                .unwrap()
                .is_empty()
        );
        let step = engine
            .tick(frame, Speed::PLAY, now + Duration::from_secs(120))
            .unwrap();
        if !step.is_empty() {
            let delay = frame - previous;
            assert!((900..=5400).contains(&delay));
            delays.push(delay);
            assert_eq!(step, [command(expected[delays.len() % 3])]);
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
        .map(|frame| engine.tick(frame, Speed::PLAY, now).unwrap().len())
        .sum::<usize>();
    assert_eq!(sent, 6000);
}

#[test]
fn project_and_hotkeys_round_trip_and_invalid_updates_keep_prior_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions/42.shotplan.json");
    let mut project = group_project(Interval::Random {
        min_seconds: 15,
        max_seconds: 90,
    });
    project.session_id = Some(42);
    storage::save_project(&path, &project).unwrap();
    assert_eq!(storage::load_project(&path).unwrap(), project);
    let mut invalid = project.clone();
    invalid.groups.get_mut("rotation").unwrap().interval = Interval::Fixed { seconds: 61 };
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
        recorder: Recorder::ShadowPlay,
        shadowplay_start: Some(key.clone()),
        shadowplay_stop: Some(key.clone()),
        ..Settings::default()
    };
    let path = dir.path().join("settings.json");
    storage::save_settings(&path, &settings).unwrap();
    let restored = storage::load_settings(&path).unwrap();
    assert_eq!(restored.recording_shortcut(true).unwrap(), &key);
    assert_eq!(restored.recording_shortcut(false).unwrap(), &key);
    assert_eq!(key.virtual_key().unwrap(), 0x7b);
    let invalid = Settings {
        shadowplay_start: Some(Shortcut {
            key: "Delete".into(),
            ..key
        }),
        ..restored
    };
    assert!(storage::save_settings(&path, &invalid).is_err());
    assert_eq!(
        storage::load_settings(&path).unwrap().shadowplay_start,
        settings.shadowplay_start
    );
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
            car: DriverFocus::Car(2007),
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
            cut: Some((DriverFocus::Car(27), "Chase".into())),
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
    project.nodes.insert(21, action(Event::StartRecording));
    project.nodes.insert(300, cut("Cockpit"));
    project.nodes.insert(320, action(Event::StopRecording));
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
        status
            .snapshot
            .as_ref()
            .is_some_and(|s| s.frame > 320 && s.speed == Speed::PLAY && !s.native_active)
            && status.running
            && status.recording.is_none()
    });
    worker.send(Intent::Stop).unwrap();
    wait(&worker, |status| {
        !status.running
            && status
                .snapshot
                .as_ref()
                .is_some_and(|s| s.camera_state == Some(0))
    });
    let snap = after.snapshot.unwrap();
    assert_eq!((snap.car, snap.camera), (Some(0), Some(3)));
    assert!(after.error.is_none());
}

#[test]
fn incident_navigation_and_dynamic_cut_preview_work_in_demo() {
    let worker = Worker::spawn(true).unwrap();
    wait(&worker, |status| status.snapshot.is_some());
    for (search, frame) in [
        (Search::NextIncident, 1_080),
        (Search::NextIncident, 2_760),
        (Search::PreviousIncident, 1_080),
    ] {
        worker
            .send(Intent::Transport(Command::Search(search)))
            .unwrap();
        wait(&worker, |status| {
            status
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.frame == frame)
        });
    }
    worker
        .send(Intent::PreviewNode {
            frame: 2_760,
            cut: Some((DriverFocus::Crashes, "Chase".into())),
        })
        .unwrap();
    wait(&worker, |status| {
        !status.waiting
            && status.snapshot.as_ref().is_some_and(|snap| {
                snap.frame == 2_760 && snap.car == Some(3) && snap.camera == Some(2)
            })
    });
}

#[test]
fn dynamic_focus_round_trips_and_survives_group_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dynamic.shotplan.json");
    let now = Instant::now();
    for focus in DriverFocus::DYNAMIC {
        let mut project = group_project(Interval::DEFAULT_FIXED);
        project.nodes.get_mut(&0).unwrap().event = Event::Cut {
            car: focus,
            target: Target::Group("rotation".into()),
        };
        storage::save_project(&path, &project).unwrap();
        let loaded = storage::load_project(&path).unwrap();
        assert_eq!(loaded, project);
        let mut engine = Engine::new(loaded, 0, 0).unwrap();
        for (frame, camera) in [(0, "Trackside"), (300, "Chase")] {
            assert_eq!(
                engine.tick(frame, Speed::PLAY, now).unwrap(),
                [Effect::Replay(Command::Cut {
                    car: focus,
                    camera: camera.into()
                }),]
            );
        }
    }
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
    let mut project = Project::demo();
    project.nodes.insert(1, action(Event::StartRecording));
    worker
        .send(Intent::Start {
            project,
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

fn action(event: Event) -> Node {
    Node {
        enabled: true,
        event,
    }
}

#[test]
fn jump_lands_on_recording_action_and_keeps_effect_order() {
    let mut project = Project::default();
    project.nodes.insert(4, action(Event::Skip));
    project.nodes.insert(40, action(Event::StartRecording));
    project.nodes.insert(46, cut("Chase"));
    project.nodes.insert(47, action(Event::StopRecording));
    assert_eq!(project.skip_destination(4), Some(40));
    let now = Instant::now();
    let mut engine = Engine::new(project, 0, 0).unwrap();
    assert_eq!(
        engine.tick(4, Speed::PLAY, now).unwrap(),
        [Command::Speed(Speed::PAUSE), Command::Seek(40)].map(Effect::Replay)
    );
    assert_eq!(
        engine.tick(40, Speed::PAUSE, now).unwrap(),
        [
            Effect::Recording(true),
            Effect::Replay(Command::Speed(Speed::PLAY))
        ]
    );
    assert_eq!(
        engine.tick(48, Speed::PLAY, now).unwrap(),
        [command("Chase"), Effect::Recording(false)]
    );
}

#[test]
fn random_camera_order_uses_fixed_interval_without_immediate_repeats() {
    let mut project = group_project(Interval::Fixed { seconds: 5 });
    let group = project.groups.get_mut("rotation").unwrap();
    group.order = CameraOrder::Random;
    group.cameras.push("Helicopter".into());
    let seq = group.cameras.clone();
    let mut engine = Engine::new(project, 0, 42).unwrap();
    let now = Instant::now();
    let mut previous = None;
    let mut members = std::collections::BTreeSet::new();
    for index in 0..30 {
        let effects = engine.tick(index * 300, Speed::PLAY, now).unwrap();
        let [Effect::Replay(Command::Cut { camera, .. })] = effects.as_slice() else {
            panic!("Expected one camera change, got {effects:?}");
        };
        assert!(seq.contains(camera));
        assert_ne!(previous.as_ref(), Some(camera));
        members.insert(camera.clone());
        previous = Some(camera.clone());
    }
    assert_eq!(members.len(), 4);
}

#[test]
fn one_group_cycles_all_four_cameras_when_replay_transport_starts() {
    let worker = Worker::spawn(true).unwrap();
    wait(&worker, |status| status.snapshot.is_some());
    let mut project = group_project(Interval::Fixed { seconds: 5 });
    project
        .groups
        .get_mut("rotation")
        .unwrap()
        .cameras
        .push("Helicopter".into());
    project.nodes.insert(1, action(Event::StartRecording));
    worker
        .send(Intent::SetPreview {
            project,
            settings: Settings::default(),
        })
        .unwrap();
    worker
        .send(Intent::Transport(Command::Speed(Speed {
            value: 8,
            slow: false,
        })))
        .unwrap();
    for camera in [1, 2, 3, 4, 1] {
        wait(&worker, |status| {
            status.running
                && status
                    .snapshot
                    .as_ref()
                    .is_some_and(|snap| snap.camera == Some(camera))
        });
        assert!(
            worker.status().recording.is_none(),
            "Preview must ignore capture actions"
        );
    }
}

#[test]
fn shadowplay_f22_binding_survives_saving_and_stays_separate_from_obs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut settings = Settings {
        recorder: Recorder::ShadowPlay,
        ..Settings::default()
    };
    let (start, stop) = settings.shortcut_bindings().unwrap();
    let binding = Shortcut {
        ctrl: false,
        shift: false,
        alt: false,
        win: false,
        key: "F22".into(),
    };
    *start = Some(binding.clone());
    *stop = Some(binding);
    storage::save_settings(&path, &settings).unwrap();
    let mut restored = storage::load_settings(&path).unwrap();
    assert_eq!(
        restored
            .recording_shortcut(true)
            .unwrap()
            .virtual_key()
            .unwrap(),
        0x85
    );
    assert_eq!(restored.recording_shortcut(false).unwrap().label(), "F22");
    restored.recorder = Recorder::Obs;
    assert!(restored.recording_shortcut(true).is_err());
    assert!(restored.shortcut_bindings().is_none());
}

#[test]
fn v010_project_without_camera_order_and_old_settings_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let project_path = dir.path().join("v010.shotplan.json");
    let mut old = serde_json::to_value(Project::demo()).unwrap();
    let groups = old["groups"].as_object_mut().unwrap();
    for group in groups.values_mut() {
        group.as_object_mut().unwrap().remove("order");
        group["interval"] = serde_json::json!({"mode":"fixed","seconds":4});
    }
    fs::write(&project_path, old.to_string()).unwrap();
    let project = storage::load_project(&project_path).unwrap();
    assert_eq!(
        project.groups["Broadcast rotation"].order,
        CameraOrder::Sequential
    );
    assert_eq!(project.skip_destination(1_680), Some(2_460));
    assert_eq!(
        project.groups["Broadcast rotation"].interval,
        Interval::DEFAULT_FIXED
    );
    old["groups"]["Broadcast rotation"]["interval"] = serde_json::json!({"mode":"random"});
    fs::write(&project_path, old.to_string()).unwrap();
    assert_eq!(
        storage::load_project(&project_path).unwrap().groups["Broadcast rotation"].interval,
        Interval::Random {
            min_seconds: 5,
            max_seconds: 6
        }
    );

    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"recorder":"shadow_play","stop_on_final":true}"#,
    )
    .unwrap();
    let config = storage::load_settings(&settings_path).unwrap();
    assert_eq!(config.recording_shortcut(true).unwrap().label(), "Alt+F9");
}

#[test]
fn obs_settings_migrate_from_hotkeys_and_save_the_port_without_the_password() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(
        &path,
        r#"{"recorder":"obs","start":{"key":"R"},"stop":{"key":"R"}}"#,
    )
    .unwrap();
    let mut settings = storage::load_settings(&path).unwrap();
    assert_eq!(settings.recorder, Recorder::Obs);
    assert_eq!(settings.obs.port, 4455);
    assert!(settings.shortcut_bindings().is_none());
    settings.obs = ObsSettings {
        port: 4567,
        password: "fixture-only".into(),
    };
    storage::save_settings(&path, &settings).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("fixture-only") && !text.contains("password"));
    let loaded = storage::load_settings(&path).unwrap();
    assert_eq!(loaded.obs.port, 4567);
    assert!(loaded.obs.password.is_empty());
    assert!(!format!("{settings:?}").contains("fixture-only"));
}

#[test]
fn camera_interval_rejects_out_of_range_values_and_inverted_bounds() {
    for invalid in [
        Interval::Fixed { seconds: 4 },
        Interval::Fixed { seconds: 61 },
        Interval::Random {
            min_seconds: 4,
            max_seconds: 90,
        },
        Interval::Random {
            min_seconds: 15,
            max_seconds: 121,
        },
        Interval::Random {
            min_seconds: 90,
            max_seconds: 15,
        },
    ] {
        assert!(Engine::new(group_project(invalid), 0, 42).is_err());
    }
    let now = Instant::now();
    let mut engine = Engine::new(
        group_project(Interval::Random {
            min_seconds: 120,
            max_seconds: 120,
        }),
        0,
        42,
    )
    .unwrap();
    assert_eq!(
        engine.tick(0, Speed::PLAY, now).unwrap(),
        [command("Trackside")]
    );
    assert!(engine.tick(7199, Speed::PLAY, now).unwrap().is_empty());
    assert_eq!(
        engine.tick(7200, Speed::PLAY, now).unwrap(),
        [command("Chase")]
    );
}
