//! MQTT subscriber for the local broker (one thread).
//!
//! Uses rumqttc's blocking client: no async runtime, one thread, a few MB.
//! The connection iterator reconnects by itself; the subscription is renewed
//! on every CONNACK because the session is clean.

use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;

use rumqttc::{Client, Event, MqttOptions, Packet, QoS};

use super::parse_message;
use crate::app::AppMsg;
use crate::config::Config;

pub fn spawn(cfg: &Config, tx: Sender<AppMsg>) -> std::io::Result<JoinHandle<()>> {
    let host = cfg.mqtt.host.clone();
    let port = cfg.mqtt.port;
    let prefix = cfg.mqtt.topic_prefix.clone();
    let station = cfg.station.id.clone();
    std::thread::Builder::new().name("mqtt".into()).spawn(move || {
        let mut opts = MqttOptions::new(format!("nestris-hs-{station}"), host.clone(), port);
        opts.set_keep_alive(Duration::from_secs(15));
        opts.set_max_packet_size(256 * 1024, 64 * 1024);
        opts.set_clean_session(true);
        let (client, mut connection) = Client::new(opts, 64);
        let filter = format!("{prefix}/{station}/#");
        let mut connected = false;

        for event in connection.iter() {
            match event {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    tracing::info!(%host, port, topic = %filter, "connected to the local broker");
                    connected = true;
                    if let Err(e) = client.try_subscribe(&filter, QoS::AtLeastOnce) {
                        tracing::error!(error = %e, "subscribe failed");
                    }
                    let _ = tx.send(AppMsg::Broker(true));
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if let Some(msg) = parse_message(&prefix, &station, &p.topic, &p.payload) {
                        if tx.send(AppMsg::Station(msg)).is_err() {
                            return; // app is shutting down
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    if connected {
                        tracing::warn!(error = %e, "lost the local broker, reconnecting");
                        connected = false;
                        let _ = tx.send(AppMsg::Broker(false));
                    } else {
                        tracing::debug!(error = %e, "broker not reachable");
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        }
    })
}
