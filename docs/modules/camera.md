# Cameras in calls

> **File(s):** `client/src/lib/camera.ts`, `client/src/hooks/useCamera.ts`, `client/src/components/CameraStage.tsx`,
> `client/src/components/settings/CameraSettings.tsx`, `client/src/lib/picture.ts`, `client/src-tauri/src/voice/mod.rs`
> **Last reviewed:** 2026-12-27

A camera is off until its owner presses the camera button in a call. It works in voice channels and in private calls, for several
people at once, and next to a shared screen.

- **Recording:** the page opens the camera (`getUserMedia`, wish: 960x540, 24 a second), reads its pictures and compresses them to
  H.264 with the web view's own encoder. Chromium knows every camera and its formats, and its pretend camera lets the self-test run
  the real path. A whole picture every 2 seconds, and at once when somebody joins (`voice://camera-keyframe`).
- **Always the main window**, also when it is hidden: the buttons in the buddy list and in chat windows ask it (`calls.ts`, actions
  `camera` and `cameras`).
- **Sending:** `voice_send_camera` locks each picture with a key of its own (`TrackKind::Camera`; key, track and late joiners work as
  for a shared screen, `voice-video-transport.md`) and also sends it to this computer's windows (`voice://self-camera-frame`), so
  one sees oneself exactly as the others do, only mirrored.
- **Showing:** `voice://peer-camera` says whose camera is on, `voice://peer-camera-frame` carries the pictures. `CameraStage` shows
  them in the main window, or in a small window of its own (`?popout=cameras`), which gets the names from the main window.
- **It ends** with the call, when the server takes the permission away (`voice://camera-ended`), and when the camera is unplugged or
  taken by another program. It never starts again by itself.
- **Versions:** `Camera` is newer than the other kinds of track, so it needs protocol version 3 (`MIN_VERSION_FOR_CAMERA`). The server
  sends no camera event or picture to an older app; the app tells its user when the server is too old.
- **Permission:** STREAM, the same as a shared screen. The server lets a camera use at most 1 MB a second.
- **Choice of camera:** Settings > Voice > Camera, kept in the web view's storage because the numbers are this computer's own.
- **Linux:** the web view there has no such encoder; the button says that this computer cannot send a camera picture ([linux.md](linux.md)).
