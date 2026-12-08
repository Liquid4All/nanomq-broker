//! Maps `simd`'s vehicle and cabin snapshot to the `liquid/v1/vehicle/signals` paths a production
//! car exposes, and keeps what was last published so only changes go out (CONTRACT.md).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// How often every signal is published, changed or not, in nanoseconds.
const FULL_EVERY_NS: u64 = 5_000_000_000;

const DOORS: [(&str, &str); 4] = [
    ("FL", "Row1.DriverSide"),
    ("FR", "Row1.PassengerSide"),
    ("RL", "Row2.DriverSide"),
    ("RR", "Row2.PassengerSide"),
];

/// One signal's value; a number carries the step it must change by to be published again.
#[derive(Clone, PartialEq)]
enum Reading {
    Number(f64, f64),
    Bool(bool),
    Text(String),
}

impl Reading {
    fn differs(&self, last: &Self) -> bool {
        match (self, last) {
            (Self::Number(a, step), Self::Number(b, _)) => (a - b).abs() >= *step,
            _ => self != last,
        }
    }

    fn json(&self, step_rounding: bool) -> Value {
        match self {
            Self::Number(v, step) if step_rounding => {
                let rounded = (v / step).round() * step;
                serde_json::Number::from_f64((rounded * 1e6).round() / 1e6)
                    .map_or(Value::Null, Value::Number)
            }
            Self::Number(v, _) => {
                serde_json::Number::from_f64(*v).map_or(Value::Null, Value::Number)
            }
            Self::Bool(b) => Value::Bool(*b),
            Self::Text(t) => Value::String(t.clone()),
        }
    }
}

/// The last published value of each signal.
#[derive(Default)]
pub struct Signals {
    last: BTreeMap<String, Reading>,
    last_full_ns: Option<u64>,
}

impl Signals {
    /// Forgets what was published, so the next snapshot is published whole.
    pub fn restart(&mut self) {
        self.last.clear();
        self.last_full_ns = None;
    }

    /// Returns the JSON object to publish for `data`, `simd`'s state snapshot, or `None` when
    /// nothing changed by its step and no full publish is due.
    pub fn update(&mut self, data: &Value, now_ns: u64) -> Option<Value> {
        let current = read(data);
        let full = self
            .last_full_ns
            .is_none_or(|t| now_ns.saturating_sub(t) >= FULL_EVERY_NS);
        let mut out = Map::new();
        for (path, reading) in &current {
            if full || self.last.get(path).is_none_or(|last| reading.differs(last)) {
                out.insert(path.clone(), reading.json(true));
                self.last.insert(path.clone(), reading.clone());
            }
        }
        if full {
            self.last_full_ns = Some(now_ns);
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }
}

/// Reads every signal `data` carries; a signal whose source field is missing is left out.
fn read(data: &Value) -> BTreeMap<String, Reading> {
    let e = &data["electrics"];
    let cabin = &data["cabin"];
    let on = |v: &Value| v.as_f64().map(|x| x > 0.5).or_else(|| v.as_bool());
    let mut out = BTreeMap::new();
    let mut num = |path: &str, value: Option<f64>, step: f64| {
        if let Some(v) = value.filter(|v| v.is_finite()) {
            out.insert(path.to_owned(), Reading::Number(v, step));
        }
    };

    num(
        "Vehicle.Speed",
        e["wheelspeed"].as_f64().map(|v| v * 3.6),
        0.1,
    );
    let electric = data["energy"].as_object().is_some_and(|tanks| {
        tanks
            .values()
            .any(|t| t["type"].as_str() == Some("electricBattery"))
    });
    let engine = if electric {
        "Vehicle.Powertrain.TractionMotor.Speed"
    } else {
        "Vehicle.Powertrain.CombustionEngine.Speed"
    };
    num(engine, e["rpmTacho"].as_f64(), 10.0);
    num(
        "Vehicle.Chassis.Accelerator.PedalPosition",
        e["throttle_input"].as_f64().map(|v| v * 100.0),
        1.0,
    );
    num(
        "Vehicle.Chassis.Brake.PedalPosition",
        e["brake_input"].as_f64().map(|v| v * 100.0),
        1.0,
    );
    num(
        "Vehicle.Chassis.SteeringWheel.Angle",
        e["steering"].as_f64(),
        0.5,
    );
    num(
        "Vehicle.TraveledDistance",
        e["odometer"].as_f64().map(|m| m / 1000.0),
        0.01,
    );
    if electric {
        let ratio = data["energy"]
            .as_object()
            .and_then(|tanks| {
                tanks
                    .values()
                    .find(|t| t["type"].as_str() == Some("electricBattery"))
            })
            .and_then(|t| t["ratio"].as_f64());
        num(
            "Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed",
            ratio.map(|r| r * 100.0),
            0.1,
        );
    } else {
        num(
            "Vehicle.Powertrain.FuelSystem.RelativeLevel",
            e["fuel"].as_f64().map(|r| r * 100.0),
            0.1,
        );
    }
    num(
        "Vehicle.Cabin.Sunroof.Position",
        cabin["sunroof"].as_f64().map(|v| v * 100.0),
        1.0,
    );
    num(
        "Vehicle.Cabin.HVAC.AmbientAirTemperature",
        cabin["temp_c"].as_f64(),
        0.1,
    );
    for (corner, door) in DOORS {
        num(
            &format!("Vehicle.Cabin.Door.{door}.Window.Position"),
            cabin["windows"][corner].as_f64().map(|v| v * 100.0),
            1.0,
        );
    }

    if let Some(gear) = e["gear"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| e["gear"].as_i64().map(|g| g.to_string()))
    {
        out.insert(
            "Vehicle.Powertrain.Transmission.SelectedGear".into(),
            Reading::Text(gear),
        );
    }
    let hazard = on(&e["hazard_enabled"]);
    let mut flag = |path: &str, value: Option<bool>| {
        if let Some(v) = value {
            out.insert(path.to_owned(), Reading::Bool(v));
        }
    };
    flag("Vehicle.Body.Lights.Beam.Low.IsOn", on(&e["lowbeam"]));
    flag("Vehicle.Body.Lights.Beam.High.IsOn", on(&e["highbeam"]));
    flag("Vehicle.Body.Lights.Hazard.IsSignaling", hazard);
    flag(
        "Vehicle.Body.Lights.DirectionIndicator.Left.IsSignaling",
        on(&e["signal_left_input"]).map(|l| l || hazard == Some(true)),
    );
    flag(
        "Vehicle.Body.Lights.DirectionIndicator.Right.IsSignaling",
        on(&e["signal_right_input"]).map(|r| r || hazard == Some(true)),
    );
    let locked = cabin["doors_locked"].as_bool();
    for (_, door) in DOORS {
        flag(&format!("Vehicle.Cabin.Door.{door}.IsLocked"), locked);
    }

    let wiping = match cabin["wipers"]["mode"].as_str() {
        Some("off") => Some("OFF"),
        Some("int") => Some("INTERVAL"),
        Some("low") => Some("SLOW"),
        Some("high") => Some("FAST"),
        Some("auto") => Some("RAIN_SENSOR"),
        _ => None,
    };
    if let Some(mode) = wiping {
        out.insert(
            "Vehicle.Body.Windshield.Front.Wiping.Mode".into(),
            Reading::Text(mode.into()),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(speed_ms: f64, locked: bool) -> Value {
        json!({
            "electrics": {"wheelspeed": speed_ms, "gear": "D", "rpmTacho": 1500.0, "throttle_input": 0.25,
                "brake_input": 0.0, "steering": -12.0, "odometer": 12346.0, "lowbeam": 1.0, "highbeam": 0.0,
                "signal_left_input": 0.0, "signal_right_input": 1.0, "hazard_enabled": 0.0},
            "energy": {"mainBattery": {"type": "electricBattery", "ratio": 0.8, "remaining": 40.0}},
            "cabin": {"doors_locked": locked, "windows": {"FL": 0.5, "FR": 0.0, "RL": 0.0, "RR": 0.0},
                "sunroof": 0.2, "temp_c": 22.04, "wipers": {"mode": "auto", "effective": "off"}}
        })
    }

    #[test]
    fn first_snapshot_publishes_every_signal_with_units() {
        let out = Signals::default()
            .update(&snapshot(10.0, true), 0)
            .expect("first publish");
        assert_eq!(out.as_object().map(Map::len), Some(24));
        assert_eq!(out["Vehicle.Speed"], json!(36.0));
        assert_eq!(out["Vehicle.Powertrain.TractionMotor.Speed"], json!(1500.0));
        assert_eq!(
            out["Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed"],
            json!(80.0)
        );
        assert_eq!(out["Vehicle.TraveledDistance"], json!(12.35));
        assert_eq!(
            out["Vehicle.Cabin.Door.Row1.DriverSide.Window.Position"],
            json!(50.0)
        );
        assert_eq!(
            out["Vehicle.Cabin.Door.Row2.PassengerSide.IsLocked"],
            json!(true)
        );
        assert_eq!(
            out["Vehicle.Body.Lights.DirectionIndicator.Right.IsSignaling"],
            json!(true)
        );
        assert_eq!(
            out["Vehicle.Body.Windshield.Front.Wiping.Mode"],
            json!("RAIN_SENSOR")
        );
    }

    #[test]
    fn only_changes_beyond_their_step_are_published_until_the_full_publish() {
        let mut signals = Signals::default();
        signals.update(&snapshot(10.0, true), 0);
        assert_eq!(signals.update(&snapshot(10.01, true), 100_000_000), None);
        let out = signals
            .update(&snapshot(10.01, false), 200_000_000)
            .expect("lock change");
        assert_eq!(out.as_object().map(Map::len), Some(4));
        let full = signals
            .update(&snapshot(10.01, false), FULL_EVERY_NS)
            .expect("full publish");
        assert_eq!(full.as_object().map(Map::len), Some(24));
    }
}
