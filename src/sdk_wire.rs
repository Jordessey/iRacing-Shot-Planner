//! iRacing SDK wire fields, cross-checked against pyirsdk's Header, VarHeader
//! and broadcast enums. This module has no Win32 calls.
use crate::{
    backend::{Command, Search},
    domain::DriverFocus,
};
use std::collections::HashMap;

pub const MAP_SIZE: usize = 1164 * 1024;
pub const HEADER_SIZE: usize = 112;
pub const VAR_SIZE: usize = 144;

#[derive(Clone, Copy, Debug)]
pub struct Buffer {
    pub descriptor: usize,
    pub tick: i32,
    pub offset: usize,
}

#[derive(Debug)]
pub struct Header {
    pub revision: i32,
    pub session_start: usize,
    pub session_len: usize,
    pub vars_start: usize,
    pub vars_count: usize,
    pub buffer_len: usize,
    pub buffers: [Option<Buffer>; 4],
}

pub fn int(bytes: &[u8], index: usize) -> Option<i32> {
    Some(i32::from_le_bytes(
        bytes.get(index..index.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn size(bytes: &[u8], index: usize) -> Option<usize> {
    usize::try_from(int(bytes, index)?).ok()
}

impl Header {
    pub fn decode(data: &[u8]) -> Option<Self> {
        if int(data, 0)? < 1 || int(data, 4)? & 1 == 0 {
            return None;
        }
        let session_start = size(data, 20)?;
        let session_len = size(data, 16)?;
        let vars_start = size(data, 28)?;
        let vars_count = size(data, 24)?;
        let buffer_len = size(data, 36)?;
        let count = size(data, 32)?;
        if !(1..=4).contains(&count)
            || buffer_len == 0
            || session_len == 0
            || vars_count == 0
            || session_start < HEADER_SIZE
            || vars_start < HEADER_SIZE
            || session_start.checked_add(session_len)? > MAP_SIZE
            || vars_start.checked_add(vars_count.checked_mul(VAR_SIZE)?)? > MAP_SIZE
        {
            return None;
        }
        let mut buffers = [None; 4];
        for (index, slot) in buffers.iter_mut().enumerate().take(count) {
            let descriptor = 48 + index * 16;
            let tick = int(data, descriptor)?;
            let offset = size(data, descriptor + 4)?;
            if offset < HEADER_SIZE || offset.checked_add(buffer_len)? > MAP_SIZE {
                return None;
            }
            *slot = Some(Buffer {
                descriptor,
                tick,
                offset,
            });
        }
        Some(Self {
            revision: int(data, 12)?,
            session_start,
            session_len,
            vars_start,
            vars_count,
            buffer_len,
            buffers,
        })
    }

    pub fn latest(&self) -> Option<Buffer> {
        let mut ordered = self.buffers.into_iter().flatten();
        let first = ordered.next()?;
        Some(ordered.fold(first, |last, next| {
            if next.tick.wrapping_sub(last.tick) > 0 {
                next
            } else {
                last
            }
        }))
    }
}

#[derive(Clone, Copy, Debug)]
struct Field {
    offset: usize,
    kind: i32,
    count: usize,
}

#[derive(Debug)]
pub struct Fields(HashMap<String, Field>);

impl Fields {
    pub fn decode(data: &[u8], buffer_len: usize) -> Self {
        let fields = data
            .chunks_exact(VAR_SIZE)
            .filter_map(|var| {
                let offset = size(var, 4)?;
                let kind = int(var, 0)?;
                let count = size(var, 8)?;
                let width = match kind {
                    0 | 1 => 1,
                    2..=4 => 4,
                    5 => 8,
                    _ => return None,
                };
                if count == 0 || offset.checked_add(count.checked_mul(width)?)? > buffer_len {
                    return None;
                }
                let name = var[16..48].split(|byte| *byte == 0).next()?;
                Some((
                    std::str::from_utf8(name).ok()?.to_owned(),
                    Field {
                        offset,
                        kind,
                        count,
                    },
                ))
            })
            .collect();
        Self(fields)
    }

    pub fn integer(&self, data: &[u8], name: &str, index: usize) -> Option<i32> {
        let field = self.0.get(name)?;
        if index >= field.count || !matches!(field.kind, 2 | 3) {
            return None;
        }
        int(data, field.offset + index * 4)
    }

    pub fn boolean(&self, data: &[u8], name: &str) -> bool {
        self.0
            .get(name)
            .filter(|field| field.kind == 1)
            .and_then(|field| data.get(field.offset))
            .is_some_and(|byte| *byte != 0)
    }
}

pub fn broadcast(
    command: &Command,
    camera: u16,
    state: u16,
    focused_car: Option<u16>,
) -> (usize, isize) {
    let switch = |car: DriverFocus, group| {
        (
            1,
            match car {
                DriverFocus::Car(number) => number,
                DriverFocus::MostExciting => -1_i16 as u16,
                DriverFocus::Leader => -2_i16 as u16,
                DriverFocus::Crashes => -3_i16 as u16,
            },
            group,
            0,
        )
    };
    let (kind, first, second, third) = match command {
        Command::Cut { car, .. } => switch(*car, camera),
        // Group 0 keeps the selected camera group when switching drivers.
        Command::SwitchDriver(number) => switch(DriverFocus::Car(*number), 0),
        Command::SwitchCamera(group) => switch(
            focused_car.map_or(DriverFocus::MostExciting, DriverFocus::Car),
            *group,
        ),
        Command::UiHidden(hidden) => (2, if *hidden { state | 8 } else { state & !8 }, 0, 0),
        Command::Speed(speed) => (3, speed.value as u16, u16::from(speed.slow), 0),
        Command::Seek(frame) => (4, 0, *frame as u16, (*frame >> 16) as u16),
        Command::Search(search) => (
            5,
            match search {
                Search::PreviousSession => 2,
                Search::NextSession => 3,
                Search::PreviousLap => 4,
                Search::NextLap => 5,
                Search::PreviousIncident => 8,
                Search::NextIncident => 9,
            },
            0,
            0,
        ),
        Command::NativeCapture(start) => (13, if *start { 1 } else { 2 }, 0, 0),
        Command::Screenshot => (13, 0, 0, 0),
    };
    (
        kind | (usize::from(first) << 16),
        (u32::from(second) | (u32::from(third) << 16)) as isize,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Speed;

    #[test]
    fn sdk_broadcast_packs_signed_speed_and_32_bit_frame() {
        assert_eq!(
            broadcast(
                &Command::Speed(Speed {
                    value: -4,
                    slow: true
                }),
                0,
                0,
                None
            ),
            (0xfffc_0003, 1)
        );
        assert_eq!(
            broadcast(&Command::Seek(0x1234_5678), 0, 0, None),
            (4, 0x1234_5678)
        );
        assert_eq!(
            broadcast(&Command::NativeCapture(false), 0, 0, None),
            (0x0002_000d, 0)
        );
        assert_eq!(
            broadcast(&Command::UiHidden(false), 0, 0x98, None),
            (0x0090_0002, 0)
        );
        assert_eq!(
            broadcast(&Command::Search(Search::NextLap), 0, 0, None),
            (0x0005_0005, 0)
        );
        assert_eq!(
            broadcast(
                &Command::Cut {
                    car: DriverFocus::Car(1007),
                    camera: "Chase".into()
                },
                42,
                0,
                None
            ),
            (0x03ef_0001, 42)
        );
    }

    #[test]
    fn sdk_broadcast_packs_dynamic_camera_focus_incident_search_and_screenshot() {
        for (car, packed) in [
            (DriverFocus::MostExciting, 0xffff_0001),
            (DriverFocus::Crashes, 0xfffd_0001),
            (DriverFocus::Leader, 0xfffe_0001),
        ] {
            let cut = Command::Cut {
                car,
                camera: "Trackside".into(),
            };
            assert_eq!(broadcast(&cut, 42, 0, None), (packed, 42));
        }
        assert_eq!(
            broadcast(&Command::Search(Search::PreviousIncident), 0, 0, None),
            (0x0008_0005, 0)
        );
        assert_eq!(
            broadcast(&Command::Search(Search::NextIncident), 0, 0, None),
            (0x0009_0005, 0)
        );
        assert_eq!(
            broadcast(&Command::Screenshot, 0, 0, None),
            (0x0000_000d, 0)
        );
    }

    #[test]
    fn quick_switch_keeps_the_camera_group_or_focused_car() {
        assert_eq!(
            broadcast(&Command::SwitchDriver(27), 12, 0, Some(54)),
            (0x001b_0001, 0)
        );
        assert_eq!(
            broadcast(&Command::SwitchCamera(42), 0, 0, Some(1007)),
            (0x03ef_0001, 42)
        );
        assert_eq!(
            broadcast(&Command::SwitchCamera(42), 0, 0, None),
            (0xffff_0001, 42)
        );
    }

    #[test]
    fn sdk_metadata_rejects_out_of_bounds_and_decodes_fields() {
        let mut header = vec![0; HEADER_SIZE];
        fn put(data: &mut [u8], offset: usize, value: i32) {
            data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (offset, value) in [
            (0, 2),
            (4, 1),
            (12, 9),
            (16, 16),
            (20, 112),
            (24, 2),
            (28, 128),
            (32, 2),
            (36, 64),
            (48, 16),
            (52, 416),
            (64, 17),
            (68, 480),
        ] {
            put(&mut header, offset, value);
        }
        let decoded = Header::decode(&header).expect("valid header");
        assert_eq!(
            (decoded.revision, decoded.session_start, decoded.session_len),
            (9, 112, 16)
        );
        assert_eq!(
            (decoded.vars_start, decoded.vars_count, decoded.buffer_len),
            (128, 2, 64)
        );
        let latest = decoded.latest().unwrap();
        assert_eq!((latest.descriptor, latest.offset), (64, 480));
        put(&mut header, 68, MAP_SIZE as i32 - 10);
        assert!(Header::decode(&header).is_none());

        let mut variables = [0; VAR_SIZE * 2];
        put(&mut variables, 0, 2);
        put(&mut variables, 4, 4);
        put(&mut variables, 8, 1);
        variables[16..30].copy_from_slice(b"ReplayFrameNum");
        put(&mut variables, VAR_SIZE, 1);
        put(&mut variables, VAR_SIZE + 4, 8);
        put(&mut variables, VAR_SIZE + 8, 1);
        variables[VAR_SIZE + 16..VAR_SIZE + 28].copy_from_slice(b"VidCapActive");
        let metadata = Fields::decode(&variables, 64);
        let mut data = [0; 64];
        put(&mut data, 4, 43520);
        data[8] = 1;
        assert_eq!(metadata.integer(&data, "ReplayFrameNum", 0), Some(43520));
        assert_eq!(metadata.integer(&data, "ReplayFrameNum", 1), None);
        assert!(metadata.boolean(&data, "VidCapActive"));
    }
}
