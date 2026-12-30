# iRacing Shot Planner

Plan camera cuts and forward jumps, preview them in iRacing, and record the sequence with the simulator or an external recorder. The Windows adapter connects to a replay already open in iRacing. The demo on Windows or Linux provides editable replay data and simulated capture.

## Install on x64 Windows

Download the Windows x64 setup executable and its SHA-256 file from the GitHub release. Run the installer, open a saved iRacing replay, and launch **iRacing Shot Planner** from the Start menu. The installer is unsigned and installs for the current user. Uninstall it from Windows Settings. Saved projects and preferences stay in the application data directory.

## Build and run

Install Rust with [rustup](https://rustup.rs/). This repository pins Rust 1.92. On Windows, install Visual Studio Build Tools with the **Desktop development with C++** workload and a Windows SDK. Use a supported OpenGL driver. Linux development uses an X11 display and OpenGL, including Mesa software rendering.

```sh
cargo test --locked
cargo build --locked --release
cargo run --locked -- --demo
```

On Windows, launch `target/release/iracing-shot-planner.exe` with an iRacing replay open. Launch iRacing, Shot Planner, and your recorder under the same account and Windows privilege level. The application requires no service, account credentials, or iRacing API key.

## Plan a sequence

1. Use the ruler and playback controls at the bottom of **Sequence** to reach the desired frame. Enter a frame directly, use the frame step buttons, or choose a destination type in the **Navigate by** menu. The ruler uses hours, minutes, seconds, and frames at 60 replay frames per second.
2. In **Sequence**, choose **Add Action → Camera cut**, select a car and a camera or group, and click **Add event**. Select a row to edit its frame, target, or enabled state. Double-click it or select **Go to event** to preview the saved choice.
3. Choose **Add Action → Jump to Next Sequence Action** to jump forward to the next enabled camera or recording action. A jump without a destination stays inactive. Existing frame-skip events use this name when opened.
4. Rewind and use the blue play button to start preview, or press Play in iRacing with the project loaded. Starting between cuts restores the latest shot. Preview leaves recorder controls idle.
5. Use **Camera groups** to choose the cameras, timing, and camera order separately. Set a fixed interval of 5–60 seconds, or choose a random minimum and maximum between 5 and 120 seconds (for example, 15–90 seconds). Shot Planner picks a new wait inside that range for every camera change. Existing fixed intervals under 5 seconds load as 5 seconds, and existing random intervals load with a 5–6-second range. **Sequential** loops in list order. **Random** chooses any member other than the current one. Each activation starts on the first camera, uses the cut’s selected driver or focus mode, and continues rotating until another cut takes over or playback stops.

In a camera cut, choose **Most Exciting**, **Crashes**, or **Leader** under **Driver / focus** to let iRacing choose the subject. These options work with a single camera or a rotating group. To jump to an incident, set **Navigate by → Incident** and use **Previous** or **Next**. The replay determines which incidents are available.

Space starts or pauses preview, Left and Right step one frame, and Ctrl+S saves. Tab and Shift+Tab move focus through the editor. On narrow windows the inspector moves below the event list.

### Save, resume, and import

Live replay projects open and save automatically by iRacing subsession ID when available. Demo projects save separately. **File → Save as** accepts a full or relative path and a title for the portable JSON project. Use **Open project** to resume an explicitly saved file, including while the simulator is disconnected. Use **Import legacy timeline** for a file from the original application's Saves directory. Review the imported cuts and save the project in the new format.

On Windows, the default data directory is `%LOCALAPPDATA%/iRacing Shot Planner`. On Linux it is `$XDG_DATA_HOME/iracing-shot-planner` or `~/.local/share/iracing-shot-planner`. Use `--data-dir PATH` for isolated projects and settings.

## Configure capture

The camera icon in the replay toolbar requests a screenshot from iRacing without interrupting playback or recording. Enable video and screen capture in iRacing. Demo mode simulates the request.

- **iRacing capture.** Enable video and screen capture in the simulator and restart it if needed. Select **iRacing capture** in Settings. SDK commands are the default. To use key bindings instead, enable **Use recording hotkeys instead of SDK commands** and capture Start and Stop. iRacing must receive those keys. Footage is saved under `Documents/iRacing/videos`.
- **OBS Studio.** In OBS 28 or newer, go to **Tools → WebSocket Server Settings** and enable the WebSocket server. Select **OBS Studio** in Shot Planner, enter the OBS port (default `4455`) and password if required, then click **Test connection** and save. Shot Planner connects to OBS on the same computer. It saves the port and keeps the password in memory until the app closes.
- **NVIDIA ShadowPlay.** Enable recording in the NVIDIA overlay. Choose **NVIDIA ShadowPlay** in Shot Planner and record the matching shortcut. If NVIDIA intercepts the keypress, click **Type shortcut**, enter the binding (for example, `F21`), and click **Apply shortcut**. For a toggle, set the same key for Start and Stop, then save settings. The default is Alt+F9 for both.

From **Add action**, add **Start Recording** and **Stop Recording** at the frames where you want the capture to begin and end. Rewind before Start Recording and select **Run with Recording**. In short, narrow windows the capture actions are in the toolbar's **Recording** menu. A stop event ends capture while replay playback and camera changes continue. The toolbar can still stop capture manually. Stopping the sequence, closing the app, or losing the replay connection attempts to stop capture as cleanup. OBS status is confirmed over WebSocket. Shortcut-based recorder status reports that Shot Planner sent the requested shortcut.

## Build an installer and draft a release

GitHub Actions uses the Rust toolchain pinned in this repository, runs the tests on x64 Windows, compiles the app for `x86_64-pc-windows-msvc`, and checks that the installer installs and removes the executable. A manual workflow run produces a downloadable artifact. Push a version tag matching the Cargo package version, such as `v0.1.10`, to create a draft GitHub release with the installer and SHA-256 file. Review the draft before publishing.

To package locally on x64 Windows, install Inno Setup 7, build with `cargo build --locked --release --target x86_64-pc-windows-msvc`, and run `ISCC /DAppVersion=0.1.10 installer/shot-planner.iss` from the repository root. Replace the version argument when the Cargo package version changes. The setup executable is written to `dist`.

## Windows acceptance checks

The Linux demo, automated tests, and Windows cross-target checks exercise different parts of the application. Live operation requires Windows, an iRacing installation, a replay, and the selected recorder.

1. Open a saved replay and connect. Check the driver list, a custom camera, exact frame seek, and lap/session navigation. Open another replay and verify that it loads its corresponding project.
2. Preview a single four-camera group using playback from both Shot Planner and iRacing. Verify sequential wrapping and random selection, then test a jump to a later action. Check the visible destination and repeat from an intermediate frame. Replay spooling can delay seeks. If iRacing fails to confirm a long seek, disable replay spooling for editing and restart the simulator. This can limit replay size for live sessions.
3. Add explicit Start and Stop Recording events. Test native iRacing recording, OBS with WebSocket enabled, and ShadowPlay with F22 for both. Check the files and verify that playback continues after the stop action.
4. Compare release-build CPU and memory with the original director on the same Windows host, replay, and recorder settings before claiming a performance improvement.

See the [architecture and source analysis](docs/DESIGN.md) and [feature checklist](docs/FEATURES.md). The original WPF reference is MIT-licensed, copyright Ashley Kendall. The Windows protocol fields were cross-checked against [pyirsdk](https://github.com/kutu/pyirsdk/blob/master/irsdk.py).
