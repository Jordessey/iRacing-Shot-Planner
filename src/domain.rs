//! Persistent replay projects and settings shared by the editor and sequencer.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Frame = u32;
pub const REPLAY_FPS: u32 = 60;
pub const MAX_FRAME: Frame = i32::MAX as Frame;
pub const PROJECT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "snake_case")]
pub enum Target {
    Camera(String),
    Group(String),
}

impl Target {
    pub fn label(&self) -> &str {
        match self {
            Self::Camera(name) | Self::Group(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverFocus {
    MostExciting,
    Crashes,
    Leader,
    // Preserve the existing numeric `car` value in project files.
    #[serde(untagged)]
    Car(u16),
}

impl DriverFocus {
    pub const DYNAMIC: [Self; 3] = [Self::MostExciting, Self::Crashes, Self::Leader];

    pub fn label(self) -> &'static str {
        match self {
            Self::MostExciting => "Most Exciting",
            Self::Crashes => "Crashes",
            Self::Leader => "Leader",
            Self::Car(_) => "Car number",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Cut { car: DriverFocus, target: Target },
    Skip,
    StartRecording,
    StopRecording,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub enabled: bool,
    #[serde(flatten)]
    pub event: Event,
}

pub const MIN_CAMERA_INTERVAL: u8 = 5;
pub const MAX_FIXED_CAMERA_INTERVAL: u8 = 60;
pub const MAX_RANDOM_CAMERA_INTERVAL: u8 = 120;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Interval {
    Fixed {
        seconds: u8,
    },
    Random {
        #[serde(default = "default_random_min")]
        min_seconds: u8,
        #[serde(default = "default_random_max")]
        max_seconds: u8,
    },
}

const fn default_random_min() -> u8 {
    MIN_CAMERA_INTERVAL
}
const fn default_random_max() -> u8 {
    6
}

impl Interval {
    pub const DEFAULT_FIXED: Self = Self::Fixed {
        seconds: MIN_CAMERA_INTERVAL,
    };
    pub const DEFAULT_RANDOM: Self = Self::Random {
        min_seconds: default_random_min(),
        max_seconds: default_random_max(),
    };

    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::Fixed { seconds }
                if !(MIN_CAMERA_INTERVAL..=MAX_FIXED_CAMERA_INTERVAL).contains(&seconds) =>
            {
                Err(format!(
                    "Fixed interval must be {MIN_CAMERA_INTERVAL}–{MAX_FIXED_CAMERA_INTERVAL} seconds"
                ))
            }
            Self::Random {
                min_seconds,
                max_seconds,
            } if !(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL).contains(&min_seconds)
                || !(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL).contains(&max_seconds) =>
            {
                Err(format!(
                    "Random interval bounds must be {MIN_CAMERA_INTERVAL}–{MAX_RANDOM_CAMERA_INTERVAL} seconds"
                ))
            }
            Self::Random {
                min_seconds,
                max_seconds,
            } if min_seconds > max_seconds => {
                Err("Random minimum interval must be at most the maximum".into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraOrder {
    #[default]
    Sequential,
    Random,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub cameras: Vec<String>,
    pub interval: Interval,
    #[serde(default)]
    pub order: CameraOrder,
    #[serde(default = "default_switch_delay")]
    pub switch_delay: bool,
}

fn default_switch_delay() -> bool {
    true
}

pub fn validate_camera_groups(groups: &BTreeMap<String, Group>) -> Result<(), String> {
    for (name, group) in groups {
        if name.trim().is_empty()
            || group.cameras.is_empty()
            || group.cameras.iter().any(|name| name.trim().is_empty())
        {
            return Err(format!("Group ‘{name}’ needs a name and camera members"));
        }
        group
            .interval
            .validate()
            .map_err(|error| format!("Group ‘{name}’: {error}"))?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub title: String,
    pub session_id: Option<u64>,
    pub nodes: BTreeMap<Frame, Node>,
    pub groups: BTreeMap<String, Group>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            version: PROJECT_VERSION,
            title: "Untitled replay".into(),
            session_id: None,
            nodes: BTreeMap::new(),
            groups: BTreeMap::new(),
        }
    }
}

impl Project {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != PROJECT_VERSION {
            return Err(format!("Unsupported project version {}", self.version));
        }
        validate_camera_groups(&self.groups)?;
        for (&frame, node) in &self.nodes {
            if frame > MAX_FRAME {
                return Err(format!("Frame {frame} exceeds the SDK frame range"));
            }
            if let Event::Cut { car, target } = &node.event {
                if matches!(car, DriverFocus::Car(number) if *number > i16::MAX as u16)
                    || target.label().trim().is_empty()
                {
                    return Err(format!("Invalid car or camera at frame {frame}"));
                }
                if let Target::Group(name) = target
                    && !self.groups.contains_key(name)
                {
                    return Err(format!("Frame {frame} references missing group ‘{name}’"));
                }
            }
        }
        Ok(())
    }

    pub fn skip_destination(&self, frame: Frame) -> Option<Frame> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.nodes
            .range((Excluded(frame), Unbounded))
            .find_map(|(&frame, node)| (node.enabled && node.event != Event::Skip).then_some(frame))
    }

    pub fn demo() -> Self {
        let mut project = Self {
            title: "Sunset Sprint".into(),
            ..Self::default()
        };
        project.groups.insert(
            "Broadcast rotation".into(),
            Group {
                cameras: ["Trackside", "Chase", "Cockpit"].map(str::to_owned).into(),
                interval: Interval::DEFAULT_FIXED,
                order: CameraOrder::Sequential,
                switch_delay: true,
            },
        );
        for (frame, event) in [
            (
                0,
                Event::Cut {
                    car: DriverFocus::Car(12),
                    target: Target::Camera("Trackside".into()),
                },
            ),
            (
                360,
                Event::Cut {
                    car: DriverFocus::Car(27),
                    target: Target::Group("Broadcast rotation".into()),
                },
            ),
            (1_680, Event::Skip),
            (
                2_460,
                Event::Cut {
                    car: DriverFocus::Car(54),
                    target: Target::Camera("Helicopter".into()),
                },
            ),
            (
                3_120,
                Event::Cut {
                    car: DriverFocus::Car(12),
                    target: Target::Camera("Chase".into()),
                },
            ),
        ] {
            project.nodes.insert(
                frame,
                Node {
                    enabled: true,
                    event,
                },
            );
        }
        project
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recorder {
    #[default]
    None,
    InSim,
    Obs,
    ShadowPlay,
}

impl Recorder {
    pub const ALL: [Self; 4] = [Self::None, Self::InSim, Self::Obs, Self::ShadowPlay];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::InSim => "iRacing capture",
            Self::Obs => "OBS Studio",
            Self::ShadowPlay => "NVIDIA ShadowPlay",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    pub key: String,
}

impl Shortcut {
    pub fn virtual_key(&self) -> Result<u16, String> {
        let key = self.key.as_bytes();
        if key.len() == 1 && (key[0].is_ascii_uppercase() || key[0].is_ascii_digit()) {
            return Ok(u16::from(key[0]));
        }
        if let Some(n) = self
            .key
            .strip_prefix('F')
            .and_then(|v| v.parse::<u16>().ok())
            && (1..=24).contains(&n)
        {
            return Ok(0x6f + n);
        }
        match self.key.as_str() {
            "Space" => Ok(0x20),
            "Insert" => Ok(0x2d),
            "Delete" => Ok(0x2e),
            "Home" => Ok(0x24),
            "End" => Ok(0x23),
            "PageUp" => Ok(0x21),
            "PageDown" => Ok(0x22),
            "Up" => Ok(0x26),
            "Down" => Ok(0x28),
            "Left" => Ok(0x25),
            "Right" => Ok(0x27),
            _ => Err(format!("Unsupported shortcut key ‘{}’", self.key)),
        }
    }

    pub fn validate_assignment(&self) -> Result<(), String> {
        self.virtual_key()?;
        let plain = !self.ctrl && !self.shift && !self.alt && !self.win;
        if (plain && matches!(self.key.as_str(), "Space" | "Left" | "Right"))
            || (self.ctrl && !self.shift && !self.alt && !self.win && self.key == "S")
            || (self.alt && self.key == "F4")
            || (self.ctrl && self.alt && self.key == "Delete")
        {
            return Err(format!(
                "{} conflicts with an editor or Windows shortcut",
                self.label()
            ));
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        let mut parts = Vec::with_capacity(5);
        for (pressed, name) in [
            (self.ctrl, "Ctrl"),
            (self.shift, "Shift"),
            (self.alt, "Alt"),
            (self.win, "Win"),
        ] {
            if pressed {
                parts.push(name);
            }
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsSettings {
    pub port: u16,
    #[serde(skip)]
    pub password: String,
}

impl Default for ObsSettings {
    fn default() -> Self {
        Self {
            port: 4455,
            password: String::new(),
        }
    }
}

impl std::fmt::Debug for ObsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsSettings")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub recorder: Recorder,
    pub obs: ObsSettings,
    pub shadowplay_start: Option<Shortcut>,
    pub shadowplay_stop: Option<Shortcut>,
    pub native_start: Option<Shortcut>,
    pub native_stop: Option<Shortcut>,
    pub native_hotkeys: bool,
    pub hide_ui_playback: bool,
    pub hide_ui_recording: bool,
    pub show_inactive: bool,
    pub sort_by_position: bool,
    pub always_on_top: bool,
    pub show_ruler: bool,
    pub show_capture: bool,
    pub show_search: bool,
    pub window_size: [f32; 2],
}

impl Default for Settings {
    fn default() -> Self {
        let shadowplay = Shortcut {
            ctrl: false,
            shift: false,
            alt: true,
            win: false,
            key: "F9".into(),
        };
        Self {
            recorder: Recorder::None,
            obs: ObsSettings::default(),
            shadowplay_start: Some(shadowplay.clone()),
            shadowplay_stop: Some(shadowplay),
            native_start: None,
            native_stop: None,
            native_hotkeys: false,
            hide_ui_playback: true,
            hide_ui_recording: true,
            show_inactive: false,
            sort_by_position: false,
            always_on_top: false,
            show_ruler: true,
            show_capture: true,
            show_search: true,
            window_size: [1120.0, 760.0],
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.obs.port == 0 {
            return Err("OBS WebSocket port must be between 1 and 65535".into());
        }
        for shortcut in [
            &self.shadowplay_start,
            &self.shadowplay_stop,
            &self.native_start,
            &self.native_stop,
        ]
        .into_iter()
        .flatten()
        {
            shortcut.validate_assignment()?;
        }
        if self
            .window_size
            .iter()
            .any(|size| !size.is_finite() || *size < 300.0 || *size > 8192.0)
        {
            return Err("Invalid window size".into());
        }
        Ok(())
    }

    pub fn shortcut_bindings(&mut self) -> Option<(&mut Option<Shortcut>, &mut Option<Shortcut>)> {
        match self.recorder {
            Recorder::ShadowPlay => Some((&mut self.shadowplay_start, &mut self.shadowplay_stop)),
            Recorder::InSim if self.native_hotkeys => {
                Some((&mut self.native_start, &mut self.native_stop))
            }
            _ => None,
        }
    }

    pub fn recording_shortcut(&self, start: bool) -> Result<&Shortcut, String> {
        let (on, off) = match self.recorder {
            Recorder::ShadowPlay => (&self.shadowplay_start, &self.shadowplay_stop),
            Recorder::InSim if self.native_hotkeys => (&self.native_start, &self.native_stop),
            _ => return Err("The selected recorder uses no shortcut".into()),
        };
        (if start { on } else { off }).as_ref().ok_or_else(|| {
            format!(
                "Set the {} {} shortcut in Settings",
                self.recorder.label(),
                if start { "start" } else { "stop" }
            )
        })
    }
}
