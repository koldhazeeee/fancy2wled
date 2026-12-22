//! MQTT with ESP-IDF's client, which keeps the connection up by itself.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use esp_idf_svc::mqtt::client::{Details, EspMqttClient, EventPayload, LwtConfiguration, MqttClientConfiguration, QoS};
use esp_idf_svc::sys::esp_mqtt_error_type_t_MQTT_ERROR_TYPE_CONNECTION_REFUSED as REFUSED;
use fwb_app::net::{Mqtt, MqttEvent, MqttOptions, MqttSession, Network as _, url_host};

use crate::net::BoardNetwork;

/// Opens connections, looking the broker's name up where the client cannot.
pub(crate) struct BoardMqtt<'a>(pub(crate) &'a BoardNetwork);

struct Session {
    client: EspMqttClient<'static>,
    events: Receiver<MqttEvent>,
}

fn report(events: &Sender<MqttEvent>, event: MqttEvent) {
    // the receiver only goes away with the session
    if events.send(event).is_err() {
        log::debug!("mqtt event after the session ended");
    }
}

impl Mqtt for BoardMqtt<'_> {
    fn open(&self, options: MqttOptions) -> Option<Box<dyn MqttSession>> {
        let host = url_host(&options.host, |name| self.0.resolve(name))?;
        let url = format!("mqtt://{host}:{}", options.port);
        let configuration = MqttClientConfiguration {
            client_id: Some(&options.client_id),
            keep_alive_interval: Some(Duration::from_secs(30)),
            reconnect_timeout: Some(Duration::from_secs(10)),
            username: options.user.as_deref(),
            password: options.password.as_deref(),
            lwt: Some(LwtConfiguration {
                topic: &options.will_topic,
                payload: options.will_message.as_bytes(),
                qos: QoS::AtLeastOnce,
                retain: true,
            }),
            task_stack: 6144,
            buffer_size: 2048,
            out_buffer_size: 2048,
            ..MqttClientConfiguration::default()
        };
        let (sender, events) = mpsc::channel();
        let client = EspMqttClient::new_cb(&url, &configuration, move |event| match event.payload() {
            EventPayload::Connected(_) => report(&sender, MqttEvent::Connected),
            EventPayload::Disconnected => report(&sender, MqttEvent::Disconnected),
            EventPayload::Error(error) => {
                let event = if error.error_type() == REFUSED {
                    MqttEvent::Refused(u8::try_from(error.connect_return_code()).unwrap_or(u8::MAX))
                } else {
                    MqttEvent::Unreachable
                };
                report(&sender, event);
            }
            // commands are tiny: one fragment
            EventPayload::Received {
                topic: Some(topic),
                data,
                details: Details::Complete,
                ..
            } => report(
                &sender,
                MqttEvent::Message {
                    topic: topic.to_owned(),
                    payload: data.to_vec(),
                },
            ),
            _ => {}
        });
        match client {
            Ok(client) => Some(Box::new(Session { client, events })),
            Err(error) => {
                log::warn!("mqtt: {error}");
                None
            }
        }
    }
}

impl MqttSession for Session {
    fn publish(&mut self, topic: &str, payload: &[u8], retain: bool, at_least_once: bool) {
        let qos = if at_least_once {
            QoS::AtLeastOnce
        } else {
            QoS::AtMostOnce
        };
        if let Err(error) = self.client.enqueue(topic, qos, retain, payload) {
            log::debug!("publishing: {error}");
        }
    }

    fn subscribe(&mut self, filter: &str) {
        if let Err(error) = self.client.subscribe(filter, QoS::AtLeastOnce) {
            log::warn!("subscribing: {error}");
        }
    }

    fn poll(&mut self) -> Option<MqttEvent> {
        self.events.try_recv().ok()
    }

    fn backlog(&self) -> usize {
        self.client.get_outbox_size()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // what is still queued ("offline") gets out before the client goes
        std::thread::sleep(Duration::from_millis(200));
    }
}
