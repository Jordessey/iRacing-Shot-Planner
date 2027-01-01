//! Atomic project and settings I/O, including the original director's save format.
use crate::domain::{
    DriverFocus, Event, Frame, Group, Interval, Node, Project, Settings, Target,
    validate_camera_groups,
};
use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("iRacing Shot Planner")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".local/share"))
            })
            .unwrap_or_else(std::env::temp_dir)
            .join("iracing-shot-planner")
    }
}

pub const PROJECT_SUFFIX: &str = ".shotplan.json";

pub fn project_stem(track: &str, car: &str, date: DateTime<impl TimeZone>) -> String {
    fn component(value: &str, fallback: &str) -> String {
        let cleaned: String = value
            .chars()
            .take(48)
            .map(|c| {
                if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        let trimmed = cleaned.trim_matches(|c: char| c == '.' || c == ' ');
        if trimmed.is_empty() {
            fallback.to_owned()
        } else {
            trimmed.to_owned()
        }
    }
    let track = component(track, "Unknown Track");
    let car = component(car, "Unknown Car");
    let local = date.naive_local();
    let stamp = local.format("%d-%m-%Y - %-I.%M%P");
    let mut stem = format!("{track} - {car} - {stamp}");
    let prefix = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(prefix.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (prefix.len() == 4
            && (prefix.starts_with("COM") || prefix.starts_with("LPT"))
            && matches!(prefix.as_bytes()[3], b'1'..=b'9'))
    {
        stem.insert(0, '_');
    }
    stem
}

pub fn suggested_project_stem(track: &str, car: &str) -> String {
    project_stem(track, car, Local::now())
}

pub fn session_path(root: &Path, id: u64, stem: &str) -> io::Result<PathBuf> {
    let projects = root.join("projects");
    let legacy = projects.join(format!("{id}{PROJECT_SUFFIX}"));
    if legacy.try_exists()? {
        return Ok(legacy);
    }
    let folder = projects.join(id.to_string());
    Ok(project_files(&folder)?
        .into_iter()
        .next()
        .unwrap_or_else(|| folder.join(format!("{stem}{PROJECT_SUFFIX}"))))
}

fn project_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .ends_with(PROJECT_SUFFIX)
        {
            files.push(entry.path());
        }
    }
    files.sort_unstable();
    Ok(files)
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct CameraLibrary {
    pub groups: BTreeMap<String, Group>,
    retired: BTreeSet<String>,
}

impl CameraLibrary {
    pub fn remember(&mut self, groups: &BTreeMap<String, Group>) -> bool {
        let mut changed = false;
        for (name, group) in groups {
            if !self.groups.contains_key(name) && !self.retired.contains(name) {
                self.groups.insert(name.clone(), group.clone());
                changed = true;
            }
        }
        changed
    }

    pub fn set(&mut self, name: String, group: Group) {
        self.retired.remove(&name);
        self.groups.insert(name, group);
    }

    pub fn retire(&mut self, name: &str, expected: &Group) -> bool {
        if self.groups.get(name) != Some(expected) {
            return false;
        }
        self.groups.remove(name);
        self.retired.insert(name.to_owned());
        true
    }
}

pub fn edit_camera_library(
    root: &Path,
    edit: impl FnOnce(&mut CameraLibrary) -> Result<bool, StorageError>,
) -> Result<CameraLibrary, StorageError> {
    fs::create_dir_all(root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".camera-groups.lock"))?;
    lock.lock()?;
    let path = root.join("camera-groups.json");
    let (mut library, new) = match read_json::<CameraLibrary>(&path) {
        Ok(library) => (library, false),
        Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            (seed_camera_library(root)?, true)
        }
        Err(error) => return Err(error),
    };
    validate_camera_groups(&library.groups).map_err(StorageError::Invalid)?;
    if edit(&mut library)? || new {
        validate_camera_groups(&library.groups).map_err(StorageError::Invalid)?;
        write_json(&path, &library)?;
    }
    Ok(library)
}

fn seed_camera_library(root: &Path) -> Result<CameraLibrary, StorageError> {
    let projects = root.join("projects");
    let mut paths = project_files(&projects)?;
    if projects.is_dir() {
        for entry in fs::read_dir(&projects)? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && entry.file_name().to_string_lossy().parse::<u64>().is_ok()
            {
                paths.extend(project_files(&entry.path())?);
            }
        }
    }
    paths.sort_by_cached_key(|path| {
        (
            std::cmp::Reverse(
                fs::metadata(path)
                    .and_then(|metadata| metadata.modified())
                    .ok(),
            ),
            path.clone(),
        )
    });
    let mut library = CameraLibrary::default();
    for path in paths {
        match load_project(&path) {
            Ok(project) => {
                library.remember(&project.groups);
            }
            Err(error) => log::warn!("Reading camera groups from {}: {error}", path.display()),
        }
    }
    Ok(library)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, StorageError> {
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > 32 * 1024 * 1024 {
        return Err(StorageError::Invalid(
            "Project or settings file exceeds 32 MiB".into(),
        ));
    }
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), StorageError> {
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut out = BufWriter::new(temp.as_file_mut());
        serde_json::to_writer_pretty(&mut out, value)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn load_project(path: &Path) -> Result<Project, StorageError> {
    let mut project: Project = read_json(path)?;
    for group in project.groups.values_mut() {
        // Previous releases allowed fixed intervals of 3 or 4 seconds.
        if matches!(group.interval, Interval::Fixed { seconds: 3..=4 }) {
            group.interval = Interval::DEFAULT_FIXED;
        }
    }
    project.validate().map_err(StorageError::Invalid)?;
    Ok(project)
}

pub fn save_project(path: &Path, project: &Project) -> Result<(), StorageError> {
    project.validate().map_err(StorageError::Invalid)?;
    write_json(path, project)
}

pub fn load_settings(path: &Path) -> Result<Settings, StorageError> {
    let settings: Settings = read_json(path)?;
    settings.validate().map_err(StorageError::Invalid)?;
    Ok(settings)
}

pub fn save_settings(path: &Path, settings: &Settings) -> Result<(), StorageError> {
    settings.validate().map_err(StorageError::Invalid)?;
    write_json(path, settings)
}

#[derive(Deserialize)]
struct LegacyProject {
    #[serde(rename = "SessionID")]
    id: i64,
    #[serde(rename = "Nodes")]
    nodes: Vec<LegacyNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyNode {
    frame: Frame,
    enabled: bool,
    node_type: u8,
    driver_number: Option<u16>,
    camera_name: Option<String>,
}

pub fn import_legacy(path: &Path) -> Result<Project, StorageError> {
    let legacy: LegacyProject = read_json(path)?;
    let mut project = Project {
        title: format!("Imported replay {}", legacy.id),
        session_id: u64::try_from(legacy.id).ok().filter(|id| *id != 0),
        ..Project::default()
    };
    for node in legacy.nodes {
        let (event, enabled) = match node.node_type {
            0 => {
                let car = node.driver_number.ok_or_else(|| {
                    StorageError::Invalid(format!("Frame {} lacks a car", node.frame))
                })?;
                let camera = node
                    .camera_name
                    .filter(|name| !name.trim().is_empty())
                    .ok_or_else(|| {
                        StorageError::Invalid(format!("Frame {} lacks a camera", node.frame))
                    })?;
                (
                    Event::Cut {
                        car: DriverFocus::Car(car),
                        target: Target::Camera(camera),
                    },
                    node.enabled,
                )
            }
            // Legacy skip Enabled was derived from neighboring rows.
            1 => (Event::Skip, true),
            unknown => {
                return Err(StorageError::Invalid(format!(
                    "Unknown legacy node type {unknown}"
                )));
            }
        };
        if project
            .nodes
            .insert(node.frame, Node { enabled, event })
            .is_some()
        {
            return Err(StorageError::Invalid(format!(
                "Legacy project has multiple events at frame {}",
                node.frame
            )));
        }
    }
    project.validate().map_err(StorageError::Invalid)?;
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_project_names_are_windows_safe_and_keep_an_autosave_path() {
        let date = chrono::Utc.with_ymd_and_hms(2027, 1, 1, 16, 30, 0).unwrap();
        let stem = project_stem("Okayama International", "Super Formula Honda", date);
        assert_eq!(
            stem,
            "Okayama International - Super Formula Honda - 01-01-2027 - 4.30pm"
        );
        let safe = project_stem("CON.txt", "Team: Car/1", date);
        assert!(safe.starts_with("_CON.txt - Team Car 1"));
        assert!(!safe.contains([':', '/']));

        let dir = tempfile::tempdir().unwrap();
        let named = session_path(dir.path(), 42, &stem).unwrap();
        assert_eq!(
            named.file_name().unwrap(),
            format!("{stem}{PROJECT_SUFFIX}").as_str()
        );
        save_project(&named, &Project::default()).unwrap();
        assert_eq!(session_path(dir.path(), 42, "Later date").unwrap(), named);

        let legacy = dir.path().join("projects/48.shotplan.json");
        save_project(&legacy, &Project::default()).unwrap();
        assert_eq!(session_path(dir.path(), 48, &stem).unwrap(), legacy);
    }

    #[test]
    fn camera_library_seeds_old_saves_keeps_conflicts_and_does_not_restore_retired_groups() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let legacy = root.join("projects/42.shotplan.json");
        let project = Project::demo();
        let mut old_json = serde_json::to_value(&project).unwrap();
        old_json["groups"]["Broadcast rotation"]
            .as_object_mut()
            .unwrap()
            .remove("switch_delay");
        write_json(&legacy, &old_json).unwrap();

        let library = edit_camera_library(root, |_| Ok(false)).unwrap();
        let original = &library.groups["Broadcast rotation"];
        assert!(original.switch_delay);
        let mut other = project.groups.clone();
        other.get_mut("Broadcast rotation").unwrap().switch_delay = false;
        assert_eq!(
            edit_camera_library(root, |library| Ok(library.remember(&other)))
                .unwrap()
                .groups,
            library.groups,
        );
        edit_camera_library(root, |library| {
            library.set("Shared".into(), other["Broadcast rotation"].clone());
            Ok(library.retire("Broadcast rotation", original))
        })
        .unwrap();

        let reopened =
            edit_camera_library(root, |library| Ok(library.remember(&project.groups))).unwrap();
        assert!(!reopened.groups.contains_key("Broadcast rotation"));
        assert!(!reopened.groups["Shared"].switch_delay);
        assert_eq!(load_project(&legacy).unwrap(), project);
    }
}
