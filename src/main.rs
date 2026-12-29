// plotter/src/main.rs
// connect : ssh root@plotter.local
// password plotter
// Install SDL2 driver
// sudo apt update && sudo apt install -y libsdl2-2.0-0
// sudo apt install -y libsdl2-ttf-2.0-0 libsdl2-image-2.0-0 libsdl2-mixer-2.0-0
// sudo apt install libdrm-dev libgbm-dev libegl1-mesa-dev
// sudo apt install libsdl2-gfx-1.0-0
// transfert : rsync -R -P map.mbtiles root@plotter.local:/root/assets
// check : systemctl status plotter
// from pi5 : ssh-copy-id root@plotter.local
// pkill -9 plotter

mod mbtiles_renderer;
mod screen;
mod signalk;

use mbtiles_renderer::MBTilesRenderer;
use sdl2::event::Event;
use sdl2::keyboard::Keycode;
use sdl2::pixels::PixelFormatEnum;
use std::error::Error;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const SCREEN_WIDTH: u32 = 1024;
const SCREEN_HIGH: u32 = 600;
//const SCREEN_WIDTH: u32 = 1920;
//const SCREEN_HIGH: u32 = 1080;
const MAP_FILE: &str = "assets/map.mbtiles";
const ZOOM: i32 = 14;
const MN: f64 = 1852.0;
const MINIMUM_SPEED: f64 = 1.0;
const MIN_MAP_MOVE_M: f64 = 20.0;
const TO_OLD_WP: f64 = 10.0;
const TO_OLD_POSITION: f64 = 1.0;
const FORWARD_MAP_OFFSET_RATIO: f64 = 0.25;
const UI_REFRESH: Duration = Duration::from_millis(200);

#[derive(Clone, Default)]
struct SignalKSnapshot {
    data: signalk::SignalKData,
    position_received_at: Option<Instant>,
    waypoint_received_at: Option<Instant>,
    depth_received_at: Option<Instant>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let available_cores = core_affinity::get_core_ids().unwrap_or_default();
    let worker_core = if available_cores.len() >= 2 {
        let ui_core = available_cores[0];
        let worker_core = available_cores[1];
        if !core_affinity::set_for_current(ui_core) {
            eprintln!("Could not pin UI thread to CPU core {}", ui_core.id);
        }
        Some(worker_core)
    } else {
        eprintln!("Fewer than two CPU cores are available; thread affinity is disabled");
        None
    };

    let screen = screen::MoteurSdl::init()?;
    let mut event_pump = screen.context.event_pump()?;
    let mut map = screen::Map::new(
        &screen.ttf_context,
        &screen.context,
        SCREEN_WIDTH,
        SCREEN_HIGH,
    )?;

    let _ = map.info("Initialise Mbtiles...");
    let mut renderer = match MBTilesRenderer::new(MAP_FILE, ZOOM, SCREEN_WIDTH, SCREEN_HIGH) {
        Ok(renderer) => renderer,
        Err(error) => {
            let _ = map.info(&format!("{error}"));
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    };

    let texture_creator = map.canvas.texture_creator();
    let mut texture = texture_creator.create_texture_streaming(
        PixelFormatEnum::RGBA32,
        SCREEN_WIDTH,
        SCREEN_HIGH,
    )?;

    let (signalk_tx, mut signalk_rx) = watch::channel(SignalKSnapshot::default());
    let _signalk_thread = std::thread::Builder::new()
        .name("signalk".to_string())
        .spawn(move || {
            if let Some(core) = worker_core {
                if !core_affinity::set_for_current(core) {
                    eprintln!("Could not pin Signal K thread to CPU core {}", core.id);
                }
            }

            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("Failed to start Signal K runtime: {error}");
                    return;
                }
            };
            runtime.block_on(run_signalk(signalk_tx));
        })?;

    let _ = map.info(&format!(
        "Connecting to Signalk {}...",
        signalk::SIGNALK_URL
    ));
    let started_at = Instant::now();
    let mut snapshot = SignalKSnapshot::default();
    let mut was_position_stale = false;
    let mut rendered_map_position = None;
    let mut rendered_forward_bearing = None;
    let mut rendered_data: Option<signalk::SignalKData> = None;
    let pitch = (SCREEN_WIDTH * 4) as usize;

    loop {
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. }
                | Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    ..
                } => return Ok(()),
                _ => {}
            }
        }

        let snapshot_changed = match signalk_rx.has_changed() {
            Ok(true) => {
                snapshot = signalk_rx.borrow_and_update().clone();
                true
            }
            Ok(false) | Err(_) => false,
        };

        let last_position = snapshot.position_received_at.unwrap_or(started_at);
        let position_stale = last_position.elapsed() >= Duration::from_secs_f64(TO_OLD_POSITION);
        let map_position = snapshot.position_received_at.map(|_| {
            (
                snapshot.data.longitude,
                snapshot.data.latitude,
                snapshot.data.zoom,
            )
        });
        let forward_bearing =
            if snapshot.waypoint_received_at.is_some() && snapshot.data.wp_dist > 0.0 {
                Some(snapshot.data.wp_angle)
            } else {
                None
            };
        let forward_offset_px = if forward_bearing.is_some() {
            SCREEN_HIGH as f64 * FORWARD_MAP_OFFSET_RATIO
        } else {
            0.0
        };
        let map_moved = map_position
            .map(|position| map_needs_update(rendered_map_position, position))
            .unwrap_or(false);
        let map_motion_changed = rendered_forward_bearing != forward_bearing;
        let display_data_changed = rendered_data.as_ref().map_or(true, |rendered| {
            rendered.zoom != snapshot.data.zoom
                || rendered.night != snapshot.data.night
                || rendered.cog != snapshot.data.cog
                || rendered.sog != snapshot.data.sog
                || rendered.depth != snapshot.data.depth
                || rendered.wp_dist != snapshot.data.wp_dist
                || rendered.wp_angle != snapshot.data.wp_angle
        });
        let should_redraw = position_stale != was_position_stale
            || (snapshot.position_received_at.is_some()
                && (map_moved || map_motion_changed || (snapshot_changed && display_data_changed)));

        if should_redraw {
            if let Some(map_position) = map_position {
                if map_moved || map_motion_changed {
                    let pixels = renderer.get_raw_rgba(
                        snapshot.data.longitude,
                        snapshot.data.latitude,
                        snapshot.data.zoom,
                        forward_bearing.unwrap_or(0.0),
                        forward_offset_px,
                    );
                    texture
                        .update(None, &pixels, pitch)
                        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                    rendered_map_position = Some(map_position);
                    rendered_forward_bearing = forward_bearing;
                }
                map.set_boat_position(forward_bearing, forward_offset_px);
                map.show_map(&texture)?;

                if !position_stale {
                    map.show_boat()?;
                    if snapshot.data.sog >= MINIMUM_SPEED {
                        map.show_cog(snapshot.data.cog)?;
                    }
                }

                if snapshot.waypoint_received_at.map_or(false, |updated_at| {
                    updated_at.elapsed() < Duration::from_secs_f64(TO_OLD_WP)
                }) {
                    map.show_next_wp(
                        snapshot.data.wp_angle,
                        snapshot.data.wp_dist / renderer.resolution,
                    )?;

                    let text = if snapshot.data.wp_dist > MN * 10.0 {
                        format!("{:.0} Mn", snapshot.data.wp_dist / MN)
                    } else if snapshot.data.wp_dist > MN {
                        format!("{:.1} Mn", snapshot.data.wp_dist / MN)
                    } else {
                        format!("{:.0} m", snapshot.data.wp_dist)
                    };
                    map.show_value(&text, 300)?;
                    let text = format!("{:.0} °", snapshot.data.wp_angle.to_degrees());
                    map.show_value(&text, 600)?;
                }

                if snapshot.depth_received_at.is_some() {
                    map.show_depth(snapshot.data.depth)?;
                }

                if position_stale {
                    map.show_alarm("ALARM: Signal K position data is stale")?;
                }
                map.night_layer(snapshot.data.night)?;
                rendered_data = Some(snapshot.data.clone());
            } else if position_stale {
                let _ = map.info("ALARM: No Signal K position data");
            }
        }
        was_position_stale = position_stale;
        std::thread::sleep(UI_REFRESH);
    }
}

async fn run_signalk(sender: watch::Sender<SignalKSnapshot>) {
    let mut client = signalk::SignalKClient::connect().await;
    if !client.check_connect().await {
        eprintln!("Signal K connection check failed");
    }

    if let Err(error) = client.login().await {
        eprintln!("Signal K login request failed: {error}");
    } else if client.check_login().await {
        if let Err(error) = client.state_init().await {
            eprintln!("Signal K state initialization failed: {error}");
        }
    } else {
        eprintln!("Signal K login failed; continuing without state initialization");
    }

    loop {
        if let Err(error) = client.subscribe().await {
            eprintln!("Signal K subscription failed: {error}");
            client.reconnect().await;
            continue;
        }

        while let Some(message) = client.next_update().await {
            let mut snapshot = sender.borrow().clone();
            match message.as_str() {
                "position" => snapshot.position_received_at = Some(Instant::now()),
                "wp_dist" | "wp_angle" => snapshot.waypoint_received_at = Some(Instant::now()),
                "depth" => snapshot.depth_received_at = Some(Instant::now()),
                _ => {}
            }
            snapshot.data = client.data.clone();
            sender.send_replace(snapshot);
        }

        eprintln!("Signal K disconnected; reconnecting");
        client.reconnect().await;
    }
}

fn map_needs_update(
    rendered_position: Option<(f64, f64, i32)>,
    current_position: (f64, f64, i32),
) -> bool {
    let Some((rendered_lon, rendered_lat, rendered_zoom)) = rendered_position else {
        return true;
    };

    let (current_lon, current_lat, current_zoom) = current_position;
    rendered_zoom != current_zoom
        || distance_m(rendered_lat, rendered_lon, current_lat, current_lon) >= MIN_MAP_MOVE_M
}

fn distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_000.0;
    let lat1 = lat1.to_radians();
    let lat2 = lat2.to_radians();
    let delta_lat = lat2 - lat1;
    let delta_lon = (lon2 - lon1).to_radians();
    let haversine =
        (delta_lat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (delta_lon / 2.0).sin().powi(2);

    2.0 * EARTH_RADIUS_M * haversine.min(1.0).sqrt().asin()
}

#[cfg(test)]
mod tests {
    use super::map_needs_update;

    #[test]
    fn refreshes_map_after_twenty_meters_from_last_rendered_position() {
        let rendered = Some((0.0, 0.0, 11));
        assert!(!map_needs_update(rendered, (0.0001, 0.0, 11)));
        assert!(map_needs_update(rendered, (0.0002, 0.0, 11)));
        assert!(map_needs_update(rendered, (0.0001, 0.0, 12)));
    }
}
