# The `liquid/v1` MQTT contract

What Liquid's publishers send through this broker for Liquid Context to ingest: exterior camera frames, cabin microphone audio and vehicle signals. `simpub` publishes the camera and the signals from the BeamNG simulator's `simd`; `micpub` publishes a microphone. A car's own publishers can send the same topics.

## Transport

- MQTT 5, plain TCP, to `127.0.0.1:1883` (see [broker.conf](broker.conf)).
- QoS 0, retain off, clean start. A late or reconnecting subscriber gets only what is published after it subscribes.
- Topics are versioned. A change to a topic, a payload or a property that a subscriber would misread gets a new version (`liquid/v2/...`); adding a signal path does not.

## Properties on every message

Every message carries these MQTT 5 user properties, all decimal integers as text:

| Property | Meaning |
|---|---|
| `seq` | Counts the messages of this topic from this publisher, from 0 in each generation, with no gaps. A gap is a lost message. |
| `gen` | The publisher's generation. It changes each time the publisher starts, or its source restarts (for `simpub`, each time `simd`'s link to the game returns); `seq` then restarts at 0. |
| `t_ns` | When the item was captured, in nanoseconds on the publishing host's clock: `CLOCK_MONOTONIC` on macOS, `CLOCK_BOOTTIME` on Linux, the clocks Liquid Context calls the host clock. It is comparable only on the host that published it. |

## Topics

### `liquid/v1/camera/<camera>/jpeg`

One camera frame. The payload is the JPEG file's bytes, not base64.

| Extra property | Meaning |
|---|---|
| `width`, `height` | The image's size in pixels. |

`<camera>` names the camera's position on the vehicle. `simpub` publishes `exterior_front`, the simulator's hood camera looking ahead, at `simd`'s `[camera]` size and rate (640x360, 2 fps by default). Its `t_ns` is when `simpub` received the frame, a few milliseconds after the game captured it.

### `liquid/v1/audio/<microphone>/pcm`

One block of microphone audio. The payload is interleaved signed 16-bit little-endian samples.

| Extra property | Meaning |
|---|---|
| `rate` | Samples per second per channel. |
| `channels` | Channels in the block. |
| `first_frame` | The index of the block's first sample frame since this generation began; with `rate`, it places blocks without gaps or overlaps. |

`<microphone>` names the microphone's place: `micpub` publishes `cabin`, by default at 48000 Hz, 1 channel, 100 ms blocks (9600 bytes). `t_ns` is the capture time of the block's first sample.

### `liquid/v1/vehicle/signals`

Vehicle signal values. The payload is one JSON object mapping signal paths to values:

```json
{"Vehicle.Speed": 42.1, "Vehicle.Powertrain.Transmission.SelectedGear": "D"}
```

A message holds only the signals that changed by at least their step since the last message, except that every 5 seconds a message holds every signal, so a new subscriber has the whole state within 5 seconds. `t_ns` is when the values were read. A message is sent at most 10 times a second.

The signals are those a production car exposes, named after [COVESA VSS](https://covesa.github.io/vehicle_signal_specification/):

| Path | Type | Unit | Step | From `simd` |
|---|---|---|---|---|
| `Vehicle.Speed` | float | km/h | 0.1 | `electrics.wheelspeed` m/s x 3.6 |
| `Vehicle.Powertrain.Transmission.SelectedGear` | string | `P` `R` `N` `D` `S` or a gear number | any change | `electrics.gear` |
| `Vehicle.Powertrain.TractionMotor.Speed` or `Vehicle.Powertrain.CombustionEngine.Speed` | float | rpm | 10 | `electrics.rpmTacho`, by the vehicle's energy type |
| `Vehicle.Chassis.Accelerator.PedalPosition` | float | percent 0-100 | 1 | `electrics.throttle_input` x 100 |
| `Vehicle.Chassis.Brake.PedalPosition` | float | percent 0-100 | 1 | `electrics.brake_input` x 100 |
| `Vehicle.Chassis.SteeringWheel.Angle` | float | degrees, positive to the right | 0.5 | `electrics.steering` |
| `Vehicle.TraveledDistance` | float | km | 0.01 | `electrics.odometer` m / 1000 |
| `Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed` or `Vehicle.Powertrain.FuelSystem.RelativeLevel` | float | percent 0-100 | 0.1 | `energy` main battery ratio, or `electrics.fuel`, x 100 |
| `Vehicle.Body.Lights.Beam.Low.IsOn` | bool | | any change | `electrics.lowbeam` |
| `Vehicle.Body.Lights.Beam.High.IsOn` | bool | | any change | `electrics.highbeam` |
| `Vehicle.Body.Lights.DirectionIndicator.Left.IsSignaling` | bool | | any change | `electrics.signal_left_input` or hazard on |
| `Vehicle.Body.Lights.DirectionIndicator.Right.IsSignaling` | bool | | any change | `electrics.signal_right_input` or hazard on |
| `Vehicle.Body.Lights.Hazard.IsSignaling` | bool | | any change | `electrics.hazard_enabled` |
| `Vehicle.Cabin.Door.Row{1,2}.{DriverSide,PassengerSide}.IsLocked` | bool | | any change | `cabin.doors_locked`, the same for all four |
| `Vehicle.Cabin.Door.Row{1,2}.{DriverSide,PassengerSide}.Window.Position` | float | percent open 0-100 | 1 | `cabin.windows` FL, FR, RL, RR x 100; driver side is left |
| `Vehicle.Cabin.Sunroof.Position` | float | percent open 0-100 | 1 | `cabin.sunroof` x 100 |
| `Vehicle.Cabin.HVAC.AmbientAirTemperature` | float | Celsius | 0.1 | `cabin.temp_c` |
| `Vehicle.Body.Windshield.Front.Wiping.Mode` | string | `OFF` `INTERVAL` `SLOW` `FAST` `RAIN_SENSOR` | any change | `cabin.wipers.mode` off, int, low, high, auto |
