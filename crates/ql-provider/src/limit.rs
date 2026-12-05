//! Global cap on in-flight model requests (parent agent + subagents share one limit).

use crate::{ChatRequest, Provider, ProviderError, StreamEvent};
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};

pub struct LimitedProvider {
    inner: Arc<dyn Provider>,
    sem: Arc<Semaphore>,
}

impl LimitedProvider {
    pub fn new(inner: Arc<dyn Provider>, max_in_flight: usize) -> Self {
        Self { inner, sem: Arc::new(Semaphore::new(max_in_flight.max(1))) }
    }
}

impl Provider for LimitedProvider {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn stream_chat(&self, req: ChatRequest) -> mpsc::Receiver<Result<StreamEvent, ProviderError>> {
        let (tx, rx) = mpsc::channel(256);
        let (inner, sem) = (self.inner.clone(), self.sem.clone());
        tokio::spawn(async move {
            // Wait for a slot; give up if the caller went away meanwhile.
            let permit = tokio::select! {
                p = sem.acquire_owned() => match p { Ok(p) => p, Err(_) => return },
                _ = tx.closed() => return,
            };
            let mut up = inner.stream_chat(req);
            loop {
                tokio::select! {
                    ev = up.recv() => match ev {
                        Some(ev) => if tx.send(ev).await.is_err() { break },
                        None => break,
                    },
                    _ = tx.closed() => break,
                }
            }
            drop(permit);
        });
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockProvider;
    use crate::Message;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct Counting {
        now: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
    }
    impl Provider for Counting {
        fn name(&self) -> &str {
            "counting"
        }
        fn stream_chat(&self, _req: ChatRequest) -> mpsc::Receiver<Result<StreamEvent, ProviderError>> {
            let (tx, rx) = mpsc::channel(4);
            let (now, peak) = (self.now.clone(), self.peak.clone());
            tokio::spawn(async move {
                let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                let _ = tx.send(Ok(StreamEvent::Finish("stop".into()))).await;
                now.fetch_sub(1, Ordering::SeqCst);
            });
            rx
        }
    }

    #[tokio::test]
    async fn caps_concurrency() {
        let peak = Arc::new(AtomicUsize::new(0));
        let p = Arc::new(LimitedProvider::new(Arc::new(Counting { now: Default::default(), peak: peak.clone() }), 2));
        let req = || ChatRequest { model: "m".into(), messages: vec![Message::user("x")], tools: vec![], extra: Default::default(), replay_reasoning: false };
        let mut rxs: Vec<_> = (0..6).map(|_| p.stream_chat(req())).collect();
        for rx in rxs.iter_mut() {
            while rx.recv().await.is_some() {}
        }
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        let _ = MockProvider::default(); // keep mock linked in tests
    }
}
