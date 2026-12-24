use aurelix_shared::{diag_error, diag_warn, AppNotice};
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
        self.request_with_logging(method, path, body, true).await
    }

    async fn request_with_logging(
        &self,
        method: Method,
        path: &str,
        body: Bytes,
        log_errors: bool,
    ) -> Result<Bytes, AppNotice> {
        let method_str = method.clone();
        timeout(Duration::from_secs(5), async {
            let stream = self.open().await.map_err(|e| {
                if log_errors {
                    diag_error!(
                        "mihomo-ipc",
                        "{method_str} {path} open {} failed: {e}",
                        self.endpoint.display()
                    );
                }
                AppNotice::KernelUnavailable
            })?;
            let (mut sender, conn) = http1::handshake(TokioIo::new(stream))
                .await
                .map_err(|e| {
                    if log_errors {
                        diag_error!(
                            "mihomo-ipc",
                            "{method_str} {path} http1 handshake failed: {e}"
                        );
                    }
                    AppNotice::KernelNotReady
                })?;
            tokio::spawn(async move {
                if let Err(e) = conn.await {
                    diag_warn!("mihomo-ipc", "http1 connection closed with error: {e}");
                }
            });
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header("Host", "localhost")
                .header("Content-Type", "application/json")
                .body(Full::new(body))
                .map_err(|e| {
                    if log_errors {
                        diag_error!("mihomo-ipc", "{method_str} {path} build request failed: {e}");
                    }
                    AppNotice::KernelNotReady
                })?;
            let response = sender.send_request(request).await.map_err(|e| {
                if log_errors {
                    diag_error!("mihomo-ipc", "{method_str} {path} send failed: {e}");
                }
                AppNotice::KernelNotReady
            })?;
            if !response.status().is_success() {
                let status = response.status();
                if log_errors {
                    diag_error!(
                        "mihomo-ipc",
                        "{method_str} {path} -> HTTP {}",
                        status.as_u16()
                    );
                }
                return Err(if status == StatusCode::BAD_REQUEST {
                    AppNotice::InvalidConfigYAML
                } else {
                    AppNotice::KernelNotReady
                });
            }
            Limited::new(response.into_body(), 16 * 1024 * 1024)
                .collect()
                .await
                .map(|body| body.to_bytes())
                .map_err(|e| {
                    if log_errors {
                        diag_error!("mihomo-ipc", "{method_str} {path} read body failed: {e}");
                    }
                    AppNotice::KernelNotReady
                })
        })
        .await
        .map_err(|_| {
            if log_errors {
                diag_error!("mihomo-ipc", "{method_str} {path} timed out after 5s");
            }
            AppNotice::KernelNotReady
        })?
    }
    pub async fn reload(&self, config_path: &str) -> Result<(), AppNotice> {
        let payload = serde_json::json!({"path":config_path}).to_string();
        self.request(Method::PUT, "/configs?force=true", payload.into())
            .await?;
        self.wait_ready().await
    }
    pub async fn wait_ready(&self) -> Result<(), AppNotice> {
        self.wait_ready_with_check(|| None).await
    }
    pub async fn wait_ready_with_check<F>(&self, mut exited: F) -> Result<(), AppNotice>
    where
        F: FnMut() -> Option<String>,
    {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(status) = exited() {
                diag_error!(
                    "mihomo-ipc",
                    "kernel process exited before controller became ready: {status}"
                );
                return Err(AppNotice::KernelUnavailable);
            }
            let last_err = match self
                .request_with_logging(Method::GET, "/version", Bytes::new(), false)
                .await
            {
                Ok(_) => return Ok(()),
                Err(err) => err,
            };
            if Instant::now() >= deadline {
                diag_error!(
                    "mihomo-ipc",
                    "wait_ready timed out after 12s on {} (last_err={last_err:?})",
                    self.endpoint.display()
                );
                return Err(AppNotice::KernelNotReady);
            }
            sleep(Duration::from_millis(20)).await;
        }
    }
    pub async fn subscribe(&self, feed: Feed) -> Result<WebSocketStream<Stream>, AppNotice> {
        let url = match feed {
            Feed::Traffic => "ws://localhost/traffic",
            Feed::Connections => "ws://localhost/connections",
            Feed::Logs => "ws://localhost/logs",
        };
        timeout(Duration::from_secs(4), async {
            let stream = self.open().await.map_err(|e| {
                diag_error!("mihomo-ipc", "subscribe {url} open failed: {e}");
                AppNotice::KernelUnavailable
            })?;
            client_async(url, stream)
                .await
                .map(|(socket, _)| socket)
                .map_err(|e| {
                    diag_error!("mihomo-ipc", "subscribe {url} ws handshake failed: {e}");
                    AppNotice::KernelNotReady
                })
        })
        .await
        .map_err(|_| {
            diag_error!("mihomo-ipc", "subscribe {url} timed out after 4s");
            AppNotice::KernelNotReady
        })?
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

    #[tokio::test]
    async fn wait_ready_polls_promptly_after_socket_appears() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = dir.path().join("delayed-control");
        let bind_path = endpoint.clone();
        let server = tokio::spawn(async move {
            sleep(Duration::from_millis(35)).await;
            let listener = UnixListener::bind(&bind_path).unwrap();
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 1024];
            let count = stream.read(&mut buf).await.unwrap();
            assert!(buf[..count].starts_with(b"GET /version HTTP/1.1"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
        });
        let started = Instant::now();
        MihomoClient { endpoint }.wait_ready().await.unwrap();
        let elapsed = started.elapsed();
        server.await.unwrap();
        assert!(
            elapsed < Duration::from_millis(160),
            "expected fast 20ms readiness polling, took {elapsed:?}"
        );
    }
}
