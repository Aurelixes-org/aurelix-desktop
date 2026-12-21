use aurelix_shared::AppNotice;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{client::conn::http1, Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use std::{io, pin::Pin, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{sleep, timeout, Instant};
use tokio_tungstenite::{client_async, WebSocketStream};

pub trait LocalStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> LocalStream for T {}
pub type Stream = Pin<Box<dyn LocalStream>>;
pub struct MihomoClient {
    pub endpoint: std::path::PathBuf,
}
impl MihomoClient {
    async fn open(&self) -> io::Result<Stream> {
        #[cfg(unix)]
        {
            Ok(Box::pin(
                tokio::net::UnixStream::connect(&self.endpoint).await?,
            ))
        }
        #[cfg(windows)]
        {
            Ok(Box::pin(
                tokio::net::windows::named_pipe::ClientOptions::new().open(&self.endpoint)?,
            ))
        }
    }
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> Result<Bytes, AppNotice> {
        timeout(Duration::from_secs(5), async {
            let stream = self
                .open()
                .await
                .map_err(|_| AppNotice::KernelUnavailable)?;
            let (mut sender, conn) = http1::handshake(TokioIo::new(stream))
                .await
                .map_err(|_| AppNotice::KernelNotReady)?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header("Host", "localhost")
                .header("Content-Type", "application/json")
                .body(Full::new(body))
                .map_err(|_| AppNotice::KernelNotReady)?;
            let response = sender
                .send_request(request)
                .await
                .map_err(|_| AppNotice::KernelNotReady)?;
            if !response.status().is_success() {
                return Err(if response.status() == StatusCode::BAD_REQUEST {
                    AppNotice::InvalidConfigYAML
                } else {
                    AppNotice::KernelNotReady
                });
            }
            Limited::new(response.into_body(), 16 * 1024 * 1024)
                .collect()
                .await
                .map(|body| body.to_bytes())
                .map_err(|_| AppNotice::KernelNotReady)
        })
        .await
        .map_err(|_| AppNotice::KernelNotReady)?
    }
    pub async fn reload(&self, config_path: &str) -> Result<(), AppNotice> {
        let payload = serde_json::json!({"path":config_path}).to_string();
        self.request(Method::PUT, "/configs?force=true", payload.into())
            .await?;
        self.wait_ready().await
    }
    pub async fn wait_ready(&self) -> Result<(), AppNotice> {
        let deadline = Instant::now() + Duration::from_secs(12);
        tokio::time::timeout_at(deadline, async {
            loop {
                if self
                    .request(Method::GET, "/version", Bytes::new())
                    .await
                    .is_ok()
                {
                    return;
                }
                sleep(Duration::from_millis(120)).await;
            }
        })
        .await
        .map_err(|_| AppNotice::KernelNotReady)
    }
    pub async fn subscribe(&self, feed: Feed) -> Result<WebSocketStream<Stream>, AppNotice> {
        let url = match feed {
            Feed::Traffic => "ws://localhost/traffic",
            Feed::Connections => "ws://localhost/connections",
            Feed::Logs => "ws://localhost/logs",
        };
        timeout(Duration::from_secs(4), async {
            let stream = self
                .open()
                .await
                .map_err(|_| AppNotice::KernelUnavailable)?;
            client_async(url, stream)
                .await
                .map(|(socket, _)| socket)
                .map_err(|_| AppNotice::KernelNotReady)
        })
        .await
        .map_err(|_| AppNotice::KernelNotReady)?
    }
}
pub enum Feed {
    Traffic,
    Connections,
    Logs,
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;
    #[tokio::test]
    async fn version_over_local_socket() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = dir.path().join("control");
        let listener = UnixListener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 1024];
            let count = stream.read(&mut buf).await.unwrap();
            assert!(buf[..count].starts_with(b"GET /version HTTP/1.1"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap()
        });
        MihomoClient { endpoint }.wait_ready().await.unwrap();
        server.await.unwrap();
    }
}
