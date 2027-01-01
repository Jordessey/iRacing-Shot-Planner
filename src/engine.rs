//! Deterministic replay-frame sequencing and seek acknowledgement.
use crate::{
    backend::{Command, Speed},
    domain::{
        CameraOrder, DriverFocus, Event, Frame, Group, Interval, Project, REPLAY_FPS, Target,
    },
};
use rand::{Rng, SeedableRng, rngs::SmallRng};
use std::time::{Duration, Instant};

const SEEK_TIMEOUT: Duration = Duration::from_secs(8);
const SUB_CAMERA_CUT_DELAY: Frame = 3 * REPLAY_FPS;

#[derive(Clone, Debug)]
struct Cut {
    car: DriverFocus,
    target: Target,
}

#[derive(Debug)]
enum Action {
    Cut(Cut),
    Skip { destination: usize },
    Recording(bool),
}

#[derive(Debug)]
struct Entry {
    frame: Frame,
    action: Action,
}

#[derive(Debug)]
struct Rotation {
    name: String,
    car: DriverFocus,
    member: usize,
    next_frame: Frame,
    switch_delayed: bool,
}

#[derive(Debug)]
struct Pending {
    destination: usize,
    deadline: Instant,
    resume: Speed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Replay(Command),
    Recording(bool),
}

pub struct Engine {
    project: Project,
    entries: Vec<Entry>,
    next: usize,
    last_frame: Frame,
    initial: Option<(Frame, Cut)>,
    pending: Option<Pending>,
    rotation: Option<Rotation>,
    rng: SmallRng,
    pub active_node: Option<Frame>,
}

impl Engine {
    pub fn new(project: Project, start: Frame, seed: u64) -> Result<Self, String> {
        project.validate()?;
        let mut entries = Vec::new();
        let mut destination = None;
        for (&frame, node) in project.nodes.iter().rev().filter(|(_, node)| node.enabled) {
            match &node.event {
                Event::Cut { car, target } => {
                    destination = Some(entries.len());
                    entries.push(Entry {
                        frame,
                        action: Action::Cut(Cut {
                            car: *car,
                            target: target.clone(),
                        }),
                    });
                }
                Event::StartRecording | Event::StopRecording => {
                    destination = Some(entries.len());
                    entries.push(Entry {
                        frame,
                        action: Action::Recording(node.event == Event::StartRecording),
                    });
                }
                Event::Skip => {
                    if let Some(destination) = destination {
                        entries.push(Entry {
                            frame,
                            action: Action::Skip { destination },
                        });
                    }
                }
            }
        }
        let len = entries.len();
        entries.reverse();
        for entry in &mut entries {
            if let Action::Skip { destination } = &mut entry.action {
                *destination = len - 1 - *destination;
            }
        }
        let next = entries.partition_point(|entry| entry.frame < start);
        let initial = entries[..next]
            .iter()
            .rev()
            .find_map(|entry| match &entry.action {
                Action::Cut(cut) => Some((entry.frame, cut.clone())),
                Action::Skip { .. } | Action::Recording(_) => None,
            });
        Ok(Self {
            project,
            entries,
            next,
            last_frame: start,
            initial,
            pending: None,
            rotation: None,
            rng: SmallRng::seed_from_u64(seed),
            active_node: None,
        })
    }

    pub fn rotation(&self) -> Option<(&str, usize)> {
        self.rotation
            .as_ref()
            .map(|group| (group.name.as_str(), group.member))
    }

    pub(crate) fn rotation_switch_delayed(&self) -> bool {
        self.rotation
            .as_ref()
            .is_some_and(|rotation| rotation.switch_delayed)
    }

    pub fn waiting_for_seek(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn postpone_rotation_after_sub_camera_cut(&mut self, camera: &str, frame: Frame) {
        if let Some(rotation) = &mut self.rotation {
            let group = &self.project.groups[&rotation.name];
            if group.switch_delay
                && group.cameras.len() > 1
                && group.cameras[rotation.member] == camera
            {
                rotation.next_frame = rotation
                    .next_frame
                    .max(frame)
                    .saturating_add(SUB_CAMERA_CUT_DELAY);
                rotation.switch_delayed = true;
            }
        }
    }

    pub fn has_recording_start(&self) -> bool {
        self.entries[self.next..]
            .iter()
            .any(|entry| matches!(entry.action, Action::Recording(true)))
    }

    pub fn tick(
        &mut self,
        frame: Frame,
        speed: Speed,
        now: Instant,
    ) -> Result<Vec<Effect>, String> {
        let mut result = Vec::new();
        if let Some(pending) = &self.pending {
            let target = self.entries[pending.destination].frame;
            if frame == target && speed == Speed::PAUSE {
                self.next = pending.destination;
                let resume = pending.resume;
                self.pending = None;
                self.last_frame = frame;
                self.apply_due(frame, resume, now, &mut result);
                result.push(Effect::Replay(Command::Speed(resume)));
                return Ok(result);
            }
            if now >= pending.deadline {
                return Err(format!(
                    "iRacing did not confirm the jump to frame {target}. Check replay spooling."
                ));
            }
            return Ok(result);
        }
        if speed.value <= 0 {
            return Ok(result);
        }
        if frame < self.last_frame {
            return Err("Replay moved backward during automation".into());
        }
        self.last_frame = frame;
        if let Some((node_frame, cut)) = self.initial.take()
            && self
                .entries
                .get(self.next)
                .is_none_or(|entry| entry.frame > frame || !matches!(entry.action, Action::Cut(_)))
        {
            self.apply_cut(node_frame, frame, cut, &mut result);
        }
        self.apply_due(frame, speed, now, &mut result);
        if self.pending.is_none() {
            self.rotate(frame, &mut result);
        }
        Ok(result)
    }

    fn apply_due(&mut self, frame: Frame, speed: Speed, now: Instant, result: &mut Vec<Effect>) {
        while let Some(entry) = self
            .entries
            .get(self.next)
            .filter(|entry| entry.frame <= frame)
        {
            self.active_node = Some(entry.frame);
            self.next += 1;
            match &entry.action {
                Action::Cut(cut) => {
                    self.apply_cut(entry.frame, frame, cut.clone(), result);
                }
                Action::Recording(start) => result.push(Effect::Recording(*start)),
                Action::Skip { destination } => {
                    let target = self.entries[*destination].frame;
                    if target <= frame {
                        continue;
                    }
                    if let Some(rotation) = &mut self.rotation {
                        rotation.next_frame = rotation.next_frame.saturating_add(target - frame);
                    }
                    self.pending = Some(Pending {
                        destination: *destination,
                        deadline: now + SEEK_TIMEOUT,
                        resume: speed,
                    });
                    result.extend(
                        [Command::Speed(Speed::PAUSE), Command::Seek(target)].map(Effect::Replay),
                    );
                    return;
                }
            }
        }
    }

    fn apply_cut(&mut self, node_frame: Frame, frame: Frame, cut: Cut, commands: &mut Vec<Effect>) {
        self.active_node = Some(node_frame);
        match cut.target {
            Target::Camera(camera) => {
                self.rotation = None;
                commands.push(Effect::Replay(Command::Cut {
                    car: cut.car,
                    camera,
                }));
            }
            Target::Group(name) => {
                let group = &self.project.groups[&name];
                commands.push(Effect::Replay(Command::Cut {
                    car: cut.car,
                    camera: group.cameras[0].clone(),
                }));
                self.rotation = Some(Rotation {
                    name,
                    car: cut.car,
                    member: 0,
                    next_frame: frame.saturating_add(delay_frames(group, &mut self.rng)),
                    switch_delayed: false,
                });
            }
        }
    }

    fn rotate(&mut self, frame: Frame, commands: &mut Vec<Effect>) {
        if let Some(rotation) = self
            .rotation
            .as_mut()
            .filter(|rotation| frame >= rotation.next_frame)
        {
            let group = &self.project.groups[&rotation.name];
            let count = group.cameras.len();
            rotation.member = match group.order {
                CameraOrder::Random if count > 1 => {
                    let candidate = self.rng.random_range(0..count - 1);
                    candidate + usize::from(candidate >= rotation.member)
                }
                _ => (rotation.member + 1) % count,
            };
            rotation.next_frame = frame.saturating_add(delay_frames(group, &mut self.rng));
            rotation.switch_delayed = false;
            if group.cameras.len() > 1 {
                commands.push(Effect::Replay(Command::Cut {
                    car: rotation.car,
                    camera: group.cameras[rotation.member].clone(),
                }));
            }
        }
    }
}

fn delay_frames(group: &Group, rng: &mut SmallRng) -> Frame {
    match group.interval {
        Interval::Fixed { seconds } => Frame::from(seconds) * REPLAY_FPS,
        Interval::Random {
            min_seconds,
            max_seconds,
        } => rng.random_range(
            Frame::from(min_seconds) * REPLAY_FPS..=Frame::from(max_seconds) * REPLAY_FPS,
        ),
    }
}
