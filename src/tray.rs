use crate::icon;
use crate::ratbag::{DeviceInfo, ProfileInfo, RatbagState, ResolutionInfo};
use ksni::menu::{RadioGroup, RadioItem, StandardItem};
use ksni::{Category, Icon, MenuItem, ToolTip, Tray};
use tokio::sync::mpsc;

#[derive(Debug)]
pub enum TrayCommand {
    ActivateProfile {
        device_path: String,
        profile_path: String,
    },
    ActivateResolution {
        device_path: String,
        resolution_path: String,
    },
    CycleProfile {
        delta: i32,
    },
    Refresh,
    OpenPiper,
    Quit,
}

#[derive(Debug)]
pub struct RatbagTray {
    pub state: RatbagState,
    cmd_tx: mpsc::UnboundedSender<TrayCommand>,
}

impl RatbagTray {
    pub fn new(cmd_tx: mpsc::UnboundedSender<TrayCommand>) -> Self {
        Self {
            state: RatbagState::default(),
            cmd_tx,
        }
    }

    fn primary_device(&self) -> Option<&DeviceInfo> {
        match &self.state {
            RatbagState::Connected(devices) => devices.first(),
            RatbagState::Unavailable(_) => None,
        }
    }

    fn active_profile_index(&self) -> Option<u32> {
        self.primary_device()
            .and_then(|d| d.active_profile())
            .map(|p| p.index)
    }

    fn format_profile_label(profile: &ProfileInfo) -> String {
        let display = profile.display_name();
        let default_name = format!("Profile {}", profile.index + 1);
        let base = if display.eq_ignore_ascii_case(&default_name) {
            display
        } else {
            format!("{}. {}", profile.index + 1, display)
        };

        if profile.disabled {
            format!("{base} (disabled)")
        } else {
            base
        }
    }

    fn format_resolution_label(res: &ResolutionInfo) -> String {
        let base = res.format_dpi();
        if res.is_disabled {
            format!("{base} (disabled)")
        } else if res.is_default {
            format!("{base} (default)")
        } else {
            base
        }
    }
}

impl Tray for RatbagTray {
    fn id(&self) -> String {
        env!("CARGO_PKG_NAME").to_string()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn title(&self) -> String {
        match &self.state {
            RatbagState::Unavailable(_) => "Ratbag (disconnected)".to_string(),
            RatbagState::Connected(devices) => match devices.first() {
                Some(dev) => match dev.active_profile() {
                    Some(prof) => format!("{} — {}", dev.name, prof.display_name()),
                    None => dev.name.clone(),
                },
                None => "Ratbag (no devices)".to_string(),
            },
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![icon::render_profile_icon(self.active_profile_index())]
    }

    fn tool_tip(&self) -> ToolTip {
        match &self.state {
            RatbagState::Unavailable(msg) => ToolTip {
                title: "Ratbag Profile Switcher".to_string(),
                description: msg.clone(),
                ..Default::default()
            },
            RatbagState::Connected(devices) if devices.is_empty() => ToolTip {
                title: "Ratbag Profile Switcher".to_string(),
                description: "No ratbag-compatible devices detected".to_string(),
                ..Default::default()
            },
            RatbagState::Connected(devices) => {
                let primary = &devices[0];
                let title = primary.name.clone();
                let mut lines = Vec::new();

                if let Some(active) = primary.active_profile() {
                    lines.push(format!("Profile: {}", active.display_name()));
                    if let Some(res) = active.active_resolution() {
                        lines.push(format!("DPI: {}", res.format_dpi()));
                    }
                } else {
                    lines.push("No active profile".to_string());
                }

                if let Some(battery) = &primary.battery {
                    lines.push(format!("Battery: {}", battery.format_summary()));
                }

                for extra in devices.iter().skip(1) {
                    let mut parts = Vec::new();
                    if let Some(prof) = extra.active_profile() {
                        parts.push(prof.display_name());
                        if let Some(res) = prof.active_resolution() {
                            parts.push(res.format_dpi());
                        }
                    }
                    if let Some(battery) = &extra.battery {
                        parts.push(format!("Battery {}", battery.format_summary()));
                    }
                    let summary = if parts.is_empty() {
                        "No active profile".to_string()
                    } else {
                        parts.join(" · ")
                    };
                    lines.push(format!("{}: {summary}", extra.name));
                }

                ToolTip {
                    title,
                    description: lines.join("\n"),
                    ..Default::default()
                }
            }
        }
    }

    fn scroll(&mut self, delta: i32, _dir: ksni::Orientation) {
        if delta != 0 {
            let _ = self.cmd_tx.send(TrayCommand::CycleProfile { delta });
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();

        match &self.state {
            RatbagState::Unavailable(msg) => {
                items.push(
                    StandardItem {
                        label: msg.clone(),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            RatbagState::Connected(devices) if devices.is_empty() => {
                items.push(
                    StandardItem {
                        label: "No ratbag devices found".to_string(),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            RatbagState::Connected(devices) => {
                for (dev_idx, device) in devices.iter().enumerate() {
                    if dev_idx > 0 {
                        items.push(MenuItem::Separator);
                    }

                    items.push(
                        StandardItem {
                            label: device.name.clone(),
                            enabled: false,
                            ..Default::default()
                        }
                        .into(),
                    );

                    if let Some(battery) = &device.battery {
                        items.push(
                            StandardItem {
                                label: format!("Battery: {}", battery.format_summary()),
                                enabled: false,
                                ..Default::default()
                            }
                            .into(),
                        );
                    }

                    if device.profiles.is_empty() {
                        items.push(
                            StandardItem {
                                label: "No profiles".to_string(),
                                enabled: false,
                                ..Default::default()
                            }
                            .into(),
                        );
                        continue;
                    }

                    let selected = device
                        .profiles
                        .iter()
                        .position(|p| p.is_active)
                        .unwrap_or(0);
                    let device_path = device.path.clone();
                    let profile_paths: Vec<String> =
                        device.profiles.iter().map(|p| p.path.clone()).collect();
                    let options: Vec<RadioItem> = device
                        .profiles
                        .iter()
                        .map(|p| RadioItem {
                            label: Self::format_profile_label(p),
                            enabled: !p.disabled,
                            ..Default::default()
                        })
                        .collect();

                    items.push(
                        RadioGroup {
                            selected,
                            select: Box::new(move |this: &mut Self, idx: usize| {
                                if let Some(profile_path) = profile_paths.get(idx) {
                                    let _ = this.cmd_tx.send(TrayCommand::ActivateProfile {
                                        device_path: device_path.clone(),
                                        profile_path: profile_path.clone(),
                                    });
                                }
                            }),
                            options,
                        }
                        .into(),
                    );

                    if let Some(active_profile) = device.active_profile() {
                        if !active_profile.resolutions.is_empty() {
                            items.push(MenuItem::Separator);

                            let dpi_header = match active_profile.active_resolution() {
                                Some(res) => format!("DPI ({})", res.format_dpi()),
                                None => "DPI".to_string(),
                            };
                            items.push(
                                StandardItem {
                                    label: dpi_header,
                                    enabled: false,
                                    ..Default::default()
                                }
                                .into(),
                            );

                            let selected_res = active_profile
                                .resolutions
                                .iter()
                                .position(|r| r.is_active)
                                .unwrap_or(0);
                            let res_device_path = device.path.clone();
                            let res_paths: Vec<String> = active_profile
                                .resolutions
                                .iter()
                                .map(|r| r.path.clone())
                                .collect();
                            let res_options: Vec<RadioItem> = active_profile
                                .resolutions
                                .iter()
                                .map(|r| RadioItem {
                                    label: Self::format_resolution_label(r),
                                    enabled: !r.is_disabled,
                                    ..Default::default()
                                })
                                .collect();

                            items.push(
                                RadioGroup {
                                    selected: selected_res,
                                    select: Box::new(move |this: &mut Self, idx: usize| {
                                        if let Some(resolution_path) = res_paths.get(idx) {
                                            let _ = this.cmd_tx.send(
                                                TrayCommand::ActivateResolution {
                                                    device_path: res_device_path.clone(),
                                                    resolution_path: resolution_path.clone(),
                                                },
                                            );
                                        }
                                    }),
                                    options: res_options,
                                }
                                .into(),
                            );
                        }
                    }
                }
            }
        }

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: "Open Piper…".to_string(),
                icon_name: "org.freedesktop.Piper".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::OpenPiper);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: "Refresh".to_string(),
                icon_name: "view-refresh".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::Refresh);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: "Quit".to_string(),
                icon_name: "application-exit".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}
