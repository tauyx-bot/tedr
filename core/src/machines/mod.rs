use crate::{
    providers::{items, text},
    runtime::Core,
    wire::{self, Conn},
};
use anyhow::{Result, anyhow, bail, ensure};
use bytes::Bytes;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use sha2::Sha256;
use std::{
    collections::{BTreeMap, HashMap},
    net::Ipv4Addr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};
use uuid::Uuid;
pub mod bootstrap;
mod management;
use tedr_protocol::{Catalog, MachineConfig, MachineDetail, MachineStatus, Session, WatchMode};

#[derive(Clone, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub alias: String,
    pub address: Ipv4Addr,
}
#[derive(Serialize, Deserialize)]
pub struct RemoteEndpoint {
    pub address: Ipv4Addr,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub build: String,
}
#[derive(Default)]
pub struct Fleet(RwLock<BTreeMap<String, View>>, tokio::sync::Mutex<()>);
#[derive(Default)]
struct View {
    link: Option<Arc<Link>>,
    sessions: HashMap<String, Session>,
    catalogs: Vec<Catalog>,
    detail: Option<MachineDetail>,
    generation: u64,
    task: Option<tokio_util::task::AbortOnDropHandle<()>>,
}
pub struct Link {
    providers: std::sync::OnceLock<Vec<String>>,
    generation: u64,
    id: String,
    tx: mpsc::Sender<Bytes>,
    seq: AtomicU64,
    calls: Mutex<HashMap<u64, oneshot::Sender<V>>>,
    watches: Mutex<HashMap<u64, (Arc<Conn>, u64)>>,
}
pub struct Subscription {
    link: Arc<Link>,
    sub: u64,
    pub(crate) key: String,
    pub(crate) mode: WatchMode,
}
impl Subscription {
    pub(crate) fn replacement(&self, core: &Core) -> Option<Arc<Link>> {
        core.fleet
            .link(&self.link.id)
            .ok()
            .filter(|link| !Arc::ptr_eq(link, &self.link))
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.link.watches.lock().unwrap().remove(&self.sub);
        let _ = self
            .link
            .tx
            .try_send(tedr_protocol::frame(&json!({"method":"unwatch","sub":self.sub})).into());
    }
}
impl Subscription {
    pub fn older(&self) -> Result<()> {
        self.link
            .tx
            .try_send(tedr_protocol::frame(&json!({"method":"history","sub":self.sub})).into())
            .map_err(|_| anyhow!("远端传输繁忙"))
    }
}
fn qualify(machine: &str, key: &str) -> Result<String> {
    Ok(format!(
        "{}:{}",
        machine,
        key.strip_prefix("local:")
            .ok_or_else(|| anyhow!("无效远端标识"))?
    ))
}
fn local(machine: &str, key: &str) -> Result<String> {
    Ok(format!(
        "local:{}",
        key.strip_prefix(&format!("{machine}:"))
            .ok_or_else(|| anyhow!("会话不属于目标机器"))?
    ))
}
#[cfg(test)]
#[tokio::test]
async fn undeclared_claude_never_reaches_old_core() {
    let (tx, mut rx) = mpsc::channel(4);
    let link = Link {
        providers: Default::default(),
        generation: 0,
        id: "old".into(),
        tx,
        seq: AtomicU64::new(1),
        calls: Default::default(),
        watches: Default::default(),
    };
    for request in [
        json!({"type":"models","provider":"claude"}),
        json!({"type":"run","argv":["claude"]}),
        json!({"type":"send","sessionId":"old:claude:s"}),
    ] {
        assert!(
            link.control(request)
                .await
                .unwrap_err()
                .to_string()
                .contains("未声明")
        );
    }
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn cancelled_call_releases_only_its_own_reply_slot() {
    let (tx, mut rx) = mpsc::channel(1);
    let link = Link {
        providers: Default::default(),
        generation: 0,
        id: "test".into(),
        tx,
        seq: AtomicU64::new(1),
        calls: Default::default(),
        watches: Default::default(),
    };
    let mut first = Box::pin(link.call("ping", V::Null));
    assert!(futures::poll!(&mut first).is_pending());
    let mut queued = Box::pin(link.call("ping", V::Null));
    assert!(futures::poll!(&mut queued).is_pending());
    drop(queued);
    assert_eq!(link.calls.lock().unwrap().len(), 1);
    rx.try_recv().unwrap();
    drop(first);
    assert!(link.calls.lock().unwrap().is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn remote_upload_forwards_frame_and_aborts_on_disconnect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    let (tx, mut rx) = mpsc::channel(4);
    let link = Arc::new(Link {
        providers: Default::default(),
        generation: 0,
        id: "remote".into(),
        tx,
        seq: AtomicU64::new(1),
        calls: Default::default(),
        watches: Default::default(),
    });
    core.fleet.0.write().unwrap().insert(
        link.id.clone(),
        View {
            link: Some(link.clone()),
            ..Default::default()
        },
    );
    let frame = Bytes::from(wire::encode(1, wire::DATA, &[0, 255, 1]));
    link.enqueue(frame.clone()).await?;
    assert_eq!(rx.recv().await.unwrap().as_ptr(), frame.as_ptr());
    let token = "t".repeat(32);
    let (mut client, server) = tokio::io::duplex(4096);
    let remote = async {
        client
            .write_all(&tedr_protocol::frame(
                &json!({"method":"hello","token":token}),
            ))
            .await?;
        client
            .write_all(&tedr_protocol::frame(
                &json!({"method":"begin","id":1,"data":{"machineId":"remote","size":4}}),
            ))
            .await?;
        for method in ["begin", "abort"] {
            let message = rx.recv().await.unwrap();
            let (channel, payload) = tedr_protocol::data_frame(&message)?;
            assert_eq!(channel, 0);
            let request: V = serde_json::from_slice(payload)?;
            assert_eq!(request["method"], method);
            core.fleet
                .update(&core, &link, json!({"id":request["id"],"data":true}))?;
            if method == "begin" {
                assert_eq!(request["data"]["machineId"], "local");
                client.write_all(&frame).await?;
                assert_eq!(rx.recv().await.unwrap(), frame);
                client.shutdown().await?;
            }
        }
        assert!(link.calls.lock().unwrap().is_empty());
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(5), async {
        tokio::try_join!(
            crate::transport::serve(server, core.clone(), &token),
            remote
        )
    })
    .await??;
    Ok(())
}

impl Link {
    pub(crate) async fn enqueue(&self, b: Bytes) -> Result<()> {
        timeout(Duration::from_secs(5), self.tx.send(b))
            .await?
            .map_err(|_| anyhow!("机器离线"))
    }
    pub async fn call(&self, method: &str, data: V) -> Result<V> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.calls.lock().unwrap().insert(n, tx);
        scopeguard::defer! { self.calls.lock().unwrap().remove(&n); }
        self.enqueue(tedr_protocol::frame(&json!({"id":n,"method":method,"data":data})).into())
            .await?;
        timeout(Duration::from_secs(28), rx)
            .await
            .map_err(|_| anyhow!("unconfirmed"))?
            .map_err(|_| anyhow!("unconfirmed"))
    }
    pub(crate) async fn control(&self, mut data: V) -> Result<V> {
        if let Some(key) = data["sessionId"].as_str() {
            data["sessionId"] = json!(local(&self.id, key)?);
        }
        if data["provider"] == "claude"
            || data["argv"][0] == "claude"
            || text(&data["sessionId"]).starts_with("local:claude:")
        {
            ensure!(
                self.providers
                    .get()
                    .is_some_and(|v| v.iter().any(|p| p == "claude")),
                "远端 Core 未声明 Claude Code 支持"
            );
        }
        data["machineId"] = json!("local");
        let mut reply = self.call("control", data).await?;
        if let Some(key) = reply["sessionId"].as_str() {
            reply["sessionId"] = json!(qualify(&self.id, key)?);
        }
        Ok(reply)
    }
    pub fn subscribe(
        self: &Arc<Self>,
        key: &str,
        c: Arc<Conn>,
        client: u64,
        mode: WatchMode,
    ) -> Result<Subscription> {
        let remote = key.to_owned();
        let key = local(&self.id, key)?;
        let sub = self.seq.fetch_add(1, Ordering::Relaxed);
        self.watches.lock().unwrap().insert(sub, (c, client));
        let handle = Subscription {
            link: self.clone(),
            sub,
            key: remote,
            mode,
        };
        self.tx.try_send(tedr_protocol::frame(&json!({"method":"watch","sub":sub,"data":{"machineId":"local","sessionId":key,"mode":mode}})).into()).map_err(|_|anyhow!("远端传输繁忙"))?;
        Ok(handle)
    }
}
impl Fleet {
    pub fn link(&self, id: &str) -> Result<Arc<Link>> {
        self.0
            .read()
            .unwrap()
            .get(id)
            .and_then(|v| v.link.clone())
            .ok_or_else(|| anyhow!("机器离线"))
    }
    pub fn merge(&self, mut snapshot: V) -> V {
        for (id, view) in self.0.read().unwrap().iter() {
            let name = view
                .detail
                .as_ref()
                .map(|d| d.config.name.as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or(id);
            snapshot["machines"].as_array_mut().unwrap().push(
                json!({"id":id,"name":name,"online":view.link.is_some(),"detail":view.detail,"providers":view.link.as_ref().and_then(|l|l.providers.get()).map(Vec::as_slice).unwrap_or_default()}),
            );
            snapshot["sessions"]
                .as_array_mut()
                .unwrap()
                .extend(view.sessions.values().map(|s| json!(s)));
            snapshot["catalogs"]
                .as_array_mut()
                .unwrap()
                .extend(view.catalogs.iter().map(|s| json!(s)));
        }
        snapshot
    }
    fn update(&self, core: &Core, link: &Arc<Link>, mut v: V) -> Result<()> {
        let id = &link.id;
        ensure!(
            self.0
                .read()
                .unwrap()
                .get(id)
                .is_some_and(|v| v.generation == link.generation),
            "连接已替换"
        );
        if let Some(n) = v["id"].as_u64() {
            if let Some(sender) = link.calls.lock().unwrap().remove(&n) {
                let _ = sender.send(v["data"].take());
            }
            return Ok(());
        }
        if let Some(n) = v["sub"].as_u64() {
            if let Some((c, sub)) = link.watches.lock().unwrap().get(&n) {
                v["sub"] = json!(sub);
                c.with(|q| q.control(tedr_protocol::frame(&v)));
            }
            return Ok(());
        }
        if v["type"] == "delivery" {
            v["machineId"] = json!(id);
            v["sessionId"] = json!(qualify(id, text(&v["sessionId"]))?);
            core.publish(v);
            return Ok(());
        }
        let initial = v["type"] == "snapshot";
        ensure!(initial || v["type"] == "patch");
        let mut changed = vec![];
        {
            let mut views = self.0.write().unwrap();
            let view = views
                .get_mut(id)
                .filter(|v| v.generation == link.generation)
                .ok_or_else(|| anyhow!("连接已替换"))?;
            if initial {
                let providers = items(&v["machines"])
                    .iter()
                    .find(|m| m["id"] == "local")
                    .map(|m| {
                        items(&m["providers"])
                            .iter()
                            .filter_map(V::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let _ = link.providers.set(providers);
                view.link = Some(link.clone());
                view.sessions.clear();
                if let Some(d) = &mut view.detail {
                    d.status = MachineStatus::Online;
                    d.error = None;
                }
            }
            for original in items(&v["sessions"]) {
                let mut row = original.clone();
                let key = qualify(id, text(&row["id"]))?;
                row["machineId"] = json!(id);
                if let Some(parent) = row["relation"]["parent"].as_str() {
                    row["relation"]["parent"] = json!(qualify(id, parent)?);
                }
                row["id"] = json!(key);
                view.sessions.insert(key, Deserialize::deserialize(&row)?);
                changed.push(row);
            }
            if v["catalogs"].is_array() {
                view.catalogs = Deserialize::deserialize(&v["catalogs"])?;
                for row in &mut view.catalogs {
                    row.machine = id.clone();
                }
            }
        }
        if initial {
            core.publish(core.snapshot());
        } else {
            let mut update = json!({"type":"patch","sessions":changed});
            if v["catalogs"].is_array() {
                update["catalogs"] = json!([]);
            }
            core.publish(update);
        }
        Ok(())
    }
}

pub fn publish_endpoint(path: &std::path::Path, info: &impl Serialize) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, info)?;
    file.persist(path)?;
    Ok(())
}

#[test]
fn endpoint_replacement_keeps_last_valid_file_on_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("endpoint.json");
    publish_endpoint(&path, &json!({"pid":1}))?;
    publish_endpoint(&path, &json!({"pid":2}))?;
    let invalid = std::collections::HashMap::from([((1, 2), 3)]);
    assert!(publish_endpoint(&path, &invalid).is_err());
    assert_eq!(
        serde_json::from_slice::<V>(&std::fs::read(&path)?)?,
        json!({"pid":2})
    );
    assert_eq!(dir.path().read_dir()?.count(), 1);
    Ok(())
}

pub async fn listen(core: Arc<Core>, address: Ipv4Addr, token: &str, build: String) -> Result<()> {
    ensure!(address.is_private(), "只允许绑定明确的局域网地址");
    let listener = tokio::net::TcpListener::bind((address, 0)).await?;
    let info = RemoteEndpoint {
        address,
        port: listener.local_addr()?.port(),
        token: token.into(),
        pid: std::process::id(),
        build,
    };
    publish_endpoint(&core.root.join("remote.json"), &info)?;
    let token = token.to_owned();
    tokio::spawn(async move {
        while let Ok((mut stream, peer)) = listener.accept().await {
            if !matches!(peer.ip(),std::net::IpAddr::V4(ip) if ip.is_private()) {
                continue;
            }
            let core = core.clone();
            let token = token.clone();
            tokio::spawn(async move {
                let _ = async {
                    stream.set_nodelay(true)?;
                    let nonce = Uuid::new_v4();
                    stream.write_all(nonce.as_bytes()).await?;
                    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes())?;
                    mac.update(nonce.as_bytes());
                    let proof = mac
                        .finalize()
                        .into_bytes()
                        .iter()
                        .map(|v| format!("{v:02x}"))
                        .collect::<String>();
                    crate::transport::serve(stream, core, &proof).await
                }
                .await;
            });
        }
    });
    Ok(())
}

async fn connect(core: &Arc<Core>, id: &str, info: &RemoteEndpoint, generation: u64) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let mut s = timeout(
        Duration::from_secs(3),
        TcpStream::connect((info.address, info.port)),
    )
    .await??;
    s.set_nodelay(true)?;
    let mut nonce = [0u8; 16];
    timeout(Duration::from_secs(3), s.read_exact(&mut nonce)).await??;
    let mut mac = Hmac::<Sha256>::new_from_slice(info.token.as_bytes())?;
    mac.update(&nonce);
    let token = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    s.write_all(&tedr_protocol::frame(
        &json!({"method":"hello","token":token}),
    ))
    .await?;
    let (mut input, mut output) = s.into_split();
    let (tx, mut rx) = mpsc::channel::<Bytes>(8);
    let link = Arc::new(Link {
        providers: Default::default(),
        generation,
        id: id.into(),
        tx,
        seq: AtomicU64::new(1),
        calls: Mutex::new(HashMap::new()),
        watches: Mutex::new(HashMap::new()),
    });
    let writer = async {
        while let Some(data) = rx.recv().await {
            timeout(Duration::from_secs(10), output.write_all(&data)).await??;
        }
        Ok::<_, anyhow::Error>(())
    };
    let reader = async {
        loop {
            let Some((0, wire::DATA, data)) =
                timeout(Duration::from_secs(35), wire::read_frame(&mut input)).await??
            else {
                bail!("远端连接断开")
            };
            core.fleet
                .update(core, &link, serde_json::from_slice(&data)?)?;
        }
    };
    let pulse = async {
        loop {
            sleep(Duration::from_secs(12)).await;
            timeout(Duration::from_secs(8), link.call("ping", V::Null)).await??;
        }
    };
    let result = tokio::select! {r=reader=>r,w=writer=>w,h=pulse=>h};
    link.calls.lock().unwrap().clear();
    link.watches.lock().unwrap().clear();
    core.fleet.status(
        core,
        id,
        generation,
        MachineStatus::Reconnecting,
        Some("TCP 连接已断开".into()),
        None,
    );
    result
}
pub async fn coordinate(core: &Arc<Core>) -> Result<()> {
    let restart = tedr_protocol::endpoint::take_remote_restart(&core.root);
    for row in core.db.list("machines").await? {
        let config: MachineConfig = serde_json::from_value(row)?;
        core.fleet.install_target(core, config, false, restart)?;
    }
    Ok(())
}
