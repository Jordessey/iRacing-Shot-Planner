# iRacing Shot Planner

Plan camera cuts and forward skips, preview them in iRacing, and record the sequence with the simulator or an external recorder. The Windows adapter connects to a replay already open in iRacing. The demo on Windows or Linux provides editable replay data and simulated capture.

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

1. Use the ruler, frame entry, frame steps, or Navigate menu to reach the desired frame. The ruler uses minutes, seconds, and frames at 60 replay frames per second.
2. Select **Camera cut**, choose a car and a camera or group, and add the event. Select a row to edit its frame, target, or enabled state. Double-click it or select **Go to event** to preview the saved choice.
3. Add a **Frame skip** to jump forward. The next enabled camera cut, including a group cut, sets the destination. A skip without a destination remains inactive.
4. Rewind and select **Preview**. Starting between cuts restores the latest shot. Playback applies skips that it crosses after starting.
5. Use **Camera groups** to name a group and order its cameras. Choose a fixed interval of 3–6 seconds or random timing in the same range. Members loop in order, the car comes from the cut, and each activation starts with the first camera. Random mode samples a fresh interval on every change.

Space starts or pauses preview, Left and Right step one frame, and Ctrl+S saves. Tab and Shift+Tab move focus through the editor. On narrow windows the inspector moves below the event list.

### Save, resume, and import

Live replay projects open and save automatically by iRacing subsession ID when available. Demo projects save separately. **Project → Save as** accepts a full or relative path and a title for the portable JSON project. Use **Open project** to resume an explicitly saved file, including while the simulator is disconnected. Use **Import legacy timeline** for a file from the original application's Saves directory. Review the imported cuts and save the project in the new format.

On Windows, the default data directory is `%LOCALAPPDATA%/iRacing Shot Planner`. On Linux it is `$XDG_DATA_HOME/iracing-shot-planner` or `~/.local/share/iracing-shot-planner`. Use `--data-dir PATH` for isolated projects and settings.

## Configure capture

- **iRacing capture.** Enable **Video and screen capture** in the simulator and restart it if needed. Select **iRacing capture** in Settings. iRacing saves footage under `Documents/iRacing/videos`. Configure quality and format in iRacing's `app.ini`.
- **OBS Studio.** Set global Start and Stop Recording hotkeys in OBS and allow them when its window is unfocused. Select **OBS Studio** in Shot Planner, click **Record shortcut** for each binding, press the combination, then save. Supported combinations use Ctrl, Shift, or Alt with letter, digit, function, or navigation keys. Match the bindings in both applications. Use an identical binding when OBS is configured to toggle. The default for both is Ctrl+Shift+R. Start OBS before recording.
- **NVIDIA ShadowPlay.** Enable NVIDIA recording and set its recording toggle to Alt+F9. Start the NVIDIA overlay before using this mode. This adapter follows the original application's helper process and shortcut, which may differ in current NVIDIA software.

Move to the start point and select **Record**. The iRacing adapter waits for the simulator to report capture active before starting playback. External recorder status reports that the shortcut was sent. With final-cut stopping enabled, the worker sends the final cut before it pauses and stops capture. Select **Stop capture only** to keep previewing.

## Build an installer and draft a release

GitHub Actions uses the Rust toolchain pinned in this repository, runs the tests on x64 Windows, compiles the app for `x86_64-pc-windows-msvc`, and checks that the installer installs and removes the executable. A manual workflow run produces a downloadable artifact. Push a version tag matching the Cargo package version, such as `v0.1.0`, to create a draft GitHub release with the installer and SHA-256 file. Review the draft before publishing.

To package locally on x64 Windows, install Inno Setup 7, build with `cargo build --locked --release --target x86_64-pc-windows-msvc`, and run `ISCC /DAppVersion=0.1.0 installer/shot-planner.iss` from the repository root. Replace the version argument when the Cargo package version changes. The setup executable is written to `dist`.

## Windows acceptance checks

The Linux demo, automated tests, and Windows cross-target checks exercise different parts of the application. Live operation requires Windows, an iRacing installation, a replay, and the selected recorder.

1. Open a saved replay and connect. Check the driver list, a custom camera, exact frame seek, and lap/session navigation. Open another replay and verify that it loads its corresponding project.
2. Preview two cuts, a long skip, and a three-camera group. Check the visible destination and repeat from an intermediate frame. Replay spooling can delay seeks. If iRacing fails to confirm a long seek, disable replay spooling for editing and restart the simulator. This can limit replay size for live sessions.
3. Record to iRacing, then OBS with distinct non-default start and stop bindings. Verify the resulting files and final cut. Disconnect iRacing during an OBS capture and verify OBS stops. Check ShadowPlay separately if used.
4. Compare release-build CPU and memory with the original director on the same Windows host, replay, and recorder settings before claiming a performance improvement.

See the [architecture and source analysis](docs/DESIGN.md) and [feature checklist](docs/FEATURES.md). The original WPF reference is MIT-licensed, copyright Ashley Kendall. The Windows protocol fields were cross-checked against [pyirsdk](https://github.com/kutu/pyirsdk/blob/master/irsdk.py).
