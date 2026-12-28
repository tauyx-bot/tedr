use futures::StreamExt;
use serde_json::json;
use tedr_protocol::{Snapshot, frame, reader, wire::HEADER};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};

#[tokio::test]
async fn framed_snapshot() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await?;
        peer.set_nodelay(true)?;
        let snapshot = json!(tedr_protocol::demo());
        let data = frame(&snapshot);
        peer.write_all(&data[..4]).await?;
        peer.write_all(&data[4..]).await
    });
    let mut stream = reader(TcpStream::connect(address).await?);
    let packet = timeout(Duration::from_secs(4), stream.next())
        .await?
        .ok_or("missing snapshot")??;
    let snapshot: Snapshot = serde_json::from_slice(&packet[HEADER..])?;
    server.await??;
    assert_eq!(snapshot.machines.len(), 3);
    assert_eq!(snapshot.sessions[1].machine_id, "linux");
    assert_eq!(snapshot.sessions[0].id, snapshot.sessions[1].id);
    assert_ne!(
        snapshot.sessions[0].machine_id,
        snapshot.sessions[1].machine_id
    );
    Ok(())
}
