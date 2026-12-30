//! Local OBS WebSocket v5 recording. All calls run on the replay worker.
use crate::domain::ObsSettings;
use obws::{Client, Error};
use std::time::{Duration, Instant};
use tokio::{runtime::Runtime, time};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const CONFIRM_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Clone, Copy)]
enum Request {
    Status,
    Start,
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordingState {
    Idle,
    Unconfirmed,
    Confirmed { next_check: Instant },
}

pub(crate) struct ObsSession {
    client: Option<Client>,
    runtime: Runtime,
    settings: ObsSettings,
    recording: RecordingState,
}

impl ObsSession {
    pub(crate) fn connect(settings: ObsSettings) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("obs-websocket")
            .enable_all()
            .build()
            .map_err(|error| format!("Could not initialize OBS connection: {error}"))?;
        let mut session = Self {
            client: None,
            runtime,
            settings,
            recording: RecordingState::Idle,
        };
        session.open()?;
        Ok(session)
    }

    fn open(&mut self) -> Result<(), String> {
        let password =
            (!self.settings.password.is_empty()).then_some(self.settings.password.as_str());
        let port = self.settings.port;
        self.client = Some(
            self.runtime
                .block_on(async { time::timeout(REQUEST_TIMEOUT, Client::connect("127.0.0.1", port, password)).await })
                .map_err(|_| format!("OBS WebSocket timed out on localhost:{port}"))?
                .map_err(|error| match error {
                    Error::NoPassword => "OBS WebSocket requires a password. Enter it in Settings.".into(),
                    Error::ObsStudioVersion(..) | Error::ObsWebsocketVersion(..) | Error::RpcVersion { .. } => {
                        format!("OBS WebSocket needs OBS Studio 28 or newer with WebSocket v5 ({error})")
                    }
                    _ => format!("Could not connect to OBS WebSocket on localhost:{port}. Check that the server is enabled and the password matches."),
                })?,
        );
        Ok(())
    }

    pub(crate) fn is_active(&mut self) -> Result<bool, String> {
        self.request(Request::Status)
    }

    pub(crate) fn require_idle(&mut self) -> Result<(), String> {
        if self.is_active()? {
            return Err(
                "OBS is already recording. Stop that recording in OBS before starting a sequence."
                    .into(),
            );
        }
        Ok(())
    }

    pub(crate) fn start(&mut self) -> Result<(), String> {
        if self.recording != RecordingState::Idle {
            return Ok(());
        }
        self.require_idle()?;
        self.request(Request::Start)?;
        self.confirm(true)?;
        self.recording = RecordingState::Confirmed {
            next_check: Instant::now() + STATUS_INTERVAL,
        };
        Ok(())
    }

    pub(crate) fn stop(&mut self) -> Result<(), String> {
        if self.recording == RecordingState::Idle {
            return Ok(());
        }
        self.recording = RecordingState::Unconfirmed;
        if self.is_active()? {
            self.request(Request::Stop)?;
            self.confirm(false)?;
        }
        self.recording = RecordingState::Idle;
        Ok(())
    }

    pub(crate) fn recording_label(&self) -> Option<&'static str> {
        match self.recording {
            RecordingState::Idle => None,
            RecordingState::Confirmed { .. } => Some("OBS recording"),
            RecordingState::Unconfirmed => Some("OBS recording state unconfirmed"),
        }
    }

    /// Returns true when OBS reports that a recording was stopped externally.
    pub(crate) fn refresh(&mut self, now: Instant) -> Result<bool, String> {
        let RecordingState::Confirmed { next_check } = self.recording else {
            return Ok(false);
        };
        if now < next_check {
            return Ok(false);
        }
        if self.is_active()? {
            self.recording = RecordingState::Confirmed {
                next_check: now + STATUS_INTERVAL,
            };
            return Ok(false);
        }
        self.recording = RecordingState::Idle;
        Ok(true)
    }

    fn request(&mut self, request: Request) -> Result<bool, String> {
        if self.client.is_none() {
            self.open()?;
        }
        let client = self
            .client
            .as_ref()
            .ok_or("OBS WebSocket is disconnected")?;
        let result = self.runtime.block_on(async {
            time::timeout(REQUEST_TIMEOUT, async {
                let recorder = client.recording();
                match request {
                    Request::Status => recorder.status().await.map(|status| status.active),
                    Request::Start => recorder.start().await.map(|()| true),
                    Request::Stop => recorder.stop().await.map(|_| false),
                }
            })
            .await
        });
        if matches!(request, Request::Start) && !matches!(&result, Ok(Err(Error::Api { .. }))) {
            // A dropped response may follow a successful StartRecord. Preserve responsibility
            // until we can query OBS and, if necessary, stop the recording during cleanup.
            self.recording = RecordingState::Unconfirmed;
        }
        self.resolve(result)
    }

    fn confirm(&mut self, active: bool) -> Result<(), String> {
        let client = self
            .client
            .as_ref()
            .ok_or("OBS WebSocket is disconnected")?;
        let result = self.runtime.block_on(async {
            time::timeout(REQUEST_TIMEOUT, async {
                loop {
                    if client.recording().status().await?.active == active {
                        return Ok(());
                    }
                    time::sleep(CONFIRM_INTERVAL).await;
                }
            })
            .await
        });
        if result.is_err() {
            self.client = None;
            let state = if active { "started" } else { "stopped" };
            return Err(format!("OBS did not confirm that recording {state}"));
        }
        self.resolve(result)
    }

    fn resolve<T>(
        &mut self,
        result: Result<Result<T, Error>, time::error::Elapsed>,
    ) -> Result<T, String> {
        match result {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(Error::Api { code, .. })) => {
                Err(format!("OBS rejected the recording request ({code:?})"))
            }
            Ok(Err(error)) => {
                self.client = None;
                Err(format!("OBS WebSocket request failed: {error}"))
            }
            Err(_) => {
                self.client = None;
                Err("OBS WebSocket did not respond in time".into())
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        net::{TcpListener, TcpStream},
        thread,
    };
    use tungstenite::{Message, WebSocket};

    const PASSWORD: &str = "local-test-password";
    const AUTH_RESPONSE: &str = "JRTqKpBY0Xd05flLHVhvXpj6PsgoNSjAdXwT+9ddG08=";

    fn receive(ws: &mut WebSocket<TcpStream>) -> Value {
        serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
    }

    fn send(ws: &mut WebSocket<TcpStream>, message: Value) {
        ws.send(Message::Text(message.to_string())).unwrap();
    }

    pub(crate) fn status(active: bool) -> Value {
        json!({
            "outputActive": active, "outputPaused": false, "outputTimecode": "00:00:00.000",
            "outputDuration": 0, "outputBytes": 0
        })
    }

    pub(crate) fn mock_obs(
        requests: Vec<(&'static str, u16, Value)>,
    ) -> (ObsSettings, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            send(
                &mut ws,
                json!({
                    "op": 0, "d": {"obsWebSocketVersion": "5.0.1", "rpcVersion": 1,
                    "authentication": {"challenge":"test-challenge", "salt":"test-salt"}}
                }),
            );
            let identify = receive(&mut ws);
            assert_eq!(identify["op"], 1);
            assert_eq!(identify["d"]["authentication"], AUTH_RESPONSE);
            send(&mut ws, json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}));
            let version = json!({
                "obsVersion": "28.0.3", "obsWebSocketVersion": "5.0.1", "rpcVersion": 1,
                "availableRequests": ["GetVersion", "GetRecordStatus", "StartRecord", "StopRecord"],
                "supportedImageFormats": [], "platform": "windows", "platformDescription": "Test"
            });
            for (name, code, data) in std::iter::once(("GetVersion", 100, version)).chain(requests)
            {
                let request = receive(&mut ws);
                assert_eq!(request["op"], 6);
                assert_eq!(request["d"]["requestType"], name);
                let mut response = json!({
                    "op": 7, "d": {
                        "requestType": name, "requestId": request["d"]["requestId"],
                        "requestStatus": {"result": code == 100, "code": code}
                    }
                });
                if !data.is_null() {
                    response["d"]["responseData"] = data;
                }
                send(&mut ws, response);
            }
        });
        (
            ObsSettings {
                port,
                password: PASSWORD.into(),
            },
            task,
        )
    }

    #[test]
    fn authenticates_starts_and_stops_with_confirmed_status_over_websocket() {
        let (settings, server) = mock_obs(vec![
            ("GetRecordStatus", 100, status(false)),
            ("StartRecord", 100, Value::Null),
            ("GetRecordStatus", 100, status(false)),
            ("GetRecordStatus", 100, status(true)),
            ("GetRecordStatus", 100, status(true)),
            ("StopRecord", 100, json!({"outputPath": "replay.mkv"})),
            ("GetRecordStatus", 100, status(false)),
        ]);
        let mut session = ObsSession::connect(settings).unwrap();
        session.start().unwrap();
        assert_eq!(session.recording_label(), Some("OBS recording"));
        session.start().unwrap();
        session.stop().unwrap();
        session.stop().unwrap();
        assert_eq!(session.recording_label(), None);
        server.join().unwrap();
    }

    #[test]
    fn leaves_an_existing_recording_alone() {
        let (settings, server) = mock_obs(vec![("GetRecordStatus", 100, status(true))]);
        let mut session = ObsSession::connect(settings).unwrap();
        assert!(session.start().unwrap_err().contains("already recording"));
        session.stop().unwrap();
        assert_eq!(session.recording_label(), None);
        server.join().unwrap();
    }

    #[test]
    fn rejected_start_does_not_stop_an_unowned_recording() {
        let (settings, server) = mock_obs(vec![
            ("GetRecordStatus", 100, status(false)),
            ("StartRecord", 500, Value::Null),
        ]);
        let mut session = ObsSession::connect(settings).unwrap();
        assert!(session.start().unwrap_err().contains("OBS rejected"));
        session.stop().unwrap();
        assert_eq!(session.recording_label(), None);
        server.join().unwrap();
    }

    #[test]
    fn reports_external_stop_without_sending_stop_record() {
        let (settings, server) = mock_obs(vec![
            ("GetRecordStatus", 100, status(false)),
            ("StartRecord", 100, Value::Null),
            ("GetRecordStatus", 100, status(true)),
            ("GetRecordStatus", 100, status(false)),
        ]);
        let mut session = ObsSession::connect(settings).unwrap();
        session.start().unwrap();
        assert!(session.refresh(Instant::now() + STATUS_INTERVAL).unwrap());
        assert_eq!(session.recording_label(), None);
        session.stop().unwrap();
        server.join().unwrap();
    }
}
