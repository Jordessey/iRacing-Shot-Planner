//! Replay and capture interfaces. The demo drives the same commands as Windows.
use crate::domain::{DriverFocus, Frame, MAX_FRAME, REPLAY_FPS, Recorder, Settings, Shortcut};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(any(test, windows))]
mod session_info;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::WindowsReplay;

#[derive(Clone, Debug)]
pub struct Driver {
    pub index: usize,
    pub raw_number: u16,
    pub number: String,
    pub name: String,
    pub car_model: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub number: u16,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: Option<u64>,
    pub name: String,
    pub replay: bool,
    pub player_car_model: Option<String>,
    pub drivers: Vec<Driver>,
    pub cameras: Vec<Camera>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Speed {
    pub value: i16,
    pub slow: bool,
}

impl Speed {
    pub const PAUSE: Self = Self {
        value: 0,
        slow: false,
    };
    pub const PLAY: Self = Self {
        value: 1,
        slow: false,
    };
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub session: Arc<Session>,
    pub frame: Frame,
    pub end: Option<Frame>,
    pub speed: Speed,
    pub car: Option<usize>,
    pub camera: Option<u16>,
    pub sub_camera: Option<u16>,
    pub camera_state: Option<u16>,
    pub active_drivers: u64,
    pub positions: [i32; 64],
    pub session_number: i32,
    pub native_available: bool,
    pub native_active: bool,
}

impl Snapshot {
    pub fn project_car_model(&self) -> Option<&str> {
        self.session
            .player_car_model
            .as_deref()
            .or_else(|| self.focused_driver()?.car_model.as_deref())
    }

    pub fn focused_driver(&self) -> Option<&Driver> {
        let index = self.car?;
        self.session
            .drivers
            .iter()
            .find(|driver| driver.index == index)
    }

    pub fn driver_active(&self, index: usize) -> bool {
        index < u64::BITS as usize && self.active_drivers & (1 << index) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    PreviousSession,
    NextSession,
    PreviousLap,
    NextLap,
    PreviousIncident,
    NextIncident,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Speed(Speed),
    Seek(Frame),
    Search(Search),
    Cut { car: DriverFocus, camera: String },
    SwitchDriver(u16),
    SwitchCamera(u16),
    UiHidden(bool),
    NativeCapture(bool),
    Screenshot,
}

pub trait Replay: Send {
    fn poll(&mut self, now: Instant) -> Result<Option<Snapshot>, String>;
    fn send(&mut self, command: &Command) -> Result<(), String>;
    fn external_ready(&mut self, recorder: Recorder) -> Result<(), String>;
    fn external_capture(&mut self, shortcut: &Shortcut) -> Result<(), String>;

    fn focus_simulator(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn recording_ready(&mut self, config: &Settings, snapshot: &Snapshot) -> Result<(), String> {
        match config.recorder {
            Recorder::Obs => Err("OBS uses the WebSocket recorder".into()),
            Recorder::None => Err("Choose a recording method in Settings".into()),
            Recorder::InSim if !snapshot.native_available => {
                Err("Enable video and screen capture in iRacing and restart the simulator".into())
            }
            Recorder::InSim if snapshot.native_active => Err("iRacing is already recording".into()),
            Recorder::InSim if config.native_hotkeys => {
                config.recording_shortcut(true)?.virtual_key()?;
                config.recording_shortcut(false)?.virtual_key()?;
                Ok(())
            }
            Recorder::InSim => Ok(()),
            recorder => {
                config.recording_shortcut(true)?.virtual_key()?;
                config.recording_shortcut(false)?.virtual_key()?;
                self.external_ready(recorder)
            }
        }
    }
}

pub struct Demo {
    snapshot: Snapshot,
    last: Option<Instant>,
    fraction: f64,
    external_active: bool,
}

// Replay frame and affected driver index for the demo's two incidents.
const DEMO_INCIDENTS: [(Frame, usize); 2] = [(1_080, 2), (2_760, 3)];
const DEMO_END: Frame = 4_320;

impl Default for Demo {
    fn default() -> Self {
        let drivers = [
            (12, "Maya Chen"),
            (27, "Theo Martin"),
            (54, "Alex Rivera"),
            (8, "Sam Bennett"),
            (33, "Morgan Ellis"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (raw_number, name))| Driver {
            index,
            raw_number,
            number: raw_number.to_string(),
            name: name.into(),
            car_model: Some("Demo Formula".into()),
        })
        .collect();
        let cameras = ["Trackside", "Chase", "Cockpit", "Helicopter", "Pit Lane"]
            .into_iter()
            .zip(1..)
            .map(|(name, number)| Camera {
                number,
                name: name.into(),
            })
            .collect();
        let mut positions = [0; 64];
        positions[..4].copy_from_slice(&[1, 2, 3, 4]);
        Self {
            snapshot: Snapshot {
                session: Arc::new(Session {
                    id: None,
                    name: "Sunset Sprint • Demo replay".into(),
                    replay: true,
                    player_car_model: None,
                    drivers,
                    cameras,
                }),
                frame: 0,
                end: Some(DEMO_END),
                speed: Speed::PAUSE,
                car: Some(0),
                camera: Some(1),
                sub_camera: None,
                camera_state: Some(0),
                active_drivers: 0b1111,
                positions,
                session_number: 0,
                native_available: true,
                native_active: false,
            },
            last: None,
            fraction: 0.0,
            external_active: false,
        }
    }
}

impl Replay for Demo {
    fn poll(&mut self, now: Instant) -> Result<Option<Snapshot>, String> {
        let elapsed = self
            .last
            .replace(now)
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        let speed = self.snapshot.speed;
        let rate = if speed.slow {
            f64::from(speed.value.signum()) / f64::from(speed.value.abs().max(1))
        } else {
            f64::from(speed.value)
        };
        if speed.value != 0 {
            let advance = elapsed.as_secs_f64() * f64::from(REPLAY_FPS) * rate + self.fraction;
            self.fraction = advance.fract();
            let frame = i64::from(self.snapshot.frame) + advance.trunc() as i64;
            self.snapshot.frame = frame.clamp(0, i64::from(DEMO_END)) as Frame;
            if frame < 0 || frame >= i64::from(DEMO_END) {
                self.snapshot.speed = Speed::PAUSE;
            }
        }
        Ok(Some(self.snapshot.clone()))
    }

    fn send(&mut self, command: &Command) -> Result<(), String> {
        match command {
            Command::Speed(speed) => {
                self.snapshot.speed = *speed;
                self.fraction = 0.0;
            }
            Command::Seek(frame) => {
                self.snapshot.frame = (*frame).min(DEMO_END);
                self.fraction = 0.0;
            }
            Command::Search(search) => {
                let (stride, forward) = match search {
                    Search::PreviousLap => (720, false),
                    Search::NextLap => (720, true),
                    Search::PreviousSession => (2160, false),
                    Search::NextSession => (2160, true),
                    Search::PreviousIncident | Search::NextIncident => {
                        let frame = self.snapshot.frame;
                        let target = if *search == Search::NextIncident {
                            DEMO_INCIDENTS.iter().find(|(at, _)| *at > frame)
                        } else {
                            DEMO_INCIDENTS.iter().rfind(|(at, _)| *at < frame)
                        };
                        if let Some(&(at, _)) = target {
                            self.send(&Command::Seek(at))?;
                        }
                        return Ok(());
                    }
                };
                let frame = self.snapshot.frame;
                let section = if forward {
                    frame / stride + 1
                } else {
                    frame.saturating_sub(1) / stride
                };
                self.send(&Command::Seek(section * stride))?;
            }
            Command::Cut { car, camera } => {
                let driver = match car {
                    DriverFocus::Car(number) => {
                        self.snapshot
                            .session
                            .drivers
                            .iter()
                            .find(|driver| driver.raw_number == *number)
                            .ok_or_else(|| format!("Car {number} is unavailable"))?
                            .index
                    }
                    DriverFocus::Leader => 0,
                    DriverFocus::MostExciting => 1,
                    DriverFocus::Crashes => {
                        DEMO_INCIDENTS
                            .into_iter()
                            .min_by_key(|(at, _)| at.abs_diff(self.snapshot.frame))
                            .expect("demo has incidents")
                            .1
                    }
                };
                let camera = self
                    .snapshot
                    .session
                    .cameras
                    .iter()
                    .find(|view| &view.name == camera)
                    .ok_or_else(|| format!("Camera ‘{camera}’ is unavailable"))?;
                self.snapshot.car = Some(driver);
                self.snapshot.camera = Some(camera.number);
            }
            Command::SwitchDriver(number) => {
                let driver = self
                    .snapshot
                    .session
                    .drivers
                    .iter()
                    .find(|driver| driver.raw_number == *number)
                    .ok_or_else(|| format!("Car {number} is unavailable"))?;
                self.snapshot.car = Some(driver.index);
            }
            Command::SwitchCamera(group) => {
                if !self
                    .snapshot
                    .session
                    .cameras
                    .iter()
                    .any(|camera| camera.number == *group)
                {
                    return Err(format!("Camera group {group} is unavailable"));
                }
                self.snapshot.camera = Some(*group);
            }
            Command::UiHidden(hidden) => {
                self.snapshot.camera_state = Some(if *hidden { 8 } else { 0 })
            }
            Command::NativeCapture(start) => self.snapshot.native_active = *start,
            Command::Screenshot => {}
        }
        Ok(())
    }

    fn external_ready(&mut self, _: Recorder) -> Result<(), String> {
        Ok(())
    }

    fn external_capture(&mut self, _: &Shortcut) -> Result<(), String> {
        self.external_active = !self.external_active;
        Ok(())
    }
}

pub fn checked_seek(frame: Frame) -> Result<Command, String> {
    if frame > MAX_FRAME {
        Err("Frame exceeds the supported range".into())
    } else {
        Ok(Command::Seek(frame))
    }
}
