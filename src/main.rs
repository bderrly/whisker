mod icon;
mod ratbag;
mod tray;

use anyhow::{Context, Result};
use ksni::TrayMethods;
use ratbag::{
    RatbagState, activate_profile, activate_resolution, fetch_state, watch_dbus_signals,
};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use tray::{RatbagTray, TrayCommand};
use zbus::Connection;

const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("ratbag_systray=info")),
        )
        .init();

    let system_conn = Connection::system()
        .await
        .context("connect to system D-Bus")?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<TrayCommand>();
    let (refresh_tx, mut refresh_rx) = mpsc::unbounded_channel::<()>();

    let initial_state = fetch_state(&system_conn).await;
    let mut tray = RatbagTray::new(cmd_tx);
    tray.state = initial_state.clone();

    let handle = tray
        .spawn()
        .await
        .context("spawn StatusNotifierItem tray service")?;

    info!("ratbag-systray started");

    // Background watcher for ratbagd D-Bus signals.
    let watcher_conn = system_conn.clone();
    tokio::spawn(async move {
        watch_dbus_signals(watcher_conn, refresh_tx).await;
    });

    let mut current_state = initial_state;
    let mut poll_interval = tokio::time::interval(BATTERY_POLL_INTERVAL);
    poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    poll_interval.tick().await; // consume immediate first tick

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("Received SIGINT, shutting down");
                break;
            }
            _ = poll_interval.tick() => {
                refresh_tray(&system_conn, &handle, &mut current_state).await;
            }
            Some(()) = refresh_rx.recv() => {
                // Drain any queued duplicate refresh notifications.
                while refresh_rx.try_recv().is_ok() {}
                refresh_tray(&system_conn, &handle, &mut current_state).await;
            }
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    TrayCommand::ActivateProfile { device_path, profile_path } => {
                        if let Err(err) = activate_profile(&system_conn, &device_path, &profile_path).await {
                            error!("Failed to activate profile: {err:#}");
                        }
                        refresh_tray(&system_conn, &handle, &mut current_state).await;
                    }
                    TrayCommand::ActivateResolution { device_path, resolution_path } => {
                        if let Err(err) = activate_resolution(&system_conn, &device_path, &resolution_path).await {
                            error!("Failed to activate resolution: {err:#}");
                        }
                        refresh_tray(&system_conn, &handle, &mut current_state).await;
                    }
                    TrayCommand::CycleProfile { delta } => {
                        if let Some((device_path, profile_path)) = next_profile_target(&current_state, delta) {
                            if let Err(err) = activate_profile(&system_conn, &device_path, &profile_path).await {
                                error!("Failed to cycle profile: {err:#}");
                            }
                            refresh_tray(&system_conn, &handle, &mut current_state).await;
                        }
                    }
                    TrayCommand::Refresh => {
                        refresh_tray(&system_conn, &handle, &mut current_state).await;
                    }
                    TrayCommand::OpenPiper => {
                        spawn_piper();
                    }
                    TrayCommand::Quit => {
                        info!("Quit requested from tray menu");
                        break;
                    }
                }
            }
        }
    }

    handle.shutdown().await;
    Ok(())
}

async fn refresh_tray(
    conn: &Connection,
    handle: &ksni::Handle<RatbagTray>,
    current_state: &mut RatbagState,
) {
    let new_state = fetch_state(conn).await;
    if new_state != *current_state {
        *current_state = new_state.clone();
        handle
            .update(move |tray: &mut RatbagTray| {
                tray.state = new_state;
            })
            .await;
    }
}

fn next_profile_target(state: &RatbagState, delta: i32) -> Option<(String, String)> {
    let RatbagState::Connected(devices) = state else {
        return None;
    };
    let device = devices.first()?;
    let enabled = device.enabled_profiles();
    if enabled.len() < 2 {
        return None;
    }

    let cur_pos = enabled
        .iter()
        .position(|p| p.is_active)
        .unwrap_or(0) as isize;
    let step = if delta > 0 { 1 } else { -1 };
    let next_pos = (cur_pos + step).rem_euclid(enabled.len() as isize) as usize;
    let target = enabled[next_pos];

    Some((device.path.clone(), target.path.clone()))
}

fn spawn_piper() {
    match Command::new("piper")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => info!("Launched piper"),
        Err(err) => warn!("Failed to launch piper: {err}"),
    }
}
