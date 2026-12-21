use aurelix_shared::AppNotice;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
pub struct Usage {
    pub upload: Option<u64>,
    pub download: Option<u64>,
    pub total: Option<u64>,
    pub expire: Option<u64>,
}
impl Usage {
    pub fn parse(header: &str) -> Self {
        let mut out = Self::default();
        for (k, v) in header.split(';').filter_map(|s| s.trim().split_once('=')) {
            let n = v.trim().parse().ok();
            match k.trim() {
                "upload" => out.upload = n,
                "download" => out.download = n,
                "total" => out.total = n,
                "expire" => out.expire = n,
                _ => {}
            }
        }
        out
    }
}
#[derive(Serialize, Deserialize)]
pub struct Profile {
    pub yaml: String,
    pub etag: Option<String>,
    pub usage: Usage,
}
pub struct ProfileManager;
impl ProfileManager {
    pub fn load(file: &Path) -> io::Result<Option<Profile>> {
        match fs::File::open(file) {
            Ok(f) => Ok(Some(serde_json::from_reader(f)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn store(file: &Path, profile: &Profile) -> Result<(), AppNotice> {
        mihomo_core::MihomoYAMLProxyParser::parse(&profile.yaml)?;
        let save = || -> io::Result<()> {
            let mut temp =
                NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            serde_json::to_writer(&mut temp, profile)?;
            temp.as_file().sync_all()?;
            temp.persist(file)?;
            Ok(())
        };
        save().map_err(|_| AppNotice::InvalidConfigYAML)
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub async fn sync(
        session: &crate::session::AuthSessionManager,
        id: uuid::Uuid,
        path: &Path,
    ) -> Result<bool, AppNotice> {
        let current = Self::load(path).map_err(|_| AppNotice::InvalidConfigYAML)?;
        let etag = current.as_ref().and_then(|p| p.etag.as_deref());
        let mut response = session
            .authorized(
                reqwest::Method::GET,
                &format!("/v1/client/subscriptions/{id}"),
                None,
                etag,
            )
            .await?;
        if response.status().as_u16() == 304 {
            return if current.is_some() {
                Ok(false)
            } else {
                Err(AppNotice::InvalidConfigYAML)
            };
        }
        let header = |key: &str| {
            response
                .headers()
                .get(key)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let etag = header("etag");
        let usage = Usage::parse(&header("subscription-userinfo").unwrap_or_default());
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| AppNotice::NetworkError {
                detail: String::new(),
            })?
        {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(AppNotice::InvalidConfigYAML);
            }
            bytes.extend_from_slice(&chunk);
        }
        let yaml = String::from_utf8(bytes).map_err(|_| AppNotice::InvalidConfigYAML)?;
        Self::store(path, &Profile { yaml, etag, usage })?;
        Ok(true)
    }
}
