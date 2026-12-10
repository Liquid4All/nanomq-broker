//! The `liquid/v1` publishing side shared by `simpub` and `micpub`: the broker connection, the
//! host clock and the per-topic `seq`, `gen` and `t_ns` properties (see CONTRACT.md).

use std::collections::HashMap;
use std::thread;
use std::time::Duration;

use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::mqttbytes::v5::PublishProperties;
use rumqttc::v5::{Client, MqttOptions};

/// Requests the client queues before `publish` drops a message instead of waiting.
const QUEUE: usize = 64;

/// Returns the host clock in nanoseconds: `CLOCK_MONOTONIC` on macOS, `CLOCK_BOOTTIME` on
/// Linux, the clocks Liquid Context stamps with.
#[must_use]
pub fn host_now_ns() -> u64 {
    #[cfg(target_os = "linux")]
    let id = rustix::time::ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    let id = rustix::time::ClockId::Monotonic;
    let t = rustix::time::clock_gettime(id);
    u64::try_from(t.tv_sec).unwrap_or(0) * 1_000_000_000 + u64::try_from(t.tv_nsec).unwrap_or(0)
}

/// Parses `host:port`, the form every publisher takes its broker address in.
///
/// # Errors
///
/// Returns a message when the address has no port or the port is not a number.
pub fn parse_address(address: &str) -> Result<(String, u16), String> {
    let (host, port) = address
        .rsplit_once(':')
        .ok_or_else(|| format!("{address}: expected host:port"))?;
    let port = port.parse().map_err(|_| format!("{address}: bad port"))?;
    Ok((host.to_owned(), port))
}

/// Publishes `liquid/v1` messages to one broker, numbering each topic's messages.
///
/// The connection runs on its own thread and reconnects every second while the broker is down;
/// messages published meanwhile are dropped and show as `seq` gaps.
pub struct Publisher {
    client: Client,
    generation: u64,
    seq: HashMap<String, u64>,
    dropped: u64,
}

impl Publisher {
    /// Connects to `broker` (`host:port`) as `client_id` with MQTT 5 and a clean start.
    ///
    /// # Errors
    ///
    /// Returns a message when `broker` is not `host:port`.
    pub fn connect(broker: &str, client_id: &str) -> Result<Self, String> {
        let (host, port) = parse_address(broker)?;
        let mut options = MqttOptions::new(client_id, host, port);
        options.set_keep_alive(Duration::from_secs(30));
        options.set_clean_start(true);
        options.set_max_packet_size(Some(4 * 1024 * 1024));
        let (client, mut connection) = Client::new(options, QUEUE);
        let name = broker.to_owned();
        thread::Builder::new()
            .name("mqtt".into())
            .spawn(move || {
                let mut up = false;
                for event in connection.iter() {
                    match event {
                        Ok(rumqttc::v5::Event::Incoming(
                            rumqttc::v5::mqttbytes::v5::Packet::ConnAck(_),
                        )) => {
                            eprintln!("connected to the broker at {name}");
                            up = true;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            if up {
                                eprintln!("lost the broker at {name}: {error}");
                            }
                            up = false;
                            thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
            })
            .map_err(|error| format!("cannot start the MQTT thread: {error}"))?;
        Ok(Self {
            client,
            generation: host_now_ns(),
            seq: HashMap::new(),
            dropped: 0,
        })
    }

    /// Starts a new generation: every topic's `seq` restarts at 0.
    pub fn restart(&mut self) {
        self.generation = host_now_ns();
        self.seq.clear();
    }

    /// Publishes `payload` to `topic` at QoS 0 with `seq`, `gen`, `t_ns` and `extra` user
    /// properties. When the connection's queue is full the message is dropped and counted, and
    /// still takes its `seq`, so subscribers see the gap.
    pub fn publish(
        &mut self,
        topic: &str,
        captured_ns: u64,
        extra: &[(&str, String)],
        payload: Vec<u8>,
    ) {
        let seq = self.seq.entry(topic.to_owned()).or_insert(0);
        let mut user_properties = vec![
            ("seq".to_owned(), seq.to_string()),
            ("gen".to_owned(), self.generation.to_string()),
            ("t_ns".to_owned(), captured_ns.to_string()),
        ];
        user_properties.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
        *seq += 1;
        let properties = PublishProperties {
            user_properties,
            ..PublishProperties::default()
        };
        if self
            .client
            .try_publish_with_properties(topic, QoS::AtMostOnce, false, payload, properties)
            .is_err()
        {
            self.dropped += 1;
            if self.dropped.is_power_of_two() {
                eprintln!(
                    "dropped {} messages: the broker is down or too slow",
                    self.dropped
                );
            }
        }
    }
}
