use super::*;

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
