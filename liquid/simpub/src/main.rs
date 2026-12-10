//! Republishes the BeamNG simulator's telemetry (`simd`, newline-delimited JSON over TCP) as
//! `liquid/v1` MQTT messages: the hood camera's frames and the vehicle signals (CONTRACT.md).

mod signals;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use liquidmq::{Publisher, host_now_ns};
use serde_json::Value;

use signals::Signals;

const CAMERA_TOPIC: &str = "liquid/v1/camera/exterior_front/jpeg";
const SIGNALS_TOPIC: &str = "liquid/v1/vehicle/signals";
const USAGE: &str =
    "usage: simpub [--simd host:port] [--token TOKEN] [--broker host:port] [--client-id ID]";

struct Args {
    simd: String,
    token: Option<String>,
    broker: String,
    client_id: String,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        simd: "127.0.0.1:47101".into(),
        token: None,
        broker: "127.0.0.1:1883".into(),
        client_id: "liquid-simpub".into(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag.as_str() {
            "--simd" => args.simd = value()?,
            "--token" => args.token = Some(value()?),
            "--broker" => args.broker = value()?,
            "--client-id" => args.client_id = value()?,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let mut publisher = match Publisher::connect(&args.broker, &args.client_id) {
        Ok(publisher) => publisher,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let mut signals = Signals::default();
    loop {
        match stream(&args, &mut publisher, &mut signals) {
            Ok(()) => eprintln!("simd closed the telemetry stream"),
            Err(message) => eprintln!("simd at {}: {message}", args.simd),
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Reads one telemetry connection to its end, publishing as it goes.
fn stream(args: &Args, publisher: &mut Publisher, signals: &mut Signals) -> Result<(), String> {
    let mut socket = TcpStream::connect(&args.simd).map_err(|e| e.to_string())?;
    let hello = match &args.token {
        Some(token) => serde_json::json!({"type": "hello", "token": token}),
        None => serde_json::json!({"type": "hello"}),
    };
    writeln!(socket, "{hello}").map_err(|e| e.to_string())?;
    eprintln!("connected to simd at {}", args.simd);
    publisher.restart();
    signals.restart();
    let mut link_up = false;
    for line in BufReader::new(socket).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let received_ns = host_now_ns();
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            eprintln!("skipped a line that is not JSON");
            continue;
        };
        match message["type"].as_str() {
            Some("frame") => frame(publisher, &message, received_ns),
            Some("state") => {
                if let Some(changed) = signals.update(&message["data"], received_ns) {
                    publisher.publish(
                        SIGNALS_TOPIC,
                        received_ns,
                        &[],
                        changed.to_string().into_bytes(),
                    );
                }
            }
            Some("game_link") => {
                let up = message["connected"].as_bool() == Some(true);
                if up && !link_up {
                    publisher.restart();
                    signals.restart();
                }
                link_up = up;
                eprintln!("the game link is {}", if up { "up" } else { "down" });
            }
            Some("hello") if message["frames"].as_bool() != Some(true) => {
                return Err("simd sends no frames; set [telemetry] frames = true".into());
            }
            Some("error") => return Err(format!("simd refused: {}", message["message"])),
            _ => {}
        }
    }
    Ok(())
}

fn frame(publisher: &mut Publisher, message: &Value, received_ns: u64) {
    let (Some(jpeg), Some(width), Some(height)) = (
        message["jpeg_base64"].as_str(),
        message["width"].as_u64(),
        message["height"].as_u64(),
    ) else {
        eprintln!("skipped a frame without jpeg_base64, width or height");
        return;
    };
    match STANDARD.decode(jpeg) {
        Ok(bytes) => publisher.publish(
            CAMERA_TOPIC,
            received_ns,
            &[("width", width.to_string()), ("height", height.to_string())],
            bytes,
        ),
        Err(error) => eprintln!("skipped a frame whose base64 does not decode: {error}"),
    }
}
