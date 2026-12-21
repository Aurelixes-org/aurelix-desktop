use crate::{
    controller::{AppController, Runtime},
    exit_cleanup,
    state::{Changes, Favorite},
};
use aurelix_shared::{region::ProxyRegionFlag, ProxyMode};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{
    image::Image,
    menu::{CheckMenuItem, CheckMenuItemBuilder, Menu, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager,
};

const TRAY_ID: &str = "main";
const MAX_QUICK_NODES: usize = 20;
const APP_ICON_PNG: &[u8] = include_bytes!("../icons/128x128.png");
const TRAY_ICON_PNG: &[u8] = include_bytes!("../icons/32x32.png");

#[derive(Clone)]
struct NodeAction {
    plan_id: uuid::Uuid,
    choice: Favorite,
    item: CheckMenuItem<tauri::Wry>,
}

pub struct TrayLabels {
    labels: Mutex<BTreeMap<String, String>>,
    node_actions: Mutex<BTreeMap<String, NodeAction>>,
    last_speed: Mutex<Option<Instant>>,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            labels: Mutex::new(BTreeMap::new()),
            node_actions: Mutex::new(BTreeMap::new()),
            last_speed: Mutex::new(None),
        }
    }
}

impl TrayLabels {
    fn get(&self, key: &str) -> String {
        self.labels
            .lock()
            .ok()
            .and_then(|map| map.get(key).cloned())
            .unwrap_or_default()
    }
}

fn format_template(template: &str, value: &str) -> String {
    template.replacen("%@", value, 1)
}

fn format_rate_int(bytes_per_sec: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * 1024 * 1024;
    if bytes_per_sec >= GB {
        format!("{} GB/s", bytes_per_sec / GB)
    } else if bytes_per_sec >= MB {
        format!("{} MB/s", bytes_per_sec / MB)
    } else if bytes_per_sec >= KB {
        format!("{} KB/s", bytes_per_sec / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn init(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        match Image::from_bytes(APP_ICON_PNG) {
            Ok(icon) => {
                if let Err(err) = window.set_icon(icon) {
                    aurelix_shared::diag_warn!("tray", "failed to set main window icon: {err}");
                }
            }
            Err(err) => aurelix_shared::diag_warn!("tray", "failed to decode app icon: {err}"),
        }
    }

    let initial_menu = Menu::new(app)?;
    let open_item = MenuItemBuilder::with_id("tray_open", "Aurelix").build(app)?;
    initial_menu.append(&open_item)?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Aurelix")
        .menu(&initial_menu);
    match Image::from_bytes(TRAY_ICON_PNG) {
        Ok(icon) => {
            builder = builder.icon(icon);
        }
        Err(err) => {
            aurelix_shared::diag_warn!("tray", "failed to decode tray icon: {err}");
            if let Some(icon) = app.default_window_icon().cloned() {
                builder = builder.icon(icon);
            }
        }
    }
    builder
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| {
            handle_menu_event(app.clone(), event.id().as_ref().to_owned());
        })
        .build(app)?;
    aurelix_shared::diag_info!("tray", "tray icon initialized");
    Ok(())
}

pub fn set_labels(app: &AppHandle, labels: BTreeMap<String, String>) {
    if let Some(store) = app.try_state::<TrayLabels>() {
        if let Ok(mut guard) = store.labels.lock() {
            *guard = labels;
        }
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(controller) = handle.try_state::<AppController>() {
            let runtime = controller.runtime.lock().await;
            refresh(&handle, &runtime);
        }
    });
}

pub fn speed(app: &AppHandle, value: &Value) {
    let Some(store) = app.try_state::<TrayLabels>() else {
        return;
    };
    if let Ok(mut last) = store.last_speed.lock() {
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let up = value["up"].as_u64().unwrap_or(0);
    let down = value["down"].as_u64().unwrap_or(0);
    let tpl = store.get("traySpeedFormat");
    let tooltip = if tpl.is_empty() {
        format!("↓ {}   ↑ {}", format_rate_int(down), format_rate_int(up))
    } else {
        tpl.replace("{down}", &format_rate_int(down))
            .replace("{up}", &format_rate_int(up))
    };
    let _ = tray.set_tooltip(Some(tooltip));
}

pub fn refresh(app: &AppHandle, runtime: &Runtime) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let Some(store) = app.try_state::<TrayLabels>() else {
        return;
    };
    if store.get("menuOpenWindow").is_empty() {
        return;
    }

    if !runtime.state.running {
        let app_name = store.get("appName");
        if !app_name.is_empty() {
            let _ = tray.set_tooltip(Some(app_name));
        }
    }

    match build_menu(app, runtime, &store) {
        Ok((menu, actions)) => match tray.set_menu(Some(menu)) {
            Ok(()) => {
                if let Ok(mut guard) = store.node_actions.lock() { *guard = actions; }
            }
            Err(error) => aurelix_shared::diag_error!("tray", "install tray menu failed: {error}"),
        },
        Err(error) => aurelix_shared::diag_error!("tray", "build tray menu failed: {error}"),
    }
}

pub fn refresh_node_checks(app: &AppHandle, runtime: &Runtime, group: &str) {
    let Some(store) = app.try_state::<TrayLabels>() else { return; };
    let Some(current) = runtime.proxy_groups.iter().find(|selection| selection.name == group) else { return; };
    let actions = store.node_actions.lock().map(|entries| entries.iter()
        .filter(|(_, action)| action.choice.group == group && Some(action.plan_id) == runtime.state.prefs.active_plan_id)
        .map(|(id, action)| (id.starts_with("tray_quick_"), action.clone())).collect::<Vec<_>>());
    let Ok(actions) = actions else { return; };
    if runtime.primary_proxy_group().is_some_and(|primary| primary.name == group)
        && current.now.as_ref().is_some_and(|node| !actions.iter().any(|(quick, action)| *quick && &action.choice.node == node))
    {
        refresh(app, runtime);
        return;
    }
    for (_, action) in actions {
        if let Err(error) = action.item.set_checked(current.now.as_ref() == Some(&action.choice.node)) {
            aurelix_shared::diag_error!("tray", "update node checkmark failed: {error}");
        }
    }
}

fn node_action_id(prefix: &str, plan_id: uuid::Uuid, group: &str, node: &str) -> String {
    format!("tray_{prefix}_{plan_id}_{}:{group}{node}", group.len())
}

fn build_menu(
    app: &AppHandle,
    runtime: &Runtime,
    store: &TrayLabels,
) -> tauri::Result<(Menu<tauri::Wry>, BTreeMap<String, NodeAction>)> {
    let menu = Menu::new(app)?;
    let mut node_map = BTreeMap::new();

    if !runtime.authenticated {
        let header = MenuItemBuilder::with_id("tray_status", store.get("menuSignInRequired"))
            .enabled(false)
            .build(app)?;
        let sign_in = MenuItemBuilder::with_id("tray_open", store.get("menuSignInAction")).build(app)?;
        let check_updates =
            MenuItemBuilder::with_id("tray_check_updates", store.get("menuCheckUpdates")).build(app)?;
        let sep = PredefinedMenuItem::separator(app)?;
        let quit = MenuItemBuilder::with_id("tray_quit", store.get("menuQuit")).build(app)?;
        menu.append_items(&[&header, &sign_in, &check_updates, &sep, &quit])?;
    } else {
        let state = &runtime.state;
        let status_label = if state.busy {
            if state.running {
                store.get("lifecycleStopping")
            } else {
                store.get("lifecycleStarting")
            }
        } else if state.running {
            store.get("lifecycleRunningFormat")
        } else {
            store.get("lifecycleStopped")
        };
        let status_header = MenuItemBuilder::with_id(
            "tray_status",
            format!("{} • {}", store.get("appName"), status_label),
        )
        .enabled(false)
        .build(app)?;
        menu.append(&status_header)?;

        if let Some(plan_name) = &state.active_plan_name {
            let plan_text = format!("{}: {plan_name}", store.get("menuPlanPrefix"));
            let plan_item = MenuItemBuilder::with_id("tray_plan", plan_text)
                .enabled(false)
                .build(app)?;
            menu.append(&plan_item)?;
        }

        let open_item =
            MenuItemBuilder::with_id("tray_open", store.get("menuOpenWindow")).build(app)?;
        menu.append(&open_item)?;

        menu.append(&PredefinedMenuItem::separator(app)?)?;

        let toggle_kernel_label = if state.running {
            store.get("menuStopKernel")
        } else {
            store.get("menuStartKernel")
        };
        let toggle_kernel =
            MenuItemBuilder::with_id("tray_toggle_kernel", toggle_kernel_label).build(app)?;
        menu.append(&toggle_kernel)?;

        let sys_proxy_checked = if state.running {
            state.system_proxy
        } else {
            state.prefs.preferred_system_proxy
        };
        let sys_proxy_label = if sys_proxy_checked {
            store.get("menuSystemProxyActive")
        } else {
            store.get("menuEnableSystemProxy")
        };
        let sys_proxy = CheckMenuItemBuilder::with_id("tray_system_proxy", sys_proxy_label)
            .checked(sys_proxy_checked)
            .build(app)?;
        menu.append(&sys_proxy)?;

        let tun_checked = if state.running {
            state.tun
        } else {
            state.prefs.preferred_tun
        };
        let tun_label = if !state.helper_installed {
            store.get("menuTunInstallHint")
        } else if tun_checked {
            store.get("menuTunActive")
        } else {
            store.get("menuEnableTun")
        };
        let tun_item = CheckMenuItemBuilder::with_id("tray_tun", tun_label)
            .checked(tun_checked)
            .enabled(state.helper_installed)
            .build(app)?;
        menu.append(&tun_item)?;

        menu.append(&PredefinedMenuItem::separator(app)?)?;

        let current_mode_label = match state.prefs.mode {
            ProxyMode::Global => store.get("proxyModeGlobal"),
            ProxyMode::Direct => store.get("proxyModeDirect"),
            _ => store.get("proxyModeRule"),
        };
        let mode_menu = SubmenuBuilder::with_id(
            app,
            "tray_mode_menu",
            format_template(&store.get("menuRoutingModeFormat"), &current_mode_label),
        )
        .item(
            &CheckMenuItemBuilder::with_id("tray_mode_rule", store.get("proxyModeRule"))
                .checked(state.prefs.mode == ProxyMode::Rule)
                .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id("tray_mode_global", store.get("proxyModeGlobal"))
                .checked(state.prefs.mode == ProxyMode::Global)
                .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id("tray_mode_direct", store.get("proxyModeDirect"))
                .checked(state.prefs.mode == ProxyMode::Direct)
                .build(app)?,
        )
        .build()?;
        menu.append(&mode_menu)?;

        if let Some(plan_id) = state.prefs.active_plan_id {
            let mut fav_builder =
                SubmenuBuilder::with_id(app, "tray_favorites", store.get("menuFavoriteNodes"));
            for fav in &state.prefs.favorites {
                let Some(group) = runtime.proxy_groups.iter().find(|group| group.name == fav.group && group.members.contains(&fav.node)) else { continue; };
                let id = node_action_id("fav", plan_id, &fav.group, &fav.node);
                let label = format!("{} ({})", ProxyRegionFlag::display_name(&fav.node), fav.group);
                let item = CheckMenuItemBuilder::with_id(id.clone(), label)
                    .checked(group.now.as_ref() == Some(&fav.node))
                    .build(app)?;
                fav_builder = fav_builder.item(&item);
                node_map.insert(id, NodeAction { plan_id, choice: fav.clone(), item });
            }
            if !node_map.is_empty() { menu.append(&fav_builder.build()?)?; }

            if let Some(group) = runtime.primary_proxy_group().filter(|group| !group.members.is_empty()) {
                let mut quick_builder = SubmenuBuilder::with_id(
                    app, "tray_quick_nodes", format_template(&store.get("menuQuickNodeFormat"), &group.name),
                );
                let mut nodes = group.members.iter().take(MAX_QUICK_NODES).collect::<Vec<_>>();
                if let Some(current) = group.now.as_ref().filter(|node| !nodes.contains(node)) {
                    nodes.push(current);
                }
                for node in nodes {
                    let id = node_action_id("quick", plan_id, &group.name, node);
                    let item = CheckMenuItemBuilder::with_id(id.clone(), ProxyRegionFlag::display_name(node))
                        .checked(group.now.as_ref() == Some(node)).build(app)?;
                    quick_builder = quick_builder.item(&item);
                    let choice = Favorite { group: group.name.clone(), node: node.clone() };
                    node_map.insert(id, NodeAction { plan_id, choice, item });
                }
                menu.append(&quick_builder.build()?)?;
            }
        }

        let sync_item =
            MenuItemBuilder::with_id("tray_sync", store.get("menuSyncSubscription")).build(app)?;
        menu.append(&sync_item)?;
        let check_updates =
            MenuItemBuilder::with_id("tray_check_updates", store.get("menuCheckUpdates")).build(app)?;
        menu.append(&check_updates)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;

        let quit = MenuItemBuilder::with_id("tray_quit", store.get("menuQuit")).build(app)?;
        menu.append(&quit)?;
    }

    Ok((menu, node_map))
}

fn handle_menu_event(app: AppHandle, id: String) {
    match id.as_str() {
        "tray_open" => show_main_window(&app),
        "tray_quit" => {
            exit_cleanup::run(&app);
            app.exit(0);
        }
        "tray_toggle_kernel" => {
            tauri::async_runtime::spawn(async move {
                let controller = app.state::<AppController>();
                if controller.available().is_err() {
                    return;
                }
                let mut runtime = controller.runtime.lock().await;
                let res = if runtime.state.running {
                    runtime.stop(&app).await
                } else if let Some(plan_id) = runtime.state.prefs.active_plan_id {
                    runtime.connect(&app, plan_id, None, None).await
                } else {
                    Err(aurelix_shared::AppNotice::NoActivePlan)
                };
                if let Err(err) = res {
                    aurelix_shared::diag_error!("tray", "toggle kernel failed: {err:?}");
                    let _ = app.emit("notice", err);
                }
            });
        }
        "tray_system_proxy" => {
            tauri::async_runtime::spawn(async move {
                let controller = app.state::<AppController>();
                let mut runtime = controller.runtime.lock().await;
                let next = !(if runtime.state.running {
                    runtime.state.system_proxy
                } else {
                    runtime.state.prefs.preferred_system_proxy
                });
                let changes = Changes {
                    system_proxy: Some(next),
                    ..Changes::default()
                };
                if let Err(err) = runtime.preferences(&app, changes).await {
                    aurelix_shared::diag_error!("tray", "toggle system proxy failed: {err:?}");
                    let _ = app.emit("notice", err);
                }
            });
        }
        "tray_tun" => {
            tauri::async_runtime::spawn(async move {
                let controller = app.state::<AppController>();
                let mut runtime = controller.runtime.lock().await;
                let next = !(if runtime.state.running {
                    runtime.state.tun
                } else {
                    runtime.state.prefs.preferred_tun
                });
                let changes = Changes {
                    tun: Some(next),
                    ..Changes::default()
                };
                if let Err(err) = runtime.preferences(&app, changes).await {
                    aurelix_shared::diag_error!("tray", "toggle tun failed: {err:?}");
                    let _ = app.emit("notice", err);
                }
            });
        }
        "tray_mode_rule" | "tray_mode_global" | "tray_mode_direct" => {
            let mode = match id.as_str() {
                "tray_mode_global" => ProxyMode::Global,
                "tray_mode_direct" => ProxyMode::Direct,
                _ => ProxyMode::Rule,
            };
            tauri::async_runtime::spawn(async move {
                let controller = app.state::<AppController>();
                if controller.available().is_err() { return; }
                let mut runtime = controller.runtime.lock().await;
                let changes = Changes {
                    mode: Some(mode),
                    ..Changes::default()
                };
                if let Err(err) = runtime.preferences(&app, changes).await {
                    aurelix_shared::diag_error!("tray", "switch mode failed: {err:?}");
                    refresh(&app, &runtime);
                    if let Err(error) = app.emit("notice", err) {
                        aurelix_shared::diag_error!("tray", "emit mode switch error failed: {error}");
                    }
                }
            });
        }
        "tray_sync" => {
            tauri::async_runtime::spawn(async move {
                let controller = app.state::<AppController>();
                let mut runtime = controller.runtime.lock().await;
                if let Some(plan_id) = runtime.state.prefs.active_plan_id {
                    if let Err(err) = runtime.sync(&app, plan_id).await {
                        aurelix_shared::diag_error!("tray", "sync plan {plan_id} failed: {err:?}");
                        let _ = app.emit("notice", err);
                    }
                }
            });
        }
        "tray_check_updates" => {
            show_main_window(&app);
            tauri::async_runtime::spawn(async move {
                use tauri_plugin_updater::UpdaterExt;
                match app.updater() {
                    Ok(updater) => match updater.check().await {
                        Ok(None) => {
                            let _ = app.emit("notice", serde_json::json!({"kind": "upToDate"}));
                        }
                        Err(err) => {
                            aurelix_shared::diag_error!("tray", "update check failed: {err}");
                            let _ = app.emit(
                                "notice",
                                aurelix_shared::AppNotice::NetworkError {
                                    detail: String::new(),
                                },
                            );
                        }
                        Ok(Some(u)) => {
                            aurelix_shared::diag_info!("tray", "update available version={}", u.version);
                            let _ = app.emit(
                                "update-available",
                                crate::commands::UpdateInfo {
                                    available: true,
                                    version: Some(u.version),
                                    notes: u.body,
                                },
                            );
                        }
                    },
                    Err(err) => {
                        aurelix_shared::diag_error!("tray", "updater init failed: {err}");
                    }
                }
            });
        }
        _ => {
            let target = app
                .try_state::<TrayLabels>()
                .and_then(|s| s.node_actions.lock().ok().and_then(|m| m.get(&id).cloned()));
            if let Some(action) = target {
                tauri::async_runtime::spawn(async move {
                    let controller = app.state::<AppController>();
                    if controller.available().is_err() { return; }
                    let mut runtime = controller.runtime.lock().await;
                    let Favorite { group, node } = action.choice;
                    if let Err(err) = runtime.select(&app, action.plan_id, group.clone(), node).await {
                        aurelix_shared::diag_error!("tray", "select tray node failed: {err:?}");
                        refresh_node_checks(&app, &runtime, &group);
                        if let Err(error) = app.emit("notice", err) {
                            aurelix_shared::diag_error!("tray", "emit node switch error failed: {error}");
                        }
                    }
                });
            }
        }
    }
}
