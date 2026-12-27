use crate::{paint::Transcript, rpc::RuntimeClient};
use ox_protocol::ui::{Intent, Signal};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(crate) fn request(
    client: &mut RuntimeClient,
    transcript: &mut Transcript,
    intent: Intent,
) -> Result<(), String> {
    let id = client.send(intent)?;
    let response = wait_response(client, transcript, &id)?;
    transcript.apply_response(&response);
    Ok(())
}

pub(crate) fn wait_response(
    client: &mut RuntimeClient,
    transcript: &mut Transcript,
    id: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(json!({"type":"response","id":id,"success":false,
                "error":"The runtime has not answered within 30 seconds; its answer is applied when it arrives"}));
        }
        let Some(event) = client.recv_timeout(left)? else {
            continue;
        };
        if crate::native_runtime_setup::is_private_setup_event(&event) {
            continue;
        }
        match Signal::from_value(event) {
            Signal::Response(response) => {
                transcript.flush_deltas();
                if response.id == id {
                    return Ok(response.raw);
                }
                if crate::model_picker::receive(transcript, &response.raw) {
                    continue;
                }
                transcript.apply_response(&response.raw);
            }
            signal => {
                transcript.apply_stream(signal);
            }
        }
    }
}

pub(crate) fn wait_settled(
    client: &mut RuntimeClient,
    transcript: &mut Transcript,
    asked: &str,
) -> Result<(), String> {
    let waits = |queue: &Value| queue["followUp"].as_array().is_some_and(|texts| texts.iter().any(|text| text == asked));
    let (mut queued, mut called) = (false, false);
    loop {
        let Some(event) = client.recv_timeout(Duration::from_secs(1))? else {
            continue;
        };
        if crate::native_runtime_setup::is_private_setup_event(&event) {
            continue;
        }
        match Signal::from_value(event) {
            Signal::Response(response) => {
                transcript.flush_deltas();
                transcript.apply_response(&response.raw);
                if response.command == "prompt" {
                    if response.raw["success"] == false {
                        return Ok(());
                    }
                    queued = waits(&response.raw["data"]);
                }
            }
            signal => {
                match &signal {
                    Signal::QueueUpdate(queue) if queued && !waits(queue) => (queued, called) = (false, true),
                    Signal::AgentStart => called = false,
                    Signal::MessageStart(event) if event["message"]["role"] == "user" => transcript.last_assistant_source.clear(),
                    _ => {}
                }
                let settled = matches!(signal, Signal::AgentSettled) && !queued && !called;
                if let Signal::AutoRetryStart(event) = &signal {
                    let seconds = event["delayMs"].as_u64().unwrap_or(0).div_ceil(1000);
                    let said = crate::paint::strip_ansi(event["errorMessage"].as_str().unwrap_or_default());
                    let reason: String = said.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
                        .chars().filter(|shown| !shown.is_control()).collect();
                    let gap = if reason.is_empty() { "" } else { crate::glyphs::separator() };
                    eprintln!("Retry {} in {seconds}s{gap}{reason}", event["attempt"].as_u64().unwrap_or(1));
                }
                transcript.apply_stream(signal);
                if settled {
                    return Ok(());
                }
            }
        }
    }
}
