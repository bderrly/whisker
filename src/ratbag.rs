use anyhow::{Context, Result};
use futures_util::StreamExt;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use zbus::fdo::DBusProxy;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, MatchRule, MessageStream, proxy};

pub const RATBAG_SERVICE: &str = "org.freedesktop.ratbag1";
pub const RATBAG_PATH: &str = "/org/freedesktop/ratbag1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    pub path: String,
    pub index: u32,
    pub name: String,
    pub disabled: bool,
    pub is_active: bool,
}

impl ProfileInfo {
    pub fn display_name(&self) -> String {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            format!("Profile {}", self.index + 1)
        } else {
            trimmed.to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Unknown,
    Discharging,
    Charging,
    Full,
}

impl From<u32> for BatteryStatus {
    fn from(value: u32) -> Self {
        match value {
            1 => Self::Discharging,
            2 => Self::Charging,
            3 => Self::Full,
            _ => Self::Unknown,
        }
    }
}

impl BatteryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Discharging => "discharging",
            Self::Charging => "charging",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryInfo {
    pub level: i32,
    pub status: BatteryStatus,
    pub voltage: u32,
}

impl BatteryInfo {
    pub fn display_short(&self) -> String {
        let level = if self.level >= 0 {
            format!("{}%", self.level)
        } else {
            "?%".to_string()
        };
        match self.status {
            BatteryStatus::Charging => format!("{level} charging"),
            BatteryStatus::Full => format!("{level} full"),
            _ => level,
        }
    }

    pub fn display_detail(&self) -> String {
        let level = if self.level >= 0 {
            format!("{}%", self.level)
        } else {
            "unknown".to_string()
        };
        let mut details = vec![self.status.as_str().to_string()];
        if self.voltage > 0 {
            details.push(format!("{:.2} V", self.voltage as f64 / 1000.0));
        }
        format!("{level} ({})", details.join(", "))
    }

    pub fn icon_name(&self) -> &'static str {
        let charging = matches!(self.status, BatteryStatus::Charging);
        match (self.level, charging) {
            (l, true) if l >= 90 => "battery-full-charging",
            (l, true) if l >= 50 => "battery-good-charging",
            (l, true) if l >= 20 => "battery-low-charging",
            (l, true) if l >= 0 => "battery-caution-charging",
            (l, false) if l >= 90 => "battery-full",
            (l, false) if l >= 50 => "battery-good",
            (l, false) if l >= 20 => "battery-low",
            (l, false) if l >= 0 => "battery-caution",
            _ => "battery-missing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub path: String,
    pub name: String,
    pub model: String,
    pub device_type: u32,
    pub profiles: Vec<ProfileInfo>,
    pub battery: Option<BatteryInfo>,
}

impl DeviceInfo {
    pub fn active_profile(&self) -> Option<&ProfileInfo> {
        self.profiles.iter().find(|p| p.is_active)
    }

    pub fn enabled_profiles(&self) -> Vec<&ProfileInfo> {
        self.profiles.iter().filter(|p| !p.disabled).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RatbagState {
    Unavailable(String),
    Connected(Vec<DeviceInfo>),
}

impl Default for RatbagState {
    fn default() -> Self {
        Self::Unavailable("Connecting to ratbagd…".to_string())
    }
}

#[proxy(
    interface = "org.freedesktop.ratbag1.Manager",
    default_service = "org.freedesktop.ratbag1",
    default_path = "/org/freedesktop/ratbag1"
)]
trait Manager {
    #[zbus(property)]
    fn devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

#[proxy(
    interface = "org.freedesktop.ratbag1.Device",
    default_service = "org.freedesktop.ratbag1"
)]
trait Device {
    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn model(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn device_type(&self) -> zbus::Result<u32>;

    #[zbus(property)]
    fn profiles(&self) -> zbus::Result<Vec<OwnedObjectPath>>;

    fn commit(&self) -> zbus::Result<u32>;

    fn get_battery(&self) -> zbus::Result<(i32, u32, u32)>;
}

#[proxy(
    interface = "org.freedesktop.ratbag1.Profile",
    default_service = "org.freedesktop.ratbag1"
)]
trait Profile {
    #[zbus(property)]
    fn index(&self) -> zbus::Result<u32>;

    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn disabled(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn is_active(&self) -> zbus::Result<bool>;

    fn set_active(&self) -> zbus::Result<u32>;
}

pub async fn fetch_state(conn: &Connection) -> RatbagState {
    match fetch_devices(conn).await {
        Ok(devices) => RatbagState::Connected(devices),
        Err(err) => {
            debug!("Failed to query ratbagd: {err:#}");
            RatbagState::Unavailable(format!("ratbagd unavailable: {err}"))
        }
    }
}

async fn fetch_devices(conn: &Connection) -> Result<Vec<DeviceInfo>> {
    let manager = ManagerProxy::new(conn)
        .await
        .context("create Manager proxy")?;
    let device_paths = manager.devices().await.context("read Manager.Devices")?;

    let mut devices = Vec::with_capacity(device_paths.len());
    for dev_path in device_paths {
        match fetch_device(conn, dev_path.clone()).await {
            Ok(dev) => devices.push(dev),
            Err(err) => warn!("Skipping device {}: {err:#}", dev_path.as_str()),
        }
    }

    // Prefer mouse devices (DeviceType == 2) first, then stable by name.
    devices.sort_by(|a, b| {
        let a_mouse = a.device_type == 2;
        let b_mouse = b.device_type == 2;
        b_mouse.cmp(&a_mouse).then_with(|| a.name.cmp(&b.name))
    });

    Ok(devices)
}

async fn fetch_device(conn: &Connection, dev_path: OwnedObjectPath) -> Result<DeviceInfo> {
    let device = DeviceProxy::builder(conn)
        .path(dev_path.clone())?
        .build()
        .await?;

    let name = device.name().await.unwrap_or_else(|_| "Unknown Device".into());
    let model = device.model().await.unwrap_or_default();
    let device_type = device.device_type().await.unwrap_or(0);
    let profile_paths = device.profiles().await.context("read Device.Profiles")?;

    let mut profiles = Vec::with_capacity(profile_paths.len());
    for prof_path in profile_paths {
        let profile = ProfileProxy::builder(conn)
            .path(prof_path.clone())?
            .build()
            .await?;

        let index = profile.index().await.unwrap_or(profiles.len() as u32);
        let prof_name = profile.name().await.unwrap_or_default();
        let disabled = profile.disabled().await.unwrap_or(false);
        let is_active = profile.is_active().await.unwrap_or(false);

        profiles.push(ProfileInfo {
            path: prof_path.as_str().to_string(),
            index,
            name: prof_name,
            disabled,
            is_active,
        });
    }

    profiles.sort_by_key(|p| p.index);

    let battery = match device.get_battery().await {
        Ok((level, status, voltage)) => Some(BatteryInfo {
            level,
            status: BatteryStatus::from(status),
            voltage,
        }),
        Err(err) => {
            debug!("Battery query unavailable for {name}: {err}");
            None
        }
    };

    Ok(DeviceInfo {
        path: dev_path.as_str().to_string(),
        name,
        model,
        device_type,
        profiles,
        battery,
    })
}

pub async fn activate_profile(
    conn: &Connection,
    device_path: &str,
    profile_path: &str,
) -> Result<()> {
    let profile = ProfileProxy::builder(conn)
        .path(profile_path)?
        .build()
        .await
        .context("build Profile proxy")?;

    let ret = profile.set_active().await.context("call Profile.SetActive")?;
    if ret != 0 {
        anyhow::bail!("Profile.SetActive returned error code {ret}");
    }

    let device = DeviceProxy::builder(conn)
        .path(device_path)?
        .build()
        .await
        .context("build Device proxy")?;

    let commit_ret = device.commit().await.context("call Device.Commit")?;
    if commit_ret != 0 {
        anyhow::bail!("Device.Commit returned error code {commit_ret}");
    }

    info!("Activated profile {profile_path} on {device_path}");
    Ok(())
}

/// Watches ratbagd D-Bus signals (PropertiesChanged, Device.Resync, NameOwnerChanged)
/// and sends a notification on `refresh_tx` whenever state should be re-read.
pub async fn watch_dbus_signals(conn: Connection, refresh_tx: mpsc::UnboundedSender<()>) {
    let dbus = match DBusProxy::new(&conn).await {
        Ok(p) => p,
        Err(err) => {
            warn!("Could not create DBusProxy for signal watching: {err:#}");
            return;
        }
    };

    let rules = [
        MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus.Properties")
            .and_then(|b| b.member("PropertiesChanged"))
            .and_then(|b| b.path_namespace(RATBAG_PATH))
            .map(|b| b.build()),
        MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.ratbag1.Device")
            .and_then(|b| b.member("Resync"))
            .map(|b| b.build()),
        MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus")
            .and_then(|b| b.member("NameOwnerChanged"))
            .and_then(|b| b.arg(0, RATBAG_SERVICE))
            .map(|b| b.build()),
    ];

    for rule in rules.into_iter().flatten() {
        if let Err(err) = dbus.add_match_rule(rule).await {
            warn!("Failed to register D-Bus match rule: {err:#}");
        }
    }

    let mut stream = MessageStream::from(&conn);
    while let Some(msg_res) = stream.next().await {
        let Ok(msg) = msg_res else {
            continue;
        };
        let header = msg.header();
        let iface = header.interface().map(|i| i.as_str()).unwrap_or("");
        let member = header.member().map(|m| m.as_str()).unwrap_or("");
        let path = header.path().map(|p| p.as_str()).unwrap_or("");

        let relevant = (iface == "org.freedesktop.DBus.Properties"
            && member == "PropertiesChanged"
            && path.starts_with(RATBAG_PATH))
            || (iface == "org.freedesktop.ratbag1.Device" && member == "Resync")
            || (iface == "org.freedesktop.DBus" && member == "NameOwnerChanged");

        if relevant {
            debug!("Received ratbagd D-Bus signal: {iface}.{member} ({path})");
            // Debounce bursts of signals (e.g. old profile IsActive=false + new IsActive=true).
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = refresh_tx.send(());
        }
    }
}
