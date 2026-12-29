# Copilot instructions

## Build, test, and lint

This is a Rust 2021 binary crate. Run commands from the repository root:

```bash
cargo build
cargo run
cargo test
cargo test tests::refreshes_map_after_twenty_meters_from_last_rendered_position
cargo fmt --check
cargo clippy --all-targets --all-features
```

The project currently has one unit test in `src/main.rs`; the second test command runs it selectively. `cargo clippy --all-targets --all-features -- -D warnings` is the strict lint form, but existing code currently triggers five Clippy warnings when warnings are denied.

The executable needs SDL2 runtime/development libraries, including SDL2 TTF and SDL2 GFX. `build/build.rs` explicitly links `SDL2_gfx` and `SDL2_ttf`; on the Raspberry Pi deployment, the SDL2 packages and graphics development libraries documented in the startup comments in `src/main.rs` must be installed before building or running.

For deployment, build the binary for the target Raspberry Pi, copy the binary and required `assets/` files to the `/root/` layout expected by `plotter.service`, then use `systemctl status plotter` to inspect the service. The service restarts the process after failures and runs as `root`; keep changes to its working directory and executable path synchronized with the copied artifact.

## Architecture

- `src/main.rs` owns application startup and the long-running UI loop. It initializes SDL, loads the MBTiles map, creates a streaming RGBA texture, and redraws only when Signal K data changes, the map has moved at least 20 m, the zoom changes, or stale-data state changes.
- The main thread is the SDL/UI thread. A named worker thread runs a single-threaded Tokio runtime and publishes `SignalKSnapshot` values through a Tokio `watch` channel. CPU affinity assigns the first available core to the UI and the second to the Signal K worker when possible.
- `src/signalk.rs` is the Signal K WebSocket client. It logs in, initializes map state, subscribes to the paths in `SUBSCRIBED_PATHS`, decodes delta messages into `SignalKData`, and reconnects indefinitely after failures. Changes to Signal K paths or payload semantics belong here.
- Signal K depth data comes from `environment.depth.belowSurface`; it is tracked separately from the waypoint timeout and displayed in meters at the top-left of the map once received.
- `src/mbtiles_renderer.rs` opens `assets/map.mbtiles` read-only with SQLite, reads zoom metadata, converts longitude/latitude using Web Mercator, converts MBTiles TMS rows to display coordinates, and renders a tile window into RGBA pixels. Decoded tiles are cached in an LRU cache of 512 entries.
- `src/screen.rs` is the SDL2 presentation layer. It loads `assets/Montserrat-Regular.ttf`, draws the map texture and navigation overlays, renders alarms/status text, applies the night overlay, and presents the canvas.
- `build/build.rs` supplies the native SDL2 GFX and TTF linker flags. `plotter.service` runs the release binary as a systemd service with `/root/` as its working directory.

## Repository-specific conventions

- Runtime asset paths are relative paths (`assets/map.mbtiles` and `assets/Montserrat-Regular.ttf`), so preserve the process working directory when changing deployment or launch instructions. The systemd unit intentionally sets `WorkingDirectory=/root/`.
- Keep the UI thread synchronous and move network work into the Signal K worker. Use the existing `watch` snapshot boundary rather than calling WebSocket code from SDL rendering code.
- Map rendering is intentionally demand-driven: do not regenerate the MBTiles texture for every 200 ms UI iteration. Update the cached rendered position only after `map_needs_update` returns true.
- Signal K values are maintained as the latest known snapshot. Position and waypoint timestamps are tracked separately so stale position alarms and the ten-second waypoint display timeout continue to work across partial updates.
- MBTiles access is read-only, and tile rows use TMS Y coordinates. Preserve longitude wrapping and latitude bounds handling when changing tile lookup or projection code.
- Navigation angles arrive in radians and are rotated by `-PI / 2` for screen coordinates in `screen.rs`; distances are converted using the renderer's current meters-per-pixel resolution.
- When a waypoint is present (`wp_dist > 0`), `main.rs` shifts the rendered map center 25% of the screen height along `wp_angle` so the boat appears toward the rear of the view. This route offset persists while the programmed waypoint remains available; the `SOG` threshold only controls whether the COG vector is drawn.
- The boat, COG vector, and next-waypoint vector share the same screen anchor in `screen.rs`; keep that anchor synchronized with any map-center offset so overlays remain positioned over the rendered map.
- Display dimensions, zoom, thresholds, Signal K paths, and asset locations are centralized in constants near the relevant module entry points. Update those constants rather than scattering new literals through the render loop.
- Startup is intentionally persistent: an unavailable or invalid MBTiles file leaves the UI showing the error and waits, while Signal K connection, subscription, and stream failures retry/reconnect indefinitely. Preserve those operator-visible failure states instead of converting them into silent exits.

## Testing layout

The existing test is an inline unit test in `src/main.rs` for the pure `map_needs_update` distance/zoom decision. Keep geometry and other deterministic helper logic testable without SDL or a live Signal K server; avoid making the rendering or network tests depend on hardware or external services.
