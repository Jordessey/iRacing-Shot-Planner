//! Keep a single Windows app window for each Shot Planner data directory.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    mem::size_of,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetPropW, IsIconic,
            IsWindowVisible, MB_ICONERROR, MessageBoxW, SW_RESTORE, SetForegroundWindow, SetPropW,
            ShowWindowAsync,
        },
    },
    core::BOOL,
    w,
};

const LOCK_FILE: &str = ".shot-planner-instance.lock";

pub(crate) struct Instance {
    _lock: File,
    property: Vec<u16>,
}

impl Instance {
    pub(crate) fn claim(root: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(root)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(root.join(LOCK_FILE))?;
        let property = workspace_property(&lock)?;

        // Wait briefly if the other process is still creating its window or exiting.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match lock.try_lock() {
                Ok(()) => {
                    return Ok(Some(Self {
                        _lock: lock,
                        property,
                    }));
                }
                Err(TryLockError::WouldBlock) => {
                    let window = find_window(&property);
                    // SAFETY: Windows validates opaque handles. No pointers are dereferenced.
                    if !window.is_null() && unsafe { IsWindowVisible(window) != 0 } {
                        activate_window(window);
                        return Ok(None);
                    }
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Shot Planner is already starting or running, but its window could not be found.",
                        ));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    pub(crate) fn register_window(&self, context: &eframe::CreationContext<'_>) -> io::Result<()> {
        let handle = context.window_handle().map_err(io::Error::other)?;
        let RawWindowHandle::Win32(window) = handle.as_raw() else {
            return Err(io::Error::other(
                "Shot Planner did not get a Windows window handle.",
            ));
        };
        mark_window(window.hwnd.get() as HWND, &self.property)
    }
}

fn workspace_property(lock: &File) -> io::Result<Vec<u16>> {
    // Use the lock file's identity, so aliases of a directory select the same window.
    // SAFETY: Both calls receive the open file handle and writable structures of the specified size.
    let identity = unsafe {
        let handle = lock.as_raw_handle();
        let mut id = FILE_ID_INFO::default();
        if GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) != 0
        {
            format!(
                "{:016x}.{}",
                id.VolumeSerialNumber,
                hex::encode(id.FileId.Identifier)
            )
        } else {
            let mut legacy = BY_HANDLE_FILE_INFORMATION::default();
            if GetFileInformationByHandle(handle, &mut legacy) == 0 {
                return Err(io::Error::last_os_error());
            }
            format!(
                "{:08x}.{:08x}{:08x}",
                legacy.dwVolumeSerialNumber, legacy.nFileIndexHigh, legacy.nFileIndexLow
            )
        }
    };
    Ok(format!("Jordessey.iRacingShotPlanner.{identity}")
        .encode_utf16()
        .chain([0])
        .collect())
}

fn mark_window(window: HWND, property: &[u16]) -> io::Result<()> {
    // SAFETY: Property names are NUL-terminated, and the value is only a non-null marker.
    if unsafe { SetPropW(window, property.as_ptr(), ptr::dangling_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn find_window(property: &[u16]) -> HWND {
    struct Search<'a> {
        property: &'a [u16],
        window: HWND,
    }

    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows calls synchronously with our Search pointer.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        if unsafe { GetPropW(window, search.property.as_ptr()) }.is_null() {
            1
        } else {
            search.window = window;
            0
        }
    }

    let mut search = Search {
        property,
        window: ptr::null_mut(),
    };
    // SAFETY: The callback and its argument remain valid for this synchronous enumeration.
    unsafe { EnumWindows(Some(visit), ptr::from_mut(&mut search) as LPARAM) };
    search.window
}

fn activate_window(window: HWND) {
    // SAFETY: Windows validates the window handle and FlashWindowEx takes a valid structure.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindowAsync(window, SW_RESTORE);
        }
        if SetForegroundWindow(window) == 0 {
            FlashWindowEx(&FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd: window,
                dwFlags: FLASHW_TRAY,
                uCount: 3,
                dwTimeout: 0,
            });
        }
    }
}

pub(crate) fn show_startup_error(error: &io::Error) {
    let message: Vec<_> = format!("Could not open iRacing Shot Planner.\r\n\r\n{error}")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: The text and title are NUL-terminated and valid throughout the call.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            message.as_ptr(),
            w!("iRacing Shot Planner"),
            MB_ICONERROR,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};

    #[test]
    fn workspaces_keep_separate_locks_and_window_identifiers() {
        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                // SAFETY: This window was created by the current thread.
                unsafe { DestroyWindow(self.0) };
            }
        }

        let root = tempfile::tempdir().unwrap();
        let first_path = root.path().join("first");
        let second_path = root.path().join("second");
        let first = Instance::claim(&first_path).unwrap().unwrap();
        let second = Instance::claim(&second_path).unwrap().unwrap();
        let duplicate = File::options()
            .read(true)
            .write(true)
            .open(first_path.join(LOCK_FILE))
            .unwrap();
        assert!(matches!(
            duplicate.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        assert_eq!(workspace_property(&duplicate).unwrap(), first.property);
        assert_ne!(first.property, second.property);

        // Use a hidden test window so testing discovery never changes foreground focus.
        // SAFETY: STATIC is a predefined Win32 window class. No creation pointers are needed.
        let window = TestWindow(unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        });
        assert!(!window.0.is_null(), "{}", io::Error::last_os_error());
        mark_window(window.0, &first.property).unwrap();
        assert_eq!(find_window(&first.property), window.0);
        assert!(find_window(&second.property).is_null());

        drop(window);
        assert!(find_window(&first.property).is_null());
        drop(first);
        duplicate.try_lock().unwrap();
    }
}
