//! A server for updates on this computer.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;

/// Serves files with ranges. `broken_after` ends every answer of a package early.
pub struct Server {
    pub files: Mutex<HashMap<String, Vec<u8>>>,
    pub broken_after: AtomicUsize,
    pub sent: AtomicUsize,
}

impl Server {
    pub async fn start() -> (Arc<Self>, String) {
        let server = Arc::new(Self {
            files: Default::default(),
            broken_after: AtomicUsize::new(usize::MAX),
            sent: AtomicUsize::new(0),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let shared = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(shared.clone().answer(stream));
            }
        });
        (server, address)
    }

    async fn answer(self: Arc<Self>, stream: tokio::net::TcpStream) {
        let mut stream = BufReader::new(stream);
        let (mut path, mut range) = (String::new(), None);
        loop {
            let mut line = String::new();
            if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                return;
            }
            let lower = line.trim().to_ascii_lowercase();
            if let Some(rest) = line.strip_prefix("GET ") {
                path = rest.split(' ').next().unwrap().to_string();
            } else if let Some(bytes) = lower.strip_prefix("range: bytes=") {
                let (from, to) = bytes.split_once('-').unwrap();
                range = Some((from.parse::<usize>().unwrap(), to.parse::<usize>().ok()));
            } else if lower.is_empty() {
                break;
            }
        }
        let file = self.files.lock().unwrap().get(&path).cloned();
        let (head, body) = match (file, range) {
            (None, _) => ("HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n".to_string(), Vec::new()),
            (Some(file), None) => (format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n", file.len()), file),
            (Some(file), Some((from, to))) => {
                let to = to.unwrap_or(usize::MAX).min(file.len() - 1);
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\ncontent-range: bytes {from}-{to}/{}\r\n",
                    to + 1 - from,
                    file.len()
                );
                (head, file[from..=to].to_vec())
            }
        };
        let end = body.len().min(self.broken_after.load(Ordering::SeqCst));
        self.sent.fetch_add(end, Ordering::SeqCst);
        let head = format!("{head}etag: \"one\"\r\nconnection: close\r\n\r\n");
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(&body[..end]).await;
        let _ = stream.shutdown().await;
    }
}
