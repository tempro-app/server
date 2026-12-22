//! A server that is slow to start and a network that goes silent.

use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use tempro_core::StorageHealth as _;
use tempro_storage::PostgresStore;
use tokio::net::TcpListener;
use tokio::time::{sleep, timeout};

use super::postgres;
use super::support::proxy::{forward, through};

#[tokio::test]
async fn startup_waits_for_the_server_and_a_silent_network_does_not_hold_the_ping() {
    const LIMIT: Duration = Duration::from_millis(500);
    let env = require_pg!();
    // Refuses connections until something listens again.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let (url, server) = through(&env.app_url, address);
    let starting = tokio::spawn(async move { PostgresStore::connect(&url, 2).await });
    sleep(Duration::from_secs(6)).await;
    let listener = TcpListener::bind(address).await.expect("bind again");
    let faults = forward(listener, server);
    let store = starting.await.expect("task").expect("connected");
    assert_eq!(store.ping().await, Ok(()));
    sleep(LIMIT).await;

    // The next ping still gets its answer; nothing sent after it does.
    faults.silent_after.store(1, SeqCst);
    assert_eq!(timeout(LIMIT, store.ping()).await, Ok(Ok(())));
    assert!(timeout(LIMIT, store.ping()).await.is_err(), "silent");
    faults.silent_after.store(usize::MAX, SeqCst);
    let back = timeout(4 * LIMIT, store.ping()).await;
    assert_eq!(back, Ok(Ok(())), "the network is back");
}
