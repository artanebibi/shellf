//! Helpers shared by the integration tests.

use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;

/// The next event, or a panic after five seconds.
pub async fn next<T>(rx: &mut UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), rx.next())
        .await
        .expect("no event within five seconds")
        .expect("event channel closed")
}

/// True when the channel has ended (every sender dropped) within five seconds.
pub async fn ended<T>(rx: &mut UnboundedReceiver<T>) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(5), rx.next()).await,
        Ok(None)
    )
}
