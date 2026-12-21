use anyhow::{Context, Result};
use futures_util::StreamExt;
use std::fmt;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use zbus::fdo::DBusProxy;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, proxy};

pub const RATBAG_SERVICE: &str = "org.freedesktop.ratbag1";
pub const RATBAG_PATH: &str = "/org/freedesktop/ratbag1";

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

impl fmt::Display for BatteryStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => write!(f, "Unknown"),
            Self::Discharging => write!(f, "Discharging"),
            Self::Charging => write!(f, "Charging"),
            Self::Full => write!(f, "Full"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryInfo {
    /// Charge percentage 0..=100, or negative if unknown.
    pub level: i32,
    pub status: BatteryStatus,
    /// Voltage in millivolts, or 0 if unavailable.
    pub voltage_mv: u32,
}

impl BatteryInfo {
    pub fn format_summary(&self) -> String {
        let level_part = if (0..=100).contains(&self.level) {
            Some(format!("{}%", self.level))
        } else if self.voltage_mv > 0 {
            Some(format!("{:.2}V", self.voltage_mv as f32 / 1000.0))
        } else {
            None
        };

        match (level_part, self.status) {
            (Some(lvl), BatteryStatus::Unknown) => lvl,
            (Some(lvl), status) => format!("{lvl} ({status})"),
            (None, status) => status.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolutionInfo {
    pub path: String,
    pub index: u32,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub is_active: bool,
    pub is_default: bool,
    pub is_disabled: bool,
}

impl ResolutionInfo {
    pub fn format_dpi(&self) -> String {
        if self.dpi_x == self.dpi_y {
            format!("{} DPI", self.dpi_x)
        } else {
            format!("{}×{} DPI", self.dpi_x, self.dpi_y)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    pub path: String,
    pub index: u32,
    pub name: String,
    pub disabled: bool,
    pub is_active: bool,
    pub resolutions: Vec<ResolutionInfo>,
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

    pub fn active_resolution(&self) -> Option<&ResolutionInfo> {
        self.resolutions.iter().find(|r| r.is_active)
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

    #[zbus(property)]
    fn resolutions(&self) -> zbus::Result<Vec<OwnedObjectPath>>;

    fn set_active(&self) -> zbus::Result<u32>;
}

#[proxy(
    interface = "org.freedesktop.ratbag1.Resolution",
    default_service = "org.freedesktop.ratbag1"
)]
trait Resolution {
    #[zbus(property)]
    fn index(&self) -> zbus::Result<u32>;

    #[zbus(property)]
    fn is_active(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn is_default(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn is_disabled(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn resolution(&self) -> zbus::Result<OwnedValue>;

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

    let battery = match device.get_battery().await {
        Ok((level, status, voltage_mv)) => Some(BatteryInfo {
            level,
            status: BatteryStatus::from(status),
            voltage_mv,
        }),
        Err(err) => {
            debug!("Battery unavailable for {}: {err}", dev_path.as_str());
            None
        }
    };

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
        let res_paths = profile.resolutions().await.unwrap_or_default();

        let mut resolutions = Vec::with_capacity(res_paths.len());
        for res_path in res_paths {
            if let Ok(res) = fetch_resolution(conn, res_path, resolutions.len() as u32).await {
                resolutions.push(res);
            }
        }
        resolutions.sort_by_key(|r| r.index);

        profiles.push(ProfileInfo {
            path: prof_path.as_str().to_string(),
            index,
            name: prof_name,
            disabled,
            is_active,
            resolutions,
        });
    }

    profiles.sort_by_key(|p| p.index);

    Ok(DeviceInfo {
        path: dev_path.as_str().to_string(),
        name,
        model,
        device_type,
        profiles,
        battery,
    })
}

async fn fetch_resolution(
    conn: &Connection,
    res_path: OwnedObjectPath,
    fallback_index: u32,
) -> Result<ResolutionInfo> {
    let proxy = ResolutionProxy::builder(conn)
        .path(res_path.clone())?
        .build()
        .await?;

    let index = proxy.index().await.unwrap_or(fallback_index);
    let is_active = proxy.is_active().await.unwrap_or(false);
    let is_default = proxy.is_default().await.unwrap_or(false);
    let is_disabled = proxy.is_disabled().await.unwrap_or(false);
    let (dpi_x, dpi_y) = match proxy.resolution().await {
        Ok(v) => match parse_resolution_value(&v) {
            Some(pair) => pair,
            None => {
                warn!("Unexpected Resolution variant for {}: {v:?}", res_path.as_str());
                (0, 0)
            }
        },
        Err(err) => {
            debug!("Failed to read Resolution for {}: {err}", res_path.as_str());
            (0, 0)
        }
    };

    Ok(ResolutionInfo {
        path: res_path.as_str().to_string(),
        index,
        dpi_x,
        dpi_y,
        is_active,
        is_default,
        is_disabled,
    })
}

/// Parses `org.freedesktop.ratbag1.Resolution.Resolution`, which is a D-Bus
/// variant holding either `u32` (coupled X/Y) or `(u32, u32)` (separate X/Y).
/// Because `Properties.Get` wraps property values in an outer variant, the
/// decoded `OwnedValue` can contain a nested `Value::Value(...)`.
fn parse_resolution_value(val: &Value<'_>) -> Option<(u32, u32)> {
    match val {
        Value::Value(inner) => parse_resolution_value(inner),
        Value::U32(dpi) => Some((*dpi, *dpi)),
        Value::U16(dpi) => Some((*dpi as u32, *dpi as u32)),
        Value::I32(dpi) if *dpi >= 0 => Some((*dpi as u32, *dpi as u32)),
        Value::Structure(s) => {
            let fields = s.fields();
            if fields.len() == 2 {
                let (x, _) = parse_resolution_value(&fields[0])?;
                let (y, _) = parse_resolution_value(&fields[1])?;
                Some((x, y))
            } else {
                None
            }
        }
        _ => None,
    }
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

    commit_device(conn, device_path).await?;
    info!("Activated profile {profile_path} on {device_path}");
    Ok(())
}

pub async fn activate_resolution(
    conn: &Connection,
    device_path: &str,
    resolution_path: &str,
) -> Result<()> {
    let resolution = ResolutionProxy::builder(conn)
        .path(resolution_path)?
        .build()
        .await
        .context("build Resolution proxy")?;

    let ret = resolution
        .set_active()
        .await
        .context("call Resolution.SetActive")?;
    if ret != 0 {
        anyhow::bail!("Resolution.SetActive returned error code {ret}");
    }

    commit_device(conn, device_path).await?;
    info!("Activated resolution {resolution_path} on {device_path}");
    Ok(())
}

async fn commit_device(conn: &Connection, device_path: &str) -> Result<()> {
    let device = DeviceProxy::builder(conn)
        .path(device_path)?
        .build()
        .await
        .context("build Device proxy")?;

    let commit_ret = device.commit().await.context("call Device.Commit")?;
    if commit_ret != 0 {
        anyhow::bail!("Device.Commit returned error code {commit_ret}");
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_battery_summaries() {
        let b1 = BatteryInfo {
            level: 85,
            status: BatteryStatus::Discharging,
            voltage_mv: 4050,
        };
        assert_eq!(b1.format_summary(), "85% (Discharging)");

        let b2 = BatteryInfo {
            level: 100,
            status: BatteryStatus::Full,
            voltage_mv: 0,
        };
        assert_eq!(b2.format_summary(), "100% (Full)");

        let b3 = BatteryInfo {
            level: -1,
            status: BatteryStatus::Charging,
            voltage_mv: 4120,
        };
        assert_eq!(b3.format_summary(), "4.12V (Charging)");
    }

    #[test]
    fn formats_dpi_single_and_xy() {
        let r1 = ResolutionInfo {
            path: "/r0".into(),
            index: 0,
            dpi_x: 1600,
            dpi_y: 1600,
            is_active: true,
            is_default: true,
            is_disabled: false,
        };
        assert_eq!(r1.format_dpi(), "1600 DPI");

        let r2 = ResolutionInfo {
            path: "/r1".into(),
            index: 1,
            dpi_x: 1600,
            dpi_y: 1200,
            is_active: false,
            is_default: false,
            is_disabled: false,
        };
        assert_eq!(r2.format_dpi(), "1600×1200 DPI");
    }

    #[test]
    fn parses_flat_and_nested_resolution_variants() {
        let flat_u32 = Value::U32(800);
        assert_eq!(parse_resolution_value(&flat_u32), Some((800, 800)));

        let nested_u32 = Value::Value(Box::new(Value::U32(1600)));
        assert_eq!(parse_resolution_value(&nested_u32), Some((1600, 1600)));

        let flat_xy = Value::from((1600u32, 1200u32));
        assert_eq!(parse_resolution_value(&flat_xy), Some((1600, 1200)));

        let nested_xy = Value::Value(Box::new(Value::from((3200u32, 2400u32))));
        assert_eq!(parse_resolution_value(&nested_xy), Some((3200, 2400)));
    }
}
