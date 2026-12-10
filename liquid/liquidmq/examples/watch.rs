//! Subscribes to `liquid/#` and prints one line per message: topic, size, user properties, and
//! the payload when it is JSON. Ends after `--seconds` (10 by default) with a count per topic.
//!
//! `cargo run --release -p liquidmq --example watch -- [--broker host:port] [--seconds N]`

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::mqttbytes::v5::Packet;
use rumqttc::v5::{Client, Event, MqttOptions};

fn main() {
    let mut broker = "127.0.0.1:1883".to_owned();
    let mut seconds = 10u64;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--broker", Some(v)) => broker = v,
            ("--seconds", Some(v)) => seconds = v.parse().unwrap_or(10),
            _ => {
                eprintln!("usage: watch [--broker host:port] [--seconds N]");
                std::process::exit(2);
            }
        }
    }
    let (host, port) = liquidmq::parse_address(&broker).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2)
    });
    let mut options = MqttOptions::new("liquid-watch", host, port);
    options.set_max_packet_size(Some(4 * 1024 * 1024));
    let (client, mut connection) = Client::new(options, 16);
    client
        .subscribe("liquid/#", QoS::AtMostOnce)
        .expect("queue the subscription");

    let end = Instant::now() + Duration::from_secs(seconds);
    let mut counts: BTreeMap<String, (u64, usize)> = BTreeMap::new();
    while Instant::now() < end {
        let Ok(event) = connection.recv_timeout(Duration::from_millis(200)) else {
            continue;
        };
        match event {
            Ok(Event::Incoming(Packet::Publish(p))) => {
                let topic = String::from_utf8_lossy(&p.topic).into_owned();
                let props = p.properties.map(|pr| {
                    pr.user_properties
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let body = if p.payload.first() == Some(&b'{') {
                    String::from_utf8_lossy(&p.payload)
                        .chars()
                        .take(400)
                        .collect()
                } else {
                    format!(
                        "<{} bytes, starts {:02x?}>",
                        p.payload.len(),
                        &p.payload[..p.payload.len().min(4)]
                    )
                };
                println!("{topic} [{}] {body}", props.unwrap_or_default());
                let entry = counts.entry(topic).or_default();
                entry.0 += 1;
                entry.1 += p.payload.len();
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("broker: {e}");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
    println!("--- {seconds} s");
    for (topic, (n, bytes)) in counts {
        println!(
            "{topic}: {n} messages, {:.1}/s, {} bytes average",
            n as f64 / seconds as f64,
            bytes / n as usize
        );
    }
}
