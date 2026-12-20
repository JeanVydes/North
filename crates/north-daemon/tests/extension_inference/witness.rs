//! Synthetic SSE provider witness recording requests and synchronizing concurrency.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;

/// One observed provider request.
#[derive(Clone, Debug)]
pub(super) struct Observed {
    pub model: String,
    pub body: String,
}

/// Shared witness state.
#[derive(Default)]
pub(super) struct Witness {
    observed: std::sync::Mutex<Vec<Observed>>,
    barrier_arrived: AtomicUsize,
    barrier: Notify,
}

impl Witness {
    /// Recorded requests in arrival order.
    pub(super) fn observed(&self) -> Vec<Observed> {
        self.observed
            .lock()
            .map(|entries| entries.clone())
            .unwrap_or_default()
    }

    /// Count of requests whose body contains a marker.
    pub(super) fn count_containing(&self, marker: &str) -> usize {
        self.observed()
            .iter()
            .filter(|entry| entry.body.contains(marker))
            .count()
    }

    fn record(&self, entry: Observed) {
        if let Ok(mut entries) = self.observed.lock() {
            entries.push(entry);
        }
    }

    async fn barrier(&self) {
        if self
            .barrier_arrived
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1)
            >= 2
        {
            self.barrier.notify_waiters();
            return;
        }
        loop {
            let notified = self.barrier.notified();
            if self.barrier_arrived.load(Ordering::SeqCst) >= 2 {
                return;
            }
            notified.await;
        }
    }
}

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0)
}

#[derive(serde::Deserialize)]
struct WitnessRequest {
    model: String,
}

fn model_of(body: &str) -> String {
    serde_json::from_str::<WitnessRequest>(body)
        .map_or_else(|_| "unknown".to_owned(), |request| request.model)
}

fn responses_response(model: &str) -> String {
    format!(
        "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_1\",\"model\":\"{model}\",\"status\":\"in_progress\"}}}}\n\n\
         event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"reply {model}\"}}\n\n\
         event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_1\",\"model\":\"{model}\",\"status\":\"completed\",\"usage\":{{\"input_tokens\":3,\"output_tokens\":2,\"total_tokens\":5}}}}}}\n\n"
    )
}

fn response(model: &str) -> String {
    format!(
        "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"reply {model}\"}}}}]}}\n\n\
         data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
         data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"model\":\"{model}\",\"choices\":[],\"usage\":{{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}}}\n\n\
         data: [DONE]\n\n"
    )
}

/// Starts the witness on a dedicated thread and returns its address.
///
/// The acceptance test performs blocking process waits, so the witness must
/// not share the test's current-thread runtime.
pub(super) fn start() -> Result<(SocketAddr, Arc<Witness>), Box<dyn std::error::Error>> {
    let witness = Arc::new(Witness::default());
    let shared = Arc::clone(&witness);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async move {
            let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
                return;
            };
            let Ok(address) = listener.local_addr() else {
                return;
            };
            if sender.send(address).is_err() {
                return;
            }
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let witness = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let Ok(read) = socket.read(&mut buffer).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(buffer.get(..read).unwrap_or_default());
                        if request.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let head_end = request
                        .windows(4)
                        .position(|window| window == b"\r\n\r\n")
                        .map_or(request.len(), |position| position.saturating_add(4));
                    let length = content_length(&text);
                    while request.len() < head_end.saturating_add(length) {
                        let Ok(read) = socket.read(&mut buffer).await else {
                            break;
                        };
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(buffer.get(..read).unwrap_or_default());
                    }
                    let body = String::from_utf8_lossy(
                        request
                            .get(head_end..head_end.saturating_add(length).min(request.len()))
                            .unwrap_or_default(),
                    )
                    .into_owned();
                    let model = model_of(&body);
                    witness.record(Observed {
                        model: model.clone(),
                        body: body.clone(),
                    });
                    if body.contains("BARRIER") {
                        witness.barrier().await;
                    }
                    if body.contains("HOLD request") {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    }
                    let sse = if text
                        .lines()
                        .next()
                        .is_some_and(|line| line.contains("/responses"))
                    {
                        responses_response(&model)
                    } else {
                        response(&model)
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}",
                        sse.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
    });
    let address = receiver.recv()?;
    Ok((address, witness))
}
