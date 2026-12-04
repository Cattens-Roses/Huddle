//! A per-user instance lock and authenticated, bounded loopback handoff.
use anyhow::{Context as _, Result};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    pid: u32,
    secret: String,
}
#[derive(Serialize, Deserialize)]
struct Message {
    secret: String,
    urls: Vec<String>,
}
pub struct Instance {
    _lock: File,
    endpoint: PathBuf,
    pub sender: UnboundedSender<Vec<String>>,
    pub receiver: UnboundedReceiver<Vec<String>>,
}
// Keep the lock in main while moving the channel into the GPUI event loop.
pub struct Guard {
    _lock: File,
    endpoint: PathBuf,
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.endpoint);
    }
}
impl Instance {
    pub fn split(
        self,
    ) -> (
        Guard,
        UnboundedSender<Vec<String>>,
        UnboundedReceiver<Vec<String>>,
    ) {
        (
            Guard {
                _lock: self._lock,
                endpoint: self.endpoint,
            },
            self.sender,
            self.receiver,
        )
    }
}
pub fn start(urls: Vec<String>) -> Result<Option<Instance>> {
    let directory = dirs::data_local_dir()
        .context("No local data directory")?
        .join("Huddle");
    std::fs::create_dir_all(&directory)?;
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let lock = options.open(directory.join("instance.lock"))?;
    let path = directory.join("instance.json");
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            // The first instance may still be writing its endpoint.
            for _ in 0..40 {
                let forwarded = (|| -> Result<()> {
                    let endpoint: Endpoint = serde_json::from_slice(&std::fs::read(&path)?)?;
                    #[cfg(target_os = "windows")]
                    unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                            endpoint.pid,
                        );
                    }
                    let mut stream = TcpStream::connect_timeout(
                        &([127, 0, 0, 1], endpoint.port).into(),
                        Duration::from_millis(250),
                    )?;
                    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
                    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                    let mut message = serde_json::to_vec(&Message {
                        secret: endpoint.secret,
                        urls: urls.clone(),
                    })?;
                    message.push(b'\n');
                    stream.write_all(&message)?;
                    let mut ack = [0];
                    stream.read_exact(&mut ack)?;
                    anyhow::ensure!(ack == [1], "Handoff rejected");
                    Ok(())
                })();
                if forwarded.is_ok() {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            anyhow::bail!("Could not contact the running Huddle instance");
        }
        Err(error) => return Err(error.into()),
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let secret = matrix_sdk::ruma::TransactionId::new().to_string();
    let endpoint = Endpoint {
        port: listener.local_addr()?.port(),
        pid: std::process::id(),
        secret: secret.clone(),
    };
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
        .open(&path)?
        .write_all(&serde_json::to_vec(&endpoint)?)?;
    let (sender, receiver) = unbounded();
    let incoming = sender.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let mut line = String::new();
            if std::io::BufReader::new((&mut stream).take(65536))
                .read_line(&mut line)
                .is_err()
            {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Message>(&line) else {
                continue;
            };
            if message.secret != secret
                || message.urls.len() > 8
                || message.urls.iter().any(|url| url.len() > 4096)
            {
                continue;
            }
            if incoming.unbounded_send(message.urls).is_ok() {
                let _ = stream.write_all(&[1]);
            }
        }
    });
    sender.unbounded_send(urls).ok();
    Ok(Some(Instance {
        _lock: lock,
        endpoint: path,
        sender,
        receiver,
    }))
}
