# Screen sharing: capture and compression

> **File(s):** `client/src-tauri/src/display.rs`, `client/src-tauri/src/display_wgc.rs`, `client/src-tauri/src/gpu_video.rs`, `client/src-tauri/src/video_encoder.rs`, `client/src-tauri/src/screenshare.rs`, `client/src/components/settings/VideoEncoderSettings.tsx`, `client/src/components/ScreensharePreview.tsx`
> **Layer:** Tauri command / Frontend component
> **Last reviewed:** 2026-12-27

## Purpose

Takes the picture of a screen or window, shrinks it to the chosen size and compresses it to H.264, on the graphics card
or with the processor. How the result reaches friends is in `voice-video-transport.md`; this file ends at `EncodedFrame`.

```
Windows Graphics Capture -> Pace (is this one due?)
  graphics card:  Shrinker (video processor: scale, NV12) -> GpuEncoder (Media Foundation) -> EncodedFrame
  processor:      copy to normal memory -> downscale_nearest -> H264Encoder (openh264)     -> EncodedFrame
```

## Who compresses: the setting and the way back

Settings > Voice > "Screen sharing uses": **Graphics card** (default) or **Processor**, setting key `video_encoder`
(`"gpu"` / `"cpu"`), kept per computer (`accounts.rs::COMPUTER_SETTINGS`). It counts from the next sharing.

With the graphics card chosen, any failure leads to the processor, at the start or in the middle of a sharing:
- the capture cannot shrink on the card: it says so in `video_encoder::REFUSED` and hands over ordinary pictures;
- the encoder cannot start, stops answering or gives nothing back: `VideoEncoder` calls `GpuFrame::refuse()`, the capture
  reads that and hands over ordinary pictures from the next one on, and the processor starts with a keyframe, made of the very
  picture the card could not do (`GpuFrame::read`): on a still screen no other would come.

It stays that way until the sharing ends. `voice://share-encoder` (`{ by, name, instead }`) goes out when it is known who
does it and when that changes; `instead` is the reason when it is not what was chosen. The voice bar then shows a line
(`useVoice.shareByProcessor`), and the setting shows the reason.

## `DisplayBackend` (`display.rs`)

`enumerate_sources`, `start_capture(source_id, DisplayFormat) -> Receiver<VideoFrame>`, `stop_capture`, `backend_name`.
`make_display_backend()` picks `WgcDisplayBackend` on Windows and `MockDisplayBackend` (a moving gradient with a counter)
elsewhere or with `FARDER_DISPLAY_BACKEND=mock`.

- **`DisplayFormat`**: `fps`, `max_width`, `max_height`, and `gpu`: leave the pictures on the graphics card.
- **`VideoFrame`**: with `gpu: None`, packed RGBA (`stride == width * 4`). With `gpu: Some`, `pixels` is empty and the
  picture is a texture that already has the final size. `GpuFrame` cannot exist outside Windows.
- **`Pace`**: which of the pictures that come in are used, so that there are `fps` a second however fast the screen is. A
  picture up to a quarter interval early counts, otherwise 30 of a 60 Hz screen would become 20.
- **`fit_dims`**: largest size that fits, never larger than the original. H.264 needs even sides, so callers clear the last bit.

### Windows (`display_wgc.rs`)

The `windows-capture` crate, RGBA, on its own thread. `on_frame_arrived` asks `Pace` first, before anything is copied.
Windows only delivers a picture when something changed, so a stop flag alone would never be seen: `stop_capture` ends the
session from outside through `CaptureControl::stop()`.

## The graphics card (`gpu_video.rs`, Windows only)

- **`Shrinker`**: Direct3D 11 video processor, for one size in and one out (made anew when a window is resized). Scales and
  converts to NV12, BT.709 limited range, into one of 8 textures. A texture is free again when nobody holds its `GpuFrame`;
  with none free the encoder is behind and the picture is left out.
- **`GpuEncoder`**: the first hardware H.264 encoder that works with the card that draws the screen (NVIDIA, AMD and Intel all
  come through Media Foundation). They are asynchronous: unlock, then one picture in for every `METransformNeedInput`.
  Baseline profile, no B-frames, low latency, constant bitrate, a keyframe every 2 seconds.
- Friends with an older Farder must be able to watch, so the stream has to look like that of openh264: SPS and PPS are put
  before a keyframe when the card leaves them out, and whether it is a keyframe is read from the stream, not believed.
- `LARGEST`: cards do not go beyond 4096 pixels a side for H.264, so "Source" of a wider screen is shrunk to that.
- Some cards give a picture back only when the next one comes in (`late`).
- `mfplat.dll` is loaded when needed. Windows "N" does not have it, and a program linked to it would not start there.
- It uses `windows` 0.62 (as `windows-062`), the version `windows-capture` hands its textures over in; the rest of the app uses 0.58.

## The processor (`video_encoder.rs`)

`H264Encoder` wraps `openh264`: packed RGBA -> planar YUV -> Annex-B with SPS/PPS before each keyframe. It refuses padded
rows, and takes no more than 3840x2160 (or upright 2160x3840): `VideoEncoder` shrinks anything larger. `VideoEncoder` is what the encode loop uses: it looks at each picture and takes the card or the processor.
Both encoders must stay on the thread that made them.

## The encode loop (`screenshare.rs::run_encode_loop`)

Runs on its own thread until `stop` is set or the capture ends. The first picture is a keyframe; `force_keyframe` asks for
another when a viewer joins, and it is asked for again until one was really made. An encode error drops that picture.
A still screen delivers no pictures at all. So when nothing has moved for 200 ms the last picture is sent once more, again
whenever a viewer joins. Whether it moves or not, a whole one goes out every 2 seconds at least: a viewer who missed a part of the
last one would see nothing otherwise. Whole pictures up to 256 KB are sent twice (`voice/send_video.rs`), because a single lost
datagram makes them useless; the receiver shows them once. A picture that openh264 skipped (too much moved for the bitrate) is
empty and is not sent: it would stop the viewer's decoder.

## Commands

`get_video_encoder`, `set_video_encoder`, `start_screenshare_preview`, `stop_screenshare_preview`: see `tauri-commands.md`.
The preview is a sharing to yourself: the same capture and loop, 3 Mbit/s, one at a time (`ACTIVE`).

---

## `screenshare:frame` event

Emitted by `start_screenshare_preview`'s encode thread for each encoded frame.
See `docs/modules/tauri-bridge.md` for the full event catalog entry.

| Field | Type | Description |
|---|---|---|
| `data` | `string` | Base64-encoded Annex-B H.264 frame (SPS/PPS inline before IDR) |
| `key` | `boolean` | True if this is a keyframe (IDR/I) |
| `ts` | `number` | Capture timestamp in milliseconds (monotonic since capture started) |

---

## WebCodecs viewer (`ScreensharePreview.tsx`)

React component. Listens for `screenshare:frame` events, decodes via the
browser's `VideoDecoder` API (WebCodecs), and paints to a `<canvas>`.

**Codec string:** `"avc1.42E033"` — Constrained Baseline, level 5.1, the same as for a real sharing.

**Annex-B mode:** `decoder.configure()` is called WITHOUT a `description` field.
This is correct for Annex-B input (start-code-prefixed NALs). Passing a
`description` (the AVCC/MP4 extradata form) would cause the decoder to expect a
length-prefixed stream and reject the Annex-B output of both encoders.

**Key-first gate:** the decoder must start on a keyframe. The component tracks
`gotKeyRef` and silently drops all delta frames until the first keyframe is seen.
Once a keyframe arrives it is decoded and subsequent deltas are accepted.

**ms to µs conversion:** `EncodedVideoChunk.timestamp` is in microseconds;
`EncodedFrame.timestamp_ms` is in milliseconds. The component multiplies by 1000.

**Decoder lifecycle:** created in `start()`, configured, then stored in a `useRef`.
The event listener (wired in a separate `useEffect`) reads `decoderRef.current`
on each frame. `stop()` calls `dec.close()` and clears the ref.

**Mount location:** imported and rendered in `VoiceSettings.tsx` as a
section. Labelled "Try screen sharing" there; the real sharing is `ScreenShareStage.tsx`.

**Bridge wrappers:** `startScreensharePreview(fps, maxWidth, maxHeight)` and
`stopScreensharePreview()` in `client/src/lib/tauri-bridge.ts`.

---

## State it owns

| Field | Type | What it tracks, when it's mutated |
|---|---|---|
| `ACTIVE` (static) | `OnceLock<Mutex<Option<ActivePreview>>>` | The single active preview (stop flag + backend); set by `start_screenshare_preview`, cleared by `stop_screenshare_preview` |
| `decoderRef` | `React.MutableRefObject<VideoDecoder \| null>` | The active WebCodecs decoder; set in `start()`, cleared in `stop()` |
| `gotKeyRef` | `React.MutableRefObject<boolean>` | True once a keyframe has been received; gates delta decoding |

## Events emitted

| Event name | Payload shape | Who listens |
|---|---|---|
| `"screenshare:frame"` | `{ data: string, key: boolean, ts: number }` | `ScreensharePreview.tsx` → WebCodecs `VideoDecoder` |

## Events / requests consumed

| Event | Source | What this module does with it |
|---|---|---|
| `"screenshare:frame"` | `start_screenshare_preview` encode thread | Decodes the Annex-B chunk via WebCodecs; paints the canvas |

## How it is tested

- `cargo test`: the loop, `Pace`, sizes, a still picture, the processor.
- `scripts/selftest/gpu-video` (Windows, `cargo run`): the real `Shrinker` and `GpuEncoder` with pictures made there. Decodes
  with openh264 and checks colours, sizes, keyframes and headers, and measures the work of both ways.
- Self-test `voice`: one app shares, the other decodes with WebCodecs as the app does, once per encoder, and a viewer who comes later.

## Known gotchas

- **No `description`** in `VideoDecoder.configure()`: with one it expects another format than Annex-B.
- **A decoder must start with a keyframe**: viewers drop everything before the first.
- **Cards limit how many encoders run at once** (some NVIDIA cards, a few). Farder closes its old one before it opens another.
