use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};

#[derive(Debug)]
pub enum Event {
    Connected,
    Disconnected,
    Failed(String),
    Data(Vec<u8>),
}

struct Packet(u8, Vec<u8>);
pub struct Terminal {
    events: Receiver<Event>,
    output: SyncSender<Packet>,
    active: Arc<AtomicBool>,
    credit: Arc<AtomicUsize>,
}

fn write_frame(out: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    let mut header = [0; 9];
    header[0] = 1;
    header[4] = kind;
    header[5..].copy_from_slice(&(data.len() as u32).to_le_bytes());
    out.write_all(&header)?;
    out.write_all(data)
}

fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0; 9];
    input.read_exact(&mut header)?;
    let n = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if header[..4] != [1, 0, 0, 0] || n > 16 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if header[4] == 2 {
        return Ok(None);
    }
    if header[4] != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

impl Terminal {
    pub fn open(machine: &str, session: &str, cols: u16, rows: u16) -> Self {
        let (tx, events) = mpsc::sync_channel(64);
        let (output, rx) = mpsc::sync_channel::<Packet>(128);
        let active = Arc::new(AtomicBool::new(false));
        let credit = Arc::new(AtomicUsize::new(0));
        let ui = Self {
            events,
            output,
            active: active.clone(),
            credit: credit.clone(),
        };
        let machine = machine.to_owned();
        let session = session.to_owned();
        thread::spawn(move || {
            let connect = || -> io::Result<_> {
                let port = env::var("TEDR_PORT")
                    .unwrap_or_else(|_| "42871".into())
                    .parse::<u16>()
                    .map_err(|_| io::ErrorKind::InvalidInput)?;
                let token = env::var("TEDR_TOKEN").map_err(|_| io::ErrorKind::PermissionDenied)?;
                let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
                socket.set_nodelay(true)?;
                socket.set_read_timeout(Some(Duration::from_secs(10)))?;
                socket.set_write_timeout(Some(Duration::from_secs(5)))?;
                let hello = serde_json::json!({"type":"hello","version":2,"channel":"terminal","token":token,"machineId":machine,"sessionId":session,"cols":cols,"rows":rows});
                writeln!(socket, "{hello}")?;
                let mut input = BufReader::new(socket.try_clone()?);
                let mut reply = String::new();
                (&mut input).take(1024).read_line(&mut reply)?;
                if reply.trim() != r#"{"ready":1}"# {
                    return Err(io::ErrorKind::NotConnected.into());
                }
                socket.set_read_timeout(None)?;
                Ok((socket, input))
            };
            let Ok((mut socket, mut input)) = connect() else {
                let _ = tx.send(Event::Failed("终端连接失败".into()));
                return;
            };
            active.store(true, Ordering::Release);
            if tx.send(Event::Connected).is_err() {
                return;
            }
            let reading = active.clone();
            thread::spawn(move || {
                while let Ok(Some(bytes)) = read_frame(&mut input) {
                    if tx.send(Event::Data(bytes)).is_err() {
                        break;
                    }
                }
                reading.store(false, Ordering::Release);
                let _ = tx.send(Event::Disconnected);
            });
            while active.load(Ordering::Acquire) {
                let amount = credit.swap(0, Ordering::AcqRel) as u32;
                if amount > 0 && write_frame(&mut socket, 1, &amount.to_le_bytes()).is_err() {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(8)) {
                    Ok(Packet(kind, bytes)) => {
                        if write_frame(&mut socket, kind, &bytes).is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            }
            active.store(false, Ordering::Release);
            let _ = socket.shutdown(Shutdown::Both);
        });
        ui
    }
    pub fn poll(&self) -> Option<Event> {
        let event = self.events.try_recv().ok()?;
        if let Event::Data(bytes) = &event {
            self.credit.fetch_add(bytes.len(), Ordering::Release);
        }
        Some(event)
    }
    pub fn write(&self, bytes: Vec<u8>) -> bool {
        self.active.load(Ordering::Acquire)
            && bytes.len() <= 1024 * 1024
            && self.output.try_send(Packet(0, bytes)).is_ok()
    }
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        self.active.load(Ordering::Acquire)
            && cols > 0
            && rows > 0
            && self
                .output
                .try_send(Packet(3, [cols.to_le_bytes(), rows.to_le_bytes()].concat()))
                .is_ok()
    }
}

#[test]
fn binary_roundtrip_and_reject_short_frame() -> io::Result<()> {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, 0, &[255, 0, 27])?;
    assert_eq!(read_frame(&mut bytes.as_slice())?, Some(vec![255, 0, 27]));
    assert!(read_frame(&mut &bytes[..10]).is_err());
    Ok(())
}
