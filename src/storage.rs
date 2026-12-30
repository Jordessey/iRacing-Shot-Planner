//! Atomic project and settings I/O, including the original director's save format.
use crate::domain::{DriverFocus, Event, Frame, Node, Project, Settings, Target};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{BufReader, BufWriter, Write},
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

pub fn session_path(root: &Path, id: u64) -> PathBuf {
    root.join("projects").join(format!("{id}.shotplan.json"))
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
        if matches!(
            group.interval,
            crate::domain::Interval::Fixed { seconds: 3..=4 }
        ) {
            group.interval = crate::domain::Interval::DEFAULT_FIXED;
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
