# Feature checklist

| Requirement | Implementation | Verification and remaining work |
| --- | --- | --- |
| Add, update, enable, disable, remove, and clear cuts, jumps, and recording actions | Sequence tab and event inspector | Linux desktop smoke test added a cut and reopened it. Sequencing logic has automated tests. |
| Driver selection and standard or custom cameras | Cuts resolve by simulator camera group name and raw car number | Demo tested. Simulator catalogs and cuts require live Windows validation. |
| Jump to Next Sequence Action | Next enabled camera or recording action sets the destination. Worker waits for matching paused telemetry before executing it. | Ordering, skipped samples, disabled cuts, trailing skips, and timeout tested. Real replay and spooling checks remain. |
| Replay navigation and preview | Ruler, exact frame, frame steps, speeds, lap/session searches, event and driver stepping | Demo transport and message packing tested. Live replay searches require Windows. |
| Automatic camera groups | Create, rename, reorder, remove, save, and select groups on cuts. Fixed or random 3–6-second timing, independent sequential or random camera order and cut priority. | Tests cover four-camera looping during replay transport, random order without consecutive repeats, and both interval modes. Groups are project-local. |
| Per-replay projects and legacy saves | Subsession JSON, explicit save/open, atomic writes, importer for the original numeric timeline schema | Round-trip, invalid update, corruption, and legacy fixture tested. Legacy duplicate-frame files require manual resolution. |
| Native iRacing recording | Timeline Start and Stop actions, SDK commands with capture-state checks or custom hotkeys, simulator UI restoration | Simulated SDK state and message packing tested. Live capture and output files remain unverified. |
| OBS recording and configurable hotkeys | Independent captured bindings, persist/reset/clear, duplicate and conflict warnings, Win32 dispatch | Linux desktop smoke test captured a shortcut and verified it after restart. Settings conflicts and demo recording have automated tests. Live OBS shortcut delivery and recording remain unverified. |
| NVIDIA ShadowPlay | Legacy and current NVIDIA overlay process checks, per-recorder hotkeys with Alt+F9 defaults | Windows adapter cross-checked. Current NVIDIA variants and capture require live testing. |
| UI and preferences | Resizable desktop workbench, keyboard controls, playback and capture indicators, window and driver preferences | Linux native demo. Windows display scaling and assistive technology require validation. |
| Reliability and resource management | Bounded worker input, SDK range checks, session metadata caching, atomic JSON, bounded seek/capture confirmation | Long-timeline and worker tests. CPU and memory comparison against the original requires the same Windows host and replay. |
