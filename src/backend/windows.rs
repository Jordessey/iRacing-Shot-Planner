//! Windows-only live adapter for the iRacing SDK and external recorder hotkeys.
use super::{session_info::decode_session, *};
use crate::sdk_wire::{self, Fields, Header, MAP_SIZE, VAR_SIZE};
use std::{
    io::Error,
    mem::size_of,
    ptr,
    sync::atomic::{Ordering, fence},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Memory::{
                FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
                UnmapViewOfFile,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
                KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_LWIN, VK_MENU,
                VK_SHIFT,
            },
            WindowsAndMessaging::{
                FindWindowW, GA_ROOT, GetAncestor, GetClientRect, GetForegroundWindow,
                HWND_BROADCAST, IsIconic, RegisterWindowMessageW, SW_RESTORE, SendNotifyMessageW,
                SetCursorPos, SetForegroundWindow, ShowWindowAsync, WindowFromPoint,
            },
        },
    },
    w,
};

struct Mapping(MEMORY_MAPPED_VIEW_ADDRESS);

// The owned read-only view moves to a single worker thread. No references to
// memory written by the simulator escape the bounded volatile-copy methods.
unsafe impl Send for Mapping {}

impl Mapping {
    fn open() -> Result<Option<Self>, String> {
        // SAFETY: a NUL-terminated SDK name and a read-only open. Every handle
        // opened here is closed after MapViewOfFile acquires its own reference.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ, 0, w!("Local\\IRSDKMemMapFileName"));
            if handle.is_null() {
                let error = Error::last_os_error();
                return if error.raw_os_error() == Some(2) {
                    Ok(None)
                } else {
                    Err(format!("Opening iRacing SDK memory: {error}"))
                };
            }
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, MAP_SIZE);
            let failure = view.Value.is_null().then(Error::last_os_error);
            CloseHandle(handle);
            match failure {
                Some(error) => Err(format!("Mapping iRacing SDK memory: {error}")),
                None => Ok(Some(Self(view))),
            }
        }
    }

    fn copy(&self, offset: usize, target: &mut [u8]) -> Option<()> {
        if offset.checked_add(target.len())? > MAP_SIZE {
            return None;
        }
        // SAFETY: the view owns this readable range. Volatile loads avoid
        // borrowed references and elided reads of externally updated memory.
        unsafe {
            let source = self.0.Value.cast::<u8>().add(offset);
            for (index, byte) in target.iter_mut().enumerate() {
                *byte = ptr::read_volatile(source.add(index));
            }
        }
        Some(())
    }

    fn word(&self, offset: usize) -> Option<i32> {
        if !offset.is_multiple_of(size_of::<i32>()) || offset.checked_add(4)? > MAP_SIZE {
            return None;
        }
        // SAFETY: views start page-aligned and the aligned range was checked.
        Some(i32::from_le(unsafe {
            ptr::read_volatile(self.0.Value.cast::<i32>().add(offset / 4))
        }))
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: this view was mapped successfully and is owned by self.
        unsafe {
            UnmapViewOfFile(self.0);
        }
    }
}

#[derive(Default)]
pub struct WindowsReplay {
    map: Option<Mapping>,
    revision: Option<i32>,
    fields: Option<Fields>,
    data: Vec<u8>,
    last_tick: Option<(i32, Instant)>,
    last: Option<Snapshot>,
    session: Option<Arc<Session>>,
    message: u32,
}

impl WindowsReplay {
    fn reset(&mut self) {
        self.map = None;
        self.revision = None;
        self.fields = None;
        self.last_tick = None;
        self.last = None;
        self.session = None;
    }

    fn sample(&mut self, now: Instant) -> Result<Option<Snapshot>, String> {
        let Some(map) = &self.map else {
            return Ok(None);
        };
        let mut bytes = [0; sdk_wire::HEADER_SIZE];
        map.copy(0, &mut bytes)
            .ok_or("Invalid iRacing header size")?;
        let Some(header) = Header::decode(&bytes) else {
            self.reset();
            return Ok(None);
        };
        let mut buffer = header.latest().ok_or("No iRacing telemetry buffers")?;
        let write_start = map.word(buffer.descriptor + 8).unwrap_or(0);
        if write_start == 0 {
            // Older SDKs leave tick_count_begin unused. Fall back to a fully
            // published prior buffer, as pyirsdk does for legacy headers.
            if let Some(older) = header
                .buffers
                .into_iter()
                .flatten()
                .filter(|candidate| candidate.descriptor != buffer.descriptor)
                .min_by_key(|candidate| buffer.tick.wrapping_sub(candidate.tick) as u32)
            {
                buffer = older;
            }
        }
        if let Some((last_tick, last_time)) = self.last_tick
            && buffer.tick == last_tick
        {
            if now.saturating_duration_since(last_time) > Duration::from_secs(2) {
                self.reset();
                return Ok(None);
            }
            if self.revision == Some(header.revision) {
                return Ok(self.last.clone());
            }
        }
        if self.fields.is_none() {
            let mut definitions = vec![0; header.vars_count * VAR_SIZE];
            map.copy(header.vars_start, &mut definitions)
                .ok_or("Invalid variable definitions")?;
            self.fields = Some(Fields::decode(&definitions, header.buffer_len));
        }
        if self.revision != Some(header.revision) {
            let mut yaml = vec![0; header.session_len];
            map.copy(header.session_start, &mut yaml)
                .ok_or("Invalid session metadata")?;
            if map.word(12) != Some(header.revision) {
                return Ok(self.last.clone());
            }
            self.session = Some(Arc::new(decode_session(&yaml)?));
            self.revision = Some(header.revision);
        }
        self.data.resize(header.buffer_len, 0);
        let begin = map.word(buffer.descriptor + 8).unwrap_or(0);
        if begin != 0 && begin != buffer.tick {
            return Ok(self.last.clone());
        }
        fence(Ordering::SeqCst);
        map.copy(buffer.offset, &mut self.data)
            .ok_or("Invalid telemetry buffer")?;
        fence(Ordering::SeqCst);
        if map.word(buffer.descriptor) != Some(buffer.tick)
            || map.word(buffer.descriptor + 8) != Some(begin)
        {
            return Ok(self.last.clone());
        }
        let fields = self.fields.as_ref().ok_or("No SDK telemetry definitions")?;
        let field = |name| fields.integer(&self.data, name, 0);
        let flag = |name| fields.boolean(&self.data, name);
        let frame = field("ReplayFrameNum")
            .and_then(|value| Frame::try_from(value).ok())
            .ok_or("iRacing did not provide a valid replay frame")?;
        // The SDK reports frames remaining from the playhead to the tape end.
        let end = field("ReplayFrameNumEnd")
            .and_then(|value| Frame::try_from(value).ok())
            .map(|remaining| frame.saturating_add(remaining).min(MAX_FRAME));
        let mut active_drivers = 0;
        let mut positions = [0; 64];
        for (index, position) in positions.iter_mut().enumerate() {
            if fields
                .integer(&self.data, "CarIdxTrackSurface", index)
                .is_none_or(|value| value >= 0)
            {
                active_drivers |= 1 << index;
            }
            *position = fields
                .integer(&self.data, "CarIdxPosition", index)
                .unwrap_or(0);
        }
        let snapshot = Snapshot {
            session: Arc::clone(self.session.as_ref().ok_or("No SDK replay session")?),
            frame,
            end,
            speed: Speed {
                value: field("ReplayPlaySpeed")
                    .and_then(|value| i16::try_from(value).ok())
                    .unwrap_or(0),
                slow: flag("ReplayPlaySlowMotion"),
            },
            car: field("CamCarIdx").and_then(|value| usize::try_from(value).ok()),
            camera: field("CamGroupNumber").and_then(|value| u16::try_from(value).ok()),
            sub_camera: field("CamCameraNumber").and_then(|value| u16::try_from(value).ok()),
            camera_state: field("CamCameraState").and_then(|value| u16::try_from(value).ok()),
            active_drivers,
            positions,
            session_number: field("SessionNum").unwrap_or(0),
            native_available: flag("VidCapEnabled"),
            native_active: flag("VidCapActive"),
        };
        self.last_tick = Some((buffer.tick, now));
        self.last = Some(snapshot.clone());
        Ok(Some(snapshot))
    }
}

impl Replay for WindowsReplay {
    fn poll(&mut self, now: Instant) -> Result<Option<Snapshot>, String> {
        if self.map.is_none() {
            self.map = Mapping::open()?;
        }
        let result = self.sample(now);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn send(&mut self, command: &Command) -> Result<(), String> {
        let snap = self.last.as_ref().ok_or("iRacing is disconnected")?;
        if !snap.session.replay {
            return Err("An iRacing replay must be open".into());
        }
        if let Command::Cut {
            car: DriverFocus::Car(number),
            ..
        }
        | Command::SwitchDriver(number) = command
            && !snap
                .session
                .drivers
                .iter()
                .any(|driver| driver.raw_number == *number)
        {
            return Err(format!("Car {number} is unavailable"));
        }
        let camera = match command {
            Command::Cut { camera, .. } => snap
                .session
                .cameras
                .iter()
                .find(|view| view.name == *camera)
                .map(|view| view.number)
                .ok_or_else(|| format!("Camera ‘{camera}’ is unavailable"))?,
            Command::SwitchCamera(group)
                if !snap
                    .session
                    .cameras
                    .iter()
                    .any(|camera| camera.number == *group) =>
            {
                return Err(format!("Camera group {group} is unavailable"));
            }
            _ => 0,
        };
        if matches!(command, Command::UiHidden(_)) && snap.camera_state.is_none() {
            return Err("Simulator camera state is unavailable".into());
        }
        let (first, second) = sdk_wire::broadcast(
            command,
            camera,
            snap.camera_state.unwrap_or(0),
            snap.focused_driver().map(|driver| driver.raw_number),
        );
        // SAFETY: the SDK uses these integer message parameters, no pointers.
        unsafe {
            if self.message == 0 {
                self.message = RegisterWindowMessageW(w!("IRSDK_BROADCASTMSG"));
            }
            if self.message == 0
                || SendNotifyMessageW(HWND_BROADCAST, self.message, first, second) == 0
            {
                return Err(format!(
                    "iRacing broadcast failed: {}",
                    Error::last_os_error()
                ));
            }
        }
        Ok(())
    }

    fn external_ready(&mut self, recorder: Recorder) -> Result<(), String> {
        let executables: &[&str] = match recorder {
            Recorder::ShadowPlay => &["nvsphelper64.exe", "NVIDIA Share.exe", "NVIDIA Overlay.exe"],
            _ => return Err("Choose an external recording method".into()),
        };
        if process_exists(executables)? {
            Ok(())
        } else {
            Err(format!("Start {} before recording", recorder.label()))
        }
    }

    fn external_capture(&mut self, shortcut: &Shortcut) -> Result<(), String> {
        send_shortcut(shortcut)
    }

    fn focus_simulator(&mut self) -> Result<(), String> {
        // SAFETY: FindWindowW takes a NUL-terminated class name and an optional
        // title. The remaining calls take opaque window handles.
        unsafe {
            let simulator = FindWindowW(w!("SimWinClass"), ptr::null());
            if simulator.is_null() {
                return Err(
                    "Could not find the iRacing simulator window. Open a saved replay and retry."
                        .into(),
                );
            }
            let focused = || GetForegroundWindow() == simulator && IsIconic(simulator) == 0;
            if !focused() {
                if IsIconic(simulator) != 0 {
                    ShowWindowAsync(simulator, SW_RESTORE);
                }
                SetForegroundWindow(simulator);

                // Windows can activate a window on another input queue asynchronously.
                let deadline = Instant::now() + Duration::from_millis(500);
                while !focused() {
                    if Instant::now() >= deadline {
                        return Err("Windows did not focus iRacing. Restore the iRacing window and retry Run with Recording.".into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            park_cursor(simulator);
        }
        Ok(())
    }
}

fn park_cursor(simulator: HWND) {
    const INSET: i32 = 4;
    let mut client = RECT::default();
    // SAFETY: The coordinate calls receive initialized writable values.
    // Windows validates the opaque handle on each call.
    unsafe {
        if GetClientRect(simulator, &mut client) == 0 || client.right <= 0 || client.bottom <= 0 {
            return;
        }
        let mut point = POINT {
            x: INSET.min(client.right - 1),
            y: (client.bottom - 1 - INSET).max(0),
        };
        // Avoid moving the pointer over another window if it covers this corner.
        if ClientToScreen(simulator, &mut point) != 0
            && GetAncestor(WindowFromPoint(point), GA_ROOT) == simulator
            && GetForegroundWindow() == simulator
        {
            SetCursorPos(point.x, point.y);
        }
    }
}

fn process_exists(executables: &[&str]) -> Result<bool, String> {
    // SAFETY: the valid snapshot handle and writable PROCESSENTRY32W stay in
    // this scope. CloseHandle is called on every path after successful creation.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Reading Windows process list: {}",
                Error::last_os_error()
            ));
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut valid = Process32FirstW(handle, &mut entry);
        let mut found = false;
        while valid != 0 {
            let end = entry
                .szExeFile
                .iter()
                .position(|key| *key == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if executables
                .iter()
                .any(|executable| name.eq_ignore_ascii_case(executable))
            {
                found = true;
                break;
            }
            valid = Process32NextW(handle, &mut entry);
        }
        CloseHandle(handle);
        Ok(found)
    }
}

fn input(key: u16, up: bool) -> INPUT {
    let mut flags = if matches!(key, 0x21..=0x28 | 0x2d | 0x2e | VK_LWIN) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send_shortcut(shortcut: &Shortcut) -> Result<(), String> {
    let key = shortcut.virtual_key()?;
    let modifiers = [
        (shortcut.ctrl, VK_CONTROL),
        (shortcut.shift, VK_SHIFT),
        (shortcut.alt, VK_MENU),
        (shortcut.win, VK_LWIN),
    ];
    // SAFETY: GetAsyncKeyState takes integer virtual keys. The input slices
    // remain valid for the synchronous SendInput calls and have INPUT layout.
    unsafe {
        if [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, 0x5c, key]
            .into_iter()
            .any(|key| GetAsyncKeyState(i32::from(key)) < 0)
        {
            return Err(
                "Release shortcut keys and modifiers before sending recorder commands".into(),
            );
        }
        let keys: Vec<_> = modifiers
            .into_iter()
            .filter_map(|(use_key, key)| use_key.then_some(key))
            .chain(std::iter::once(key))
            .collect();
        let events: Vec<_> = keys
            .iter()
            .map(|key| input(*key, false))
            .chain(keys.iter().rev().map(|key| input(*key, true)))
            .collect();
        let sent = SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize;
        if sent != events.len() {
            let failure = Error::last_os_error();
            if sent != 0 {
                let release = &events[keys.len()..];
                SendInput(
                    release.len() as u32,
                    release.as_ptr(),
                    size_of::<INPUT>() as i32,
                );
            }
            return Err(format!(
                "Windows could not send the recorder shortcut ({sent}/{} events): {failure}",
                events.len()
            ));
        }
    }
    Ok(())
}
