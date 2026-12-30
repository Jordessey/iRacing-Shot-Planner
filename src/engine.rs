//! Deterministic replay-frame sequencing and seek acknowledgement.
use crate::{
    backend::{Command, Speed},
    domain::{Event, Frame, Group, Interval, Project, REPLAY_FPS, Target},
};
use rand::{Rng, SeedableRng, rngs::SmallRng};
use std::time::{Duration, Instant};

const SEEK_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug)]
struct Cut {
    car: u16,
    target: Target,
}

#[derive(Debug)]
enum Action {
    Cut(Cut),
    Skip { destination: usize },
}

#[derive(Debug)]
struct Entry {
    frame: Frame,
    action: Action,
}

#[derive(Debug)]
struct Rotation {
    name: String,
    car: u16,
    member: usize,
    next_frame: Frame,
}

#[derive(Debug)]
struct Pending {
    destination: usize,
    deadline: Instant,
}

#[derive(Debug, Default)]
pub struct Advance {
    pub commands: Vec<Command>,
    pub final_cut: bool,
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
        let mut next_cut = None;
        for (&frame, node) in project.nodes.iter().rev().filter(|(_, node)| node.enabled) {
            match &node.event {
                Event::Cut { car, target } => {
                    next_cut = Some(entries.len());
                    entries.push(Entry {
                        frame,
                        action: Action::Cut(Cut {
                            car: *car,
                            target: target.clone(),
                        }),
                    });
                }
                Event::Skip => {
                    if let Some(destination) = next_cut {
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
                Action::Skip { .. } => None,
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

    pub fn waiting_for_seek(&self) -> bool {
        self.pending.is_some()
    }

    pub fn has_remaining_cut(&self) -> bool {
        self.next < self.entries.len()
    }

    pub fn tick(&mut self, frame: Frame, speed: Speed, now: Instant) -> Result<Advance, String> {
        let mut result = Advance::default();
        if let Some(pending) = &self.pending {
            let target = self.entries[pending.destination].frame;
            if frame == target && speed == Speed::PAUSE {
                self.next = pending.destination;
                self.pending = None;
                self.last_frame = frame;
                self.apply_due(frame, now, &mut result);
                result.commands.push(Command::Speed(Speed::PLAY));
                return Ok(result);
            }
            if now >= pending.deadline {
                return Err(format!(
                    "iRacing did not confirm the skip to frame {target}. Check replay spooling."
                ));
            }
            return Ok(result);
        }
        if speed != Speed::PLAY {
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
                .is_none_or(|entry| entry.frame > frame)
        {
            self.apply_cut(node_frame, frame, cut, &mut result.commands);
        }
        self.apply_due(frame, now, &mut result);
        if self.pending.is_none() {
            self.rotate(frame, &mut result.commands);
        }
        Ok(result)
    }

    fn apply_due(&mut self, frame: Frame, now: Instant, result: &mut Advance) {
        while let Some(entry) = self
            .entries
            .get(self.next)
            .filter(|entry| entry.frame <= frame)
        {
            self.active_node = Some(entry.frame);
            self.next += 1;
            match &entry.action {
                Action::Cut(cut) => {
                    self.apply_cut(entry.frame, frame, cut.clone(), &mut result.commands);
                    result.final_cut = self.next == self.entries.len();
                }
                Action::Skip { destination } => {
                    let target = self.entries[*destination].frame;
                    if target <= frame {
                        continue;
                    }
                    self.rotation = None;
                    self.pending = Some(Pending {
                        destination: *destination,
                        deadline: now + SEEK_TIMEOUT,
                    });
                    result
                        .commands
                        .extend([Command::Speed(Speed::PAUSE), Command::Seek(target)]);
                    return;
                }
            }
        }
    }

    fn apply_cut(
        &mut self,
        node_frame: Frame,
        frame: Frame,
        cut: Cut,
        commands: &mut Vec<Command>,
    ) {
        self.active_node = Some(node_frame);
        match cut.target {
            Target::Camera(camera) => {
                self.rotation = None;
                commands.push(Command::Cut {
                    car: cut.car,
                    camera,
                });
            }
            Target::Group(name) => {
                let group = &self.project.groups[&name];
                commands.push(Command::Cut {
                    car: cut.car,
                    camera: group.cameras[0].clone(),
                });
                self.rotation = Some(Rotation {
                    name,
                    car: cut.car,
                    member: 0,
                    next_frame: frame.saturating_add(delay_frames(group, &mut self.rng)),
                });
            }
        }
    }

    fn rotate(&mut self, frame: Frame, commands: &mut Vec<Command>) {
        if let Some(rotation) = self
            .rotation
            .as_mut()
            .filter(|rotation| frame >= rotation.next_frame)
        {
            let group = &self.project.groups[&rotation.name];
            rotation.member = (rotation.member + 1) % group.cameras.len();
            rotation.next_frame = frame.saturating_add(delay_frames(group, &mut self.rng));
            if group.cameras.len() > 1 {
                commands.push(Command::Cut {
                    car: rotation.car,
                    camera: group.cameras[rotation.member].clone(),
                });
            }
        }
    }
}

fn delay_frames(group: &Group, rng: &mut SmallRng) -> Frame {
    match group.interval {
        Interval::Fixed { seconds } => Frame::from(seconds) * REPLAY_FPS,
        Interval::Random => rng.random_range(3 * REPLAY_FPS..=6 * REPLAY_FPS),
    }
}
