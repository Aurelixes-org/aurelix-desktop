use super::*;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Mutex};
use uuid::Uuid;

/// Endpoints that operate on the signed-in account. Implementations keep tokens
/// behind this boundary so the UI can only request specific account operations.
#[allow(async_fn_in_trait)]
pub trait AurelixApi {
    async fn account_summary(&self) -> Result<Value, AppNotice>;
    async fn traffic_usage_entries(
        &self,
        earliest_period: Option<&str>,
    ) -> Result<Option<Vec<TrafficUsageEntry>>, AppNotice>;
    async fn devices(&self) -> Result<Value, AppNotice>;
    async fn bind_device(&self, id: Uuid, device: DeviceMetadata) -> Result<Value, AppNotice>;
    async fn unbind_device(&self, id: Uuid) -> Result<(), AppNotice>;
}
#[cfg(any(windows, target_os = "linux"))]
impl AurelixApi for session::AuthSessionManager {
    async fn account_summary(&self) -> Result<Value, AppNotice> {
        self.account().await
    }
    async fn traffic_usage_entries(
        &self,
        earliest_period: Option<&str>,
    ) -> Result<Option<Vec<TrafficUsageEntry>>, AppNotice> {
        self.traffic_usage_entries(earliest_period).await
    }
    async fn devices(&self) -> Result<Value, AppNotice> {
        self.json(reqwest::Method::GET, "/v1/client/devices", None)
            .await
    }
    async fn bind_device(&self, id: Uuid, device: DeviceMetadata) -> Result<Value, AppNotice> {
        self.json(
            reqwest::Method::POST,
            "/v1/client/devices",
            Some(json!({"membershipId":id,"device":device})),
        )
        .await
    }
    async fn unbind_device(&self, id: Uuid) -> Result<(), AppNotice> {
        self.authorized(
            reqwest::Method::DELETE,
            &format!("/v1/client/devices/{id}"),
            None,
            None,
        )
        .await
        .map(|_| ())
    }
}
pub struct LocalDevAurelixApi {
    pub summary: Value,
    bound: Mutex<BTreeMap<Uuid, Value>>,
}
impl LocalDevAurelixApi {
    pub fn new(summary: Value) -> Self {
        Self {
            summary,
            bound: Mutex::default(),
        }
    }
}
impl AurelixApi for LocalDevAurelixApi {
    async fn account_summary(&self) -> Result<Value, AppNotice> {
        let mut summary = self.summary.clone();
        let bound = self
            .bound
            .lock()
            .map_err(|_| AppNotice::KernelUnavailable)?;
        if let Some(plans) = summary["memberships"].as_array_mut() {
            for plan in plans {
                plan["boundDeviceCount"] = bound
                    .values()
                    .filter(|v| v["membershipId"] == plan["membershipId"])
                    .count()
                    .into();
            }
        }
        Ok(summary)
    }
    async fn traffic_usage_entries(
        &self,
        _earliest_period: Option<&str>,
    ) -> Result<Option<Vec<TrafficUsageEntry>>, AppNotice> {
        Ok(Some(Vec::new()))
    }
    async fn devices(&self) -> Result<Value, AppNotice> {
        let bound = self
            .bound
            .lock()
            .map_err(|_| AppNotice::KernelUnavailable)?;
        Ok(json!({"devices":bound.values().collect::<Vec<_>>()}))
    }
    async fn bind_device(
        &self,
        membership: Uuid,
        device: DeviceMetadata,
    ) -> Result<Value, AppNotice> {
        let id = membership.to_string();
        let plan = self.summary["memberships"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["membershipId"] == id))
            .ok_or(AppNotice::PlanInactive)?;
        let mut bound = self
            .bound
            .lock()
            .map_err(|_| AppNotice::KernelUnavailable)?;
        let devices = bound.values().filter(|d| d["membershipId"] == id);
        if let Some(existing) = devices.clone().find(|d| d["hwid"] == device.hwid) {
            return Ok(json!({"device":existing}));
        }
        if let Some(limit) = plan["deviceLimit"].as_i64().filter(|n| *n > 0) {
            if devices.count() >= limit as usize {
                return Err(AppNotice::DeviceLimitExceeded {
                    plan_name: plan["planName"].as_str().map(str::to_owned),
                    limit: i32::try_from(limit).ok(),
                });
            }
        }
        let key = Uuid::new_v4();
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mut row = serde_json::to_value(device).map_err(|_| AppNotice::KernelUnavailable)?;
        for (k, v) in [
            ("id", json!(key)),
            ("membershipId", json!(membership)),
            ("lastSeenAt", json!(now)),
            ("createdAt", json!(now)),
            ("isCurrent", json!(true)),
        ] {
            row[k] = v
        }
        bound.insert(key, row.clone());
        Ok(json!({"device":row}))
    }
    async fn unbind_device(&self, id: Uuid) -> Result<(), AppNotice> {
        self.bound
            .lock()
            .map_err(|_| AppNotice::KernelUnavailable)?
            .remove(&id);
        Ok(())
    }
}
