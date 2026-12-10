# Liquid's broker and publishers

This directory adds what Liquid needs on top of NanoMQ to feed Liquid Context over MQTT from the BeamNG simulator and a microphone. Everything outside `liquid/` is upstream NanoMQ, the broker ChassisIQ also runs in the car.

```
BeamNG.drive ─ liquidBridge mod ─ simd ── telemetry :47101 ── simpub ──┐
                                                                       ├─► nanomq 127.0.0.1:1883 ─► contextd
default or USB microphone ──────────────────────────────── micpub ────┘
```

| Topic | Publisher | Contents |
|---|---|---|
| `liquid/v1/camera/exterior_front/jpeg` | `simpub` | the simulator's hood camera, JPEG, 640x360 at 2 fps |
| `liquid/v1/audio/cabin/pcm` | `micpub` | 16-bit mono at 48 kHz in 100 ms blocks |
| `liquid/v1/vehicle/signals` | `simpub` | 15 signals a production car exposes, VSS paths, on change and every 5 s |

[CONTRACT.md](CONTRACT.md) defines the topics, payloads, the `seq`, `gen` and `t_ns` properties, and every signal's path, unit and source.

| Path | Contents |
|---|---|
| `broker.conf` | the broker's configuration: loopback only, no WebSocket listener or HTTP API, 4 MB packets |
| `build.sh` | builds `nanomq`, `nanomq_cli`, `simpub` and `micpub` |
| `run.sh` | starts the broker and both publishers; Ctrl-C stops them |
| `liquidmq/` | the publishing code both publishers share, and the `watch` example that prints what arrives |
| `simpub/` | `simd` telemetry to the camera and signal topics |
| `micpub/` | a microphone to the audio topic |

## Setup, once

On a Mac with Apple Silicon:

```sh
brew install cmake ninja rustup
rustup default stable
liquid/build.sh
```

`build.sh` fetches NanoMQ's submodules, builds the broker and its CLI into `liquid/build/`, and the publishers into `liquid/target/release/`.

The simulator needs BeamNG.drive through BeamMac with the liquidBridge mod, and `simd` built, as [beamng-simulator's docs/SETUP.md](https://github.com/Liquid4All/beamng-simulator/blob/main/docs/SETUP.md) describes.

A Mac mini has no microphone: connect a USB microphone or headset, or use an iPhone as a Continuity microphone. `liquid/target/release/micpub --list` shows the inputs macOS offers. The first run asks for microphone permission for the terminal app that runs it.

## Running

1. Start BeamNG.drive from BeamMac and wait for the main menu.
2. Start `simd` in the beamng-simulator repository:

   ```sh
   target/release/simd --scenario scenarios/ces_demo.toml
   ```

3. Start the broker and the publishers, from this repository:

   ```sh
   liquid/run.sh                      # the default microphone
   liquid/run.sh --device "USB"       # the first input whose name contains "USB"
   liquid/run.sh --no-mic             # the simulator only
   ```

4. Check that all three topics arrive:

   ```sh
   cargo run --release --manifest-path liquid/Cargo.toml -p liquidmq --example watch -- --seconds 10
   ```

   It prints each message's topic, user properties and size, then the rate per topic: about 2 frames, 10 audio blocks and up to 10 signal messages a second.

5. Start d1's server from liquid-auto-stack (`PORT=8787 d1/serve.sh`), then contextd, from the context repository, with a deployment config whose `[liquid_mqtt]` subscribes to the broker. `apps/devcapture/config/liquidmqtt/` there has the profile and the section; add the model file, `[storage]`, `[mcp]` and `[drives] from = "media"` as context's docs/RUNNING.md says, and `[caption] cameras = ["road"]` in the model file to caption the road camera:

   ```toml
   [liquid_mqtt]
   camera = "exterior_front"
   camera_stream = "road"
   microphone = "cabin"
   audio_stream = "cabin"
   signal_source = "car"
   ```

6. Follow the current drive in a browser: what the cabin heard, with each command's intent, and what the road camera saw, newest first, refreshed every 2 seconds.

   ```sh
   python3 liquid/viewer/serve.py <the socket contextd's [mcp] names>   # then open http://127.0.0.1:8077/
   ```

   `serve.py` uses only Python's standard library, binds 127.0.0.1, and reads contextd's `get_current_drive_session` and `get_captions` over one MCP connection, reconnecting when contextd restarts. It must run as a user `[mcp] allowed_uids` lists.

`simpub` retries `simd` every second and `micpub` and `simpub` keep retrying the broker, so the order of steps 1–3 only decides when data starts.

## Limits

- `simpub` stamps a frame when it receives it from `simd`, a few milliseconds after the game captured it; `simd`'s telemetry carries no capture time.
- Messages `simd` reports as `dropped` are not counted in `simpub`'s `seq`, so they are lost without a gap.
- `micpub` reads the device's default format and converts it to 48 kHz mono itself, by linear interpolation; a device that delivers neither f32 nor i16 samples is refused.
- The broker accepts anyone on loopback and nothing else. Reaching it from another machine needs a new `bind` and authentication in `broker.conf`.
