use super::{Camera, Driver, Session};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SessionInfo {
    weekend_info: Weekend,
    #[serde(default)]
    driver_info: DriverInfo,
    #[serde(default)]
    camera_info: CameraInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Weekend {
    #[serde(rename = "SubSessionID")]
    id: Option<i64>,
    sim_mode: Option<String>,
    track_display_name: Option<String>,
}

#[derive(Deserialize, Default)]
struct DriverInfo {
    #[serde(rename = "DriverCarIdx")]
    player_index: Option<i32>,
    #[serde(rename = "Drivers", default)]
    drivers: Vec<DriverInfoEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DriverInfoEntry {
    car_idx: i32,
    car_number: Option<String>,
    car_number_raw: Option<i32>,
    user_name: Option<String>,
    team_name: Option<String>,
    car_screen_name: Option<String>,
    car_screen_name_short: Option<String>,
}

#[derive(Deserialize, Default)]
struct CameraInfo {
    #[serde(rename = "Groups", default)]
    groups: Vec<CameraInfoEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CameraInfoEntry {
    group_num: i32,
    group_name: String,
}

pub(super) fn decode_session(bytes: &[u8]) -> Result<Session, String> {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    let decoded = std::str::from_utf8(bytes)
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|_| encoding_rs::WINDOWS_1252.decode(bytes).0);
    // Parse only required top-level sections. Session strings from older SDKs
    // can contain YAML punctuation without quoting, so quote known text fields.
    let mut yaml = String::new();
    let mut include = false;
    for line in decoded.lines() {
        if line.starts_with(|c: char| c.is_ascii_alphabetic()) {
            include = ["WeekendInfo:", "DriverInfo:", "CameraInfo:"]
                .iter()
                .any(|section| line.starts_with(section));
        }
        if !include {
            continue;
        }
        if let Some((prefix, value)) = line.split_once(':')
            && matches!(
                prefix.trim().trim_start_matches("- "),
                "UserName"
                    | "TeamName"
                    | "GroupName"
                    | "CarNumber"
                    | "CarScreenName"
                    | "CarScreenNameShort"
                    | "TrackDisplayName"
                    | "DriverSetupName"
                    | "AbbrevName"
                    | "Initials"
                    | "SimMode"
            )
        {
            let value = value.trim();
            let unquoted = value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(value);
            let clean: String = unquoted.chars().filter(|c| !c.is_control()).collect();
            yaml.push_str(prefix);
            yaml.push_str(": ");
            yaml.push_str(&serde_json::to_string(&clean).map_err(|error| error.to_string())?);
        } else {
            yaml.extend(line.chars().filter(|c| !c.is_control() || *c == '\t'));
        }
        yaml.push('\n');
    }
    let info: SessionInfo = serde_yaml_ng::from_str(&yaml)
        .map_err(|error| format!("Reading iRacing session data: {error}"))?;
    let drivers: Vec<_> = info
        .driver_info
        .drivers
        .into_iter()
        .filter_map(|driver| {
            let raw_number = u16::try_from(driver.car_number_raw?)
                .ok()
                .filter(|number| *number <= i16::MAX as u16)?;
            let index = usize::try_from(driver.car_idx).ok()?;
            (index < 64).then(|| Driver {
                index,
                raw_number,
                number: driver.car_number.unwrap_or_else(|| raw_number.to_string()),
                name: driver
                    .user_name
                    .filter(|name| !name.is_empty())
                    .or(driver.team_name)
                    .unwrap_or_default(),
                car_model: driver
                    .car_screen_name
                    .filter(|name| !name.trim().is_empty())
                    .or_else(|| {
                        driver
                            .car_screen_name_short
                            .filter(|name| !name.trim().is_empty())
                    }),
            })
        })
        .collect();
    let cameras = info
        .camera_info
        .groups
        .into_iter()
        .filter(|camera| !camera.group_name.is_empty())
        .filter_map(|camera| {
            Some(Camera {
                number: u16::try_from(camera.group_num).ok()?,
                name: camera.group_name,
            })
        })
        .collect();
    let player_car_model = info
        .driver_info
        .player_index
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| drivers.iter().find(|driver| driver.index == index))
        .and_then(|driver| driver.car_model.clone());
    Ok(Session {
        id: info
            .weekend_info
            .id
            .and_then(|id| u64::try_from(id).ok())
            .filter(|id| *id != 0),
        name: info
            .weekend_info
            .track_display_name
            .unwrap_or_else(|| "iRacing session".into()),
        replay: info
            .weekend_info
            .sim_mode
            .is_some_and(|mode| mode.eq_ignore_ascii_case("replay")),
        player_car_model,
        drivers,
        cameras,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_replay_with_noncontiguous_cameras_and_legacy_session_text() {
        let mut input = br#"---
WeekendInfo:
 TrackDisplayName: Road: Course
 SubSessionID: 101
 SimMode: replay
SessionInfo:
 Sessions:
 - SessionNum: 0
DriverInfo:
 DriverCarIdx: 2
 Drivers:
 - CarIdx: 2
   UserName: M@ya: Chen
   CarNumber: "07"
   CarNumberRaw: 2007
   CarScreenName: Super Formula: Honda
CameraInfo:
 Groups:
 - GroupNum: 2
   GroupName: "TV 1"
 - GroupNum: 8
   GroupName: Track: East
"#
        .to_vec();
        let index = input.iter().position(|byte| *byte == b'@').unwrap();
        input[index] = 0xe1;
        input.push(0);
        let replay = decode_session(&input).unwrap();
        assert_eq!(replay.id, Some(101));
        assert!(replay.replay);
        assert_eq!(replay.name, "Road: Course");
        assert_eq!(replay.drivers[0].name, "Máya: Chen");
        assert_eq!(
            (replay.drivers[0].index, replay.drivers[0].raw_number),
            (2, 2007)
        );
        assert_eq!(replay.drivers[0].number, "07");
        assert_eq!(
            replay.player_car_model.as_deref(),
            Some("Super Formula: Honda")
        );
        assert_eq!(
            (replay.cameras[1].number, replay.cameras[1].name.as_str()),
            (8, "Track: East")
        );
    }

    #[test]
    fn live_or_incomplete_metadata_does_not_enable_replay_commands() {
        assert!(
            !decode_session(b"WeekendInfo:\n SimMode: full\n")
                .unwrap()
                .replay
        );
        assert!(
            !decode_session(b"WeekendInfo:\n SubSessionID: 0\n")
                .unwrap()
                .replay
        );
        assert!(decode_session(b"NoMetadata: 0\n").is_err());
    }
}
