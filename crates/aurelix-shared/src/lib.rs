use serde::{Deserialize, Serialize};
use std::path::PathBuf;
pub mod defaults;
pub mod diag;
pub mod endpoints;
pub mod region;
pub mod rules;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AppNotice {
    AccountDisabled,
    NoActivePlan,
    PlanQuotaExhausted {
        plan_name: String,
    },
    DeviceLimitExceeded {
        plan_name: Option<String>,
        limit: Option<i32>,
    },
    PlanInactive,
    AutoDisconnectedAccountDisabled,
    AutoDisconnectedPlanExpired,
    AutoDisconnectedQuotaExhausted {
        plan_name: String,
    },
    AutoDisconnectedDeviceUnbound {
        plan_name: String,
    },
    TunHelperRequired,
    TunHelperUpgradeRequired,
    NetworkProtectionUnavailable,
    InvalidPortRange,
    LaunchAtLoginFailed {
        detail: String,
    },
    HelperInstallFailed {
        detail: String,
    },
    HelperDaemonDidNotStart,
    SignInRequiredToSync,
    NoActiveMembershipToSync,
    NodesNotSynced,
    InvalidCredentials,
    SessionExpired,
    OauthSecurityFailed,
    TokenReuseDetected,
    NetworkError {
        detail: String,
    },
    InvalidURL {
        url: String,
    },
    InvalidConfigYAML,
    CustomRuleEmpty,
    CustomRuleInvalid,
    ProxySelectionFailed,
    UpdateFailed,
    UpdatePackageUnavailable,
    UpdateInstallerUnavailable,
    KernelUnavailable,
    KernelNotReady,
    SystemProxyFailed {
        detail: String,
    },
    ServerError {
        status_code: i32,
        message: String,
    },
    Raw {
        message: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KernelExecutionMode {
    User,
    Privileged,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CoreLifecycleState {
    Stopped,
    Starting,
    Running {
        mode: KernelExecutionMode,
        version: String,
    },
    Reloading,
    Stopping,
    Failed {
        notice: AppNotice,
    },
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyMode {
    Rule,
    Global,
    Direct,
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelperDaemonInstallState {
    NotRegistered,
    Enabled,
    RequiresApproval,
    NotFound,
    #[serde(other)]
    Unknown,
}
pub const KEYRING_SERVICE: &str = if cfg!(debug_assertions) {
    "link.aurelixes.desktop.dev"
} else {
    "link.aurelixes.desktop"
};

pub const USER_IPC_DIR_NAME: &str = if cfg!(debug_assertions) {
    "aurelix-dev"
} else {
    "aurelix"
};

pub const USER_PIPE_PREFIX: &str = if cfg!(debug_assertions) {
    r"\\.\pipe\aurelix-core-dev-"
} else {
    r"\\.\pipe\aurelix-core-"
};

pub fn isolate_app_data_dir(base: PathBuf) -> PathBuf {
    if cfg!(debug_assertions) {
        base.join("dev")
    } else {
        base
    }
}

pub struct AppPaths {
    pub data: PathBuf,
}
impl AppPaths {
    pub fn proxy_snapshot(&self) -> PathBuf {
        self.data.join("proxy_snapshot.json")
    }
    pub fn tun_dns_snapshot(&self) -> PathBuf {
        self.data.join("tun_dns_snapshot.json")
    }
    pub fn custom_rules(&self) -> PathBuf {
        self.data.join("custom_rules.json")
    }
}
