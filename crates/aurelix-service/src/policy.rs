use aurelix_shared::{diag_warn, AppNotice};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UserStatus {
    Active,
    Disabled,
    #[serde(other)]
    Unknown,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Applied,
    Partial,
    Pending,
    Expired,
    PlanClosed,
    UserDisabled,
    QuotaExhausted,
    Cancelled,
    #[serde(other)]
    Unknown,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ServiceState {
    Active,
    Preparing,
    Limited,
    Pausing,
    Paused,
    Expired,
    Cancelled,
    #[serde(other)]
    Unknown,
}
#[derive(Deserialize, Clone)]
pub struct User {
    pub status: UserStatus,
}
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub membership_id: Uuid,
    pub plan_name: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub status: Status,
    pub service_state: Option<ServiceState>,
    pub monthly_traffic_bytes: Option<String>,
    pub used_traffic_bytes: Option<String>,
    pub bound_device_count: Option<u64>,
}
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Traffic {
    pub balance_bytes: String,
}
#[derive(Deserialize, Clone)]
pub struct Account {
    pub user: User,
    pub memberships: Vec<Plan>,
    pub traffic: Option<Traffic>,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Uuid,
    pub membership_id: Option<Uuid>,
    pub hwid: String,
    pub is_current: bool,
}
#[derive(Deserialize)]
pub struct DeviceList {
    pub devices: Vec<Device>,
}

pub fn current_unbind_target(devices: &[Device], id: Uuid) -> Option<&Device> {
    devices.iter().find(|d| d.id == id && d.is_current)
}

pub fn is_connection_policy_rejection(notice: &AppNotice) -> bool {
    matches!(
        notice,
        AppNotice::AutoDisconnectedAccountDisabled
            | AppNotice::AutoDisconnectedPlanExpired
            | AppNotice::AutoDisconnectedQuotaExhausted { .. }
            | AppNotice::AutoDisconnectedDeviceUnbound { .. }
    )
}

impl Account {
    pub fn eligible(
        &self,
        id: Option<Uuid>,
        now: DateTime<Utc>,
        connected: bool,
    ) -> Result<&Plan, AppNotice> {
        if self.user.status != UserStatus::Active {
            return Err(if connected {
                AppNotice::AutoDisconnectedAccountDisabled
            } else {
                AppNotice::AccountDisabled
            });
        }
        let requested = id.and_then(|id| self.memberships.iter().find(|p| p.membership_id == id));
        let quota_notice = |plan: &Plan| {
            let plan_name = plan.plan_name.clone();
            if connected {
                AppNotice::AutoDisconnectedQuotaExhausted { plan_name }
            } else {
                AppNotice::PlanQuotaExhausted { plan_name }
            }
        };
        if let Some(plan) = requested.filter(|p| p.is_unexpired_quota_exhausted(now)) {
            return Err(quota_notice(plan));
        }
        let Some(plan) = requested.filter(|p| p.is_active(now)) else {
            if self.active_plan(None, now).is_none() {
                if let Some(plan) = self
                    .memberships
                    .iter()
                    .find(|p| p.is_unexpired_quota_exhausted(now))
                {
                    return Err(quota_notice(plan));
                }
            }
            return Err(if connected {
                AppNotice::AutoDisconnectedPlanExpired
            } else {
                AppNotice::NoActivePlan
            });
        };
        let bytes = |field: &str, s: Option<&str>| {
            s.unwrap_or("0").parse::<u128>().map_err(|error| {
                diag_warn!(
                    "policy",
                    "parse traffic field {field} failed for plan {}: {error}",
                    plan.membership_id
                );
                AppNotice::NetworkError {
                    detail: String::new(),
                }
            })
        };
        let quota = bytes("monthlyTrafficBytes", plan.monthly_traffic_bytes.as_deref())?;
        if quota > 0
            && bytes("usedTrafficBytes", plan.used_traffic_bytes.as_deref())? >= quota
            && bytes(
                "balanceBytes",
                self.traffic.as_ref().map(|t| t.balance_bytes.as_str()),
            )? == 0
        {
            return Err(quota_notice(plan));
        }
        Ok(plan)
    }

    pub fn active_plan(&self, preferred_id: Option<Uuid>, now: DateTime<Utc>) -> Option<&Plan> {
        if self.user.status != UserStatus::Active {
            return None;
        }
        if let Some(id) = preferred_id {
            if let Some(plan) = self
                .memberships
                .iter()
                .find(|p| p.membership_id == id && p.is_active(now))
            {
                return Some(plan);
            }
        }
        self.memberships.iter().find(|p| p.is_active(now))
    }
}
impl Plan {
    fn is_unexpired_quota_exhausted(&self, now: DateTime<Utc>) -> bool {
        self.status == Status::QuotaExhausted && self.expires_at.is_some_and(|at| at > now)
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        let state_active = match self.service_state {
            Some(ServiceState::Active | ServiceState::Limited | ServiceState::Preparing) => true,
            Some(_) => false,
            None => matches!(
                self.status,
                Status::Applied | Status::Partial | Status::Pending
            ),
        };
        state_active && self.expires_at.is_none_or(|at| at > now)
    }

    pub fn check_device(&self, devices: &[Device]) -> Result<(), AppNotice> {
        if self.bound_device_count == Some(0)
            || !devices
                .iter()
                .any(|d| d.membership_id == Some(self.membership_id) && d.is_current)
        {
            return Err(AppNotice::AutoDisconnectedDeviceUnbound {
                plan_name: self.plan_name.clone(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan() -> Plan {
        Plan {
            membership_id: Uuid::from_u128(1),
            plan_name: "Plan".into(),
            expires_at: None,
            status: Status::Applied,
            service_state: None,
            monthly_traffic_bytes: Some("100".into()),
            used_traffic_bytes: Some("100".into()),
            bound_device_count: Some(1),
        }
    }
    #[test]
    fn strict_membership_and_count() {
        let mut plan = plan();
        let mut device = Device {
            id: Uuid::from_u128(2),
            membership_id: None,
            hwid: "test".into(),
            is_current: true,
        };
        assert!(plan.check_device(&[device.clone()]).is_err());
        device.membership_id = Some(plan.membership_id);
        assert!(plan.check_device(&[device.clone()]).is_ok());
        plan.bound_device_count = Some(0);
        assert!(plan.check_device(&[device]).is_err());
    }
    #[test]
    fn quota_and_packs() {
        let p = plan();
        let id = p.membership_id;
        let mut account = Account {
            user: User {
                status: UserStatus::Active,
            },
            memberships: vec![p],
            traffic: None,
        };
        assert!(matches!(
            account.eligible(Some(id), Utc::now(), false),
            Err(AppNotice::PlanQuotaExhausted { .. })
        ));
        account.traffic = Some(Traffic {
            balance_bytes: "1".into(),
        });
        assert!(account.eligible(Some(id), Utc::now(), true).is_ok());
        account.memberships[0].expires_at = Some(Utc::now());
        assert!(matches!(
            account.eligible(Some(id), Utc::now(), true),
            Err(AppNotice::AutoDisconnectedPlanExpired)
        ));
    }

    #[test]
    fn traffic_parse_error_does_not_request_disconnect() {
        let plan = plan();
        let id = plan.membership_id;
        let mut account = Account {
            user: User {
                status: UserStatus::Active,
            },
            memberships: vec![plan],
            traffic: None,
        };
        let now = Utc::now();
        let quota = account.eligible(Some(id), now, true).err().unwrap();
        assert!(is_connection_policy_rejection(&quota));

        account.memberships[0].monthly_traffic_bytes =
            Some("340282366920938463463374607431768211456".into());
        let error = account.eligible(Some(id), now, true).err().unwrap();
        assert!(matches!(error, AppNotice::NetworkError { .. }));
        assert!(!is_connection_policy_rejection(&error));
    }

    #[test]
    fn active_plan_selection_requires_active_user_and_plan() {
        let now = Utc::now();
        let expired_id = Uuid::from_u128(10);
        let first_active_id = Uuid::from_u128(11);
        let second_active_id = Uuid::from_u128(12);

        let expired = Plan {
            membership_id: expired_id,
            plan_name: "Expired".into(),
            expires_at: Some(now - chrono::Duration::seconds(1)),
            status: Status::Applied,
            service_state: Some(ServiceState::Active),
            monthly_traffic_bytes: None,
            used_traffic_bytes: None,
            bound_device_count: None,
        };
        let first_active = Plan {
            membership_id: first_active_id,
            plan_name: "First".into(),
            expires_at: Some(now + chrono::Duration::hours(1)),
            status: Status::Applied,
            service_state: Some(ServiceState::Active),
            monthly_traffic_bytes: None,
            used_traffic_bytes: None,
            bound_device_count: None,
        };
        let second_active = Plan {
            membership_id: second_active_id,
            plan_name: "Second".into(),
            expires_at: None,
            status: Status::Partial,
            service_state: None,
            monthly_traffic_bytes: None,
            used_traffic_bytes: None,
            bound_device_count: None,
        };

        let mut account = Account {
            user: User {
                status: UserStatus::Disabled,
            },
            memberships: vec![expired.clone(), first_active.clone(), second_active.clone()],
            traffic: None,
        };
        assert!(account.active_plan(None, now).is_none());

        account.user.status = UserStatus::Active;
        assert_eq!(
            account.active_plan(None, now).map(|p| p.membership_id),
            Some(first_active_id)
        );
        assert_eq!(
            account
                .active_plan(Some(second_active_id), now)
                .map(|p| p.membership_id),
            Some(second_active_id)
        );
        assert_eq!(
            account
                .active_plan(Some(expired_id), now)
                .map(|p| p.membership_id),
            Some(first_active_id)
        );

        account.memberships = vec![expired];
        assert!(account.active_plan(Some(expired_id), now).is_none());
    }

    #[test]
    fn service_state_and_status_fallback_match_control_semantics() {
        let now = Utc::now();
        let make_account = |service_state: Option<ServiceState>,
                            status: Status,
                            expires_at: Option<DateTime<Utc>>| {
            let id = Uuid::from_u128(100);
            let p = Plan {
                membership_id: id,
                plan_name: "Pro".into(),
                expires_at,
                status,
                service_state,
                monthly_traffic_bytes: Some("1000".into()),
                used_traffic_bytes: Some("100".into()),
                bound_device_count: Some(1),
            };
            (
                id,
                Account {
                    user: User {
                        status: UserStatus::Active,
                    },
                    memberships: vec![p],
                    traffic: None,
                },
            )
        };

        // serviceState present: active / limited / preparing stay eligible during Control reconcile
        for state in [
            ServiceState::Active,
            ServiceState::Limited,
            ServiceState::Preparing,
        ] {
            let (id, account) = make_account(
                Some(state),
                Status::Pending,
                Some(now + chrono::Duration::days(1)),
            );
            assert!(account.memberships[0].is_active(now));
            assert!(account.eligible(Some(id), now, true).is_ok());
            assert!(account.eligible(Some(id), now, false).is_ok());
        }

        // serviceState present: blocked/terminal states are ineligible and trigger disconnect
        for state in [
            ServiceState::Pausing,
            ServiceState::Paused,
            ServiceState::Expired,
            ServiceState::Cancelled,
            ServiceState::Unknown,
        ] {
            let (id, account) = make_account(
                Some(state),
                Status::Applied,
                Some(now + chrono::Duration::days(1)),
            );
            assert!(!account.memberships[0].is_active(now));
            assert!(matches!(
                account.eligible(Some(id), now, true),
                Err(AppNotice::AutoDisconnectedPlanExpired)
            ));
            assert!(matches!(
                account.eligible(Some(id), now, false),
                Err(AppNotice::NoActivePlan)
            ));
        }

        // expiresAt <= now always disconnects even if serviceState is preparing/active
        let (id, expired_preparing) =
            make_account(Some(ServiceState::Preparing), Status::Pending, Some(now));
        assert!(!expired_preparing.memberships[0].is_active(now));
        assert!(matches!(
            expired_preparing.eligible(Some(id), now, true),
            Err(AppNotice::AutoDisconnectedPlanExpired)
        ));

        // serviceState absent: fallback to status
        for status in [Status::Applied, Status::Partial, Status::Pending] {
            let (id, account) = make_account(None, status, Some(now + chrono::Duration::days(1)));
            assert!(account.memberships[0].is_active(now));
            assert!(account.eligible(Some(id), now, true).is_ok());
        }
        for status in [
            Status::Expired,
            Status::PlanClosed,
            Status::UserDisabled,
            Status::Cancelled,
            Status::Unknown,
        ] {
            let (id, account) = make_account(None, status, Some(now + chrono::Duration::days(1)));
            assert!(!account.memberships[0].is_active(now));
            assert!(matches!(
                account.eligible(Some(id), now, true),
                Err(AppNotice::AutoDisconnectedPlanExpired)
            ));
        }
    }

    #[test]
    fn quota_paused_plan_is_inactive_and_reports_exhaustion_before_byte_checks() {
        let now = Utc::now();
        let id = plan().membership_id;
        let mut account = Account {
            user: User {
                status: UserStatus::Active,
            },
            memberships: vec![Plan {
                status: Status::QuotaExhausted,
                expires_at: Some(now + chrono::Duration::hours(1)),
                used_traffic_bytes: None,
                ..plan()
            }],
            traffic: Some(Traffic {
                balance_bytes: "1".into(),
            }),
        };
        let connect_notice = AppNotice::PlanQuotaExhausted {
            plan_name: "Plan".into(),
        };
        let heartbeat_notice = AppNotice::AutoDisconnectedQuotaExhausted {
            plan_name: "Plan".into(),
        };
        assert!(is_connection_policy_rejection(&heartbeat_notice));
        for state in [
            Some(ServiceState::Pausing),
            Some(ServiceState::Paused),
            None,
        ] {
            account.memberships[0].service_state = state;
            assert!(account.active_plan(Some(id), now).is_none());
            assert_eq!(
                account.eligible(Some(id), now, false).err(),
                Some(connect_notice.clone())
            );
            assert_eq!(
                account.eligible(None, now, false).err(),
                Some(connect_notice.clone())
            );
            assert_eq!(
                account.eligible(Some(id), now, true).err(),
                Some(heartbeat_notice.clone())
            );
            assert_eq!(
                account.eligible(Some(Uuid::from_u128(2)), now, true).err(),
                Some(heartbeat_notice.clone())
            );
        }

        for expires_at in [Some(now), Some(now - chrono::Duration::seconds(1)), None] {
            account.memberships[0].expires_at = expires_at;
            assert_eq!(
                account.eligible(Some(id), now, false).err(),
                Some(AppNotice::NoActivePlan)
            );
            assert_eq!(
                account.eligible(Some(id), now, true).err(),
                Some(AppNotice::AutoDisconnectedPlanExpired)
            );
        }
    }

    #[test]
    fn quota_notices_follow_the_requested_plan_and_account_status() {
        let now = Utc::now();
        let active_id = plan().membership_id;
        let exhausted_id = Uuid::from_u128(2);
        let mut account = Account {
            user: User {
                status: UserStatus::Active,
            },
            memberships: vec![
                Plan {
                    membership_id: exhausted_id,
                    plan_name: "Exhausted".into(),
                    status: Status::QuotaExhausted,
                    service_state: Some(ServiceState::Paused),
                    expires_at: Some(now + chrono::Duration::hours(1)),
                    ..plan()
                },
                Plan {
                    used_traffic_bytes: Some("25".into()),
                    ..plan()
                },
            ],
            traffic: None,
        };
        assert_eq!(
            account
                .active_plan(Some(exhausted_id), now)
                .map(|p| p.membership_id),
            Some(active_id)
        );
        assert!(account.eligible(Some(active_id), now, true).is_ok());
        assert_eq!(
            account.eligible(Some(exhausted_id), now, true).err(),
            Some(AppNotice::AutoDisconnectedQuotaExhausted {
                plan_name: "Exhausted".into()
            })
        );
        assert_eq!(
            account.eligible(Some(Uuid::from_u128(3)), now, true).err(),
            Some(AppNotice::AutoDisconnectedPlanExpired)
        );

        for status in [
            Status::Expired,
            Status::Cancelled,
            Status::PlanClosed,
            Status::UserDisabled,
        ] {
            account.memberships[0].status = status;
            assert_eq!(
                account.eligible(Some(exhausted_id), now, true).err(),
                Some(AppNotice::AutoDisconnectedPlanExpired)
            );
        }

        account.memberships[0].status = Status::QuotaExhausted;
        account.user.status = UserStatus::Disabled;
        assert_eq!(
            account.eligible(None, now, false).err(),
            Some(AppNotice::AccountDisabled)
        );
        assert_eq!(
            account.eligible(Some(exhausted_id), now, true).err(),
            Some(AppNotice::AutoDisconnectedAccountDisabled)
        );
    }

    #[test]
    fn current_unbind_target_allows_only_current_device() {
        let current_id = Uuid::from_u128(1);
        let other_id = Uuid::from_u128(2);
        let missing_id = Uuid::from_u128(3);
        let plan_id = Uuid::from_u128(10);
        let devices = vec![
            Device {
                id: current_id,
                membership_id: Some(plan_id),
                hwid: "hwid-current".into(),
                is_current: true,
            },
            Device {
                id: other_id,
                membership_id: Some(plan_id),
                hwid: "hwid-other".into(),
                is_current: false,
            },
        ];

        assert_eq!(
            current_unbind_target(&devices, current_id).map(|d| d.id),
            Some(current_id)
        );
        assert!(current_unbind_target(&devices, other_id).is_none());
        assert!(current_unbind_target(&devices, missing_id).is_none());
    }
}
