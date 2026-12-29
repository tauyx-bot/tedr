use super::*;

#[test]
fn data_frames_preserve_uploads_and_reject_incomplete_payloads() {
    let bytes = wire::encode(1, wire::DATA, b"abc");
    assert_eq!(data_frame(&bytes).unwrap(), (1, b"abc".as_slice()));
    for end in 0..bytes.len() {
        assert!(data_frame(&bytes[..end]).is_err());
    }
    assert!(data_frame(&wire::encode(1, wire::CLOSE, b"abc")).is_err());
}

#[tokio::test]
async fn session_accepts_only_control_data() {
    for (channel, kind) in [(256, wire::DATA), (0, wire::CLOSE)] {
        let (_tx, mut rx) = queue::channel(1);
        let (updates, mut feed) = queue::channel(1);
        let (client, mut server) = tokio::io::duplex(4096);
        server
            .write_all(&wire::encode(
                channel,
                kind,
                br#"{"type":"snapshot","machines":[],"sessions":[]}"#,
            ))
            .await
            .unwrap();
        server.shutdown().await.unwrap();
        let result = session(client, "test".into(), &mut rx, updates).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(feed.try_recv().is_err());
    }
}

#[tokio::test]
async fn disconnect_cancels_calls_and_next_connection_receives_only_new_watches() {
    tokio::time::timeout(Duration::from_secs(3), async {
        let (tx, mut rx) = queue::channel(8);
        let (updates, mut feed) = queue::channel(8);
        let (answer, waiter) = oneshot::channel();
        tx.send(Command::Call(8, json!({"id":8,"method":"control"}), answer))
            .await
            .unwrap();
        let (client, server) = tokio::io::duplex(4096);
        let serve = async move {
            let mut read = reader(server);
            read.next().await.unwrap().unwrap();
            let data = read.next().await.unwrap().unwrap();
            let payload: Value = serde_json::from_slice(&data[wire::HEADER..]).unwrap();
            assert_eq!(payload["id"], 8);
        };
        let (outcome, _) = tokio::join!(
            session(client, "test".into(), &mut rx, updates.clone()),
            serve
        );
        outcome.unwrap();
        assert!(waiter.await.is_err());
        let (stream, mut timeline) = queue::unbounded_channel();
        tx.send(Command::Watch(9, json!({"method":"watch","sub":9}), stream))
            .await
            .unwrap();
        let (client, server) = tokio::io::duplex(4096);
        let serve = async move {
            let (read, mut write) = tokio::io::split(server);
            let mut read = reader(read);
            read.next().await.unwrap().unwrap();
            write
                .write_all(&frame(
                    &json!({"type":"snapshot","machines":[],"sessions":[]}),
                ))
                .await
                .unwrap();
            let data = read.next().await.unwrap().unwrap();
            let payload: Value = serde_json::from_slice(&data[wire::HEADER..]).unwrap();
            assert_eq!(payload["method"], "watch");
            write
                .write_all(&frame(
                    &json!({"sub":9,"data":{"reset":true,"stale":false,"entries":[]}}),
                ))
                .await
                .unwrap();
        };
        let (outcome, _) = tokio::join!(session(client, "test".into(), &mut rx, updates), serve);
        outcome.unwrap();
        assert!(matches!(feed.recv().await, Some(Update::Snapshot(_))));
        assert!(timeline.try_recv().unwrap().reset);
    })
    .await
    .unwrap();
}
