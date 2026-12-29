use std::collections::HashMap;
use std::num::NonZeroUsize;

use image::{imageops, ImageBuffer, Rgba, RgbaImage};
use lru::LruCache;
use rusqlite::{Connection, OpenFlags};

const RAYON_TERRE: f64 = 6378137.0;
const TILE_SIZE: u32 = 256;
const CACHE_SIZE: usize = 512;
/// Cached tile: `None` means "tile fetched but could not be decoded / did not exist".
type CachedTile = Option<RgbaImage>;

pub struct MBTilesRenderer {
    #[allow(dead_code)]
    path: String,
    tile_size: u32,
    width: u32,
    height: u32,
    zoom: i32,
    min_zoom: i32,
    max_zoom: i32,
    metadata: HashMap<String, String>,
    #[allow(dead_code)]
    tile_format: String,
    conn: Connection,
    cache: LruCache<(i32, i64, i64), CachedTile>,
    pub resolution: f64,
}

impl MBTilesRenderer {
    pub fn new(mbtiles_path: &str, zoom: i32, width: u32, height: u32) -> rusqlite::Result<Self> {
        // Ouverture en lecture seule, equivalent de "file:...?mode=ro"
        let conn = Connection::open_with_flags(
            mbtiles_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;

        let mut renderer = Self {
            path: mbtiles_path.to_string(),
            tile_size: TILE_SIZE,
            width,
            height,
            zoom, // valeur temporaire, ecrasee juste apres par _clamp_zoom
            min_zoom: 0,
            max_zoom: 18,
            metadata: HashMap::new(),
            tile_format: "png".to_string(),
            conn,
            cache: LruCache::new(NonZeroUsize::new(CACHE_SIZE.max(1)).unwrap()),
            resolution: 1.0,
        };

        renderer.load_metadata()?;
        renderer.zoom = renderer.clamp_zoom(zoom);

        Ok(renderer)
    }

    fn load_metadata(&mut self) -> rusqlite::Result<()> {
        // Lecture de la table metadata (peut ne pas exister -> on ignore l'erreur)
        let mut meta = HashMap::new();
        if let Ok(mut stmt) = self.conn.prepare("SELECT name, value FROM metadata") {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                for r in rows.flatten() {
                    meta.insert(r.0, r.1);
                }
            }
        }

        self.tile_format = meta
            .get("format")
            .cloned()
            .unwrap_or_else(|| "png".to_string());

        let parsed_min = meta.get("minzoom").and_then(|v| v.parse::<i32>().ok());
        let parsed_max = meta.get("maxzoom").and_then(|v| v.parse::<i32>().ok());

        match (parsed_min, parsed_max) {
            (Some(min), Some(max)) => {
                self.min_zoom = min;
                self.max_zoom = max;
            }
            _ => {
                let (min_row, max_row): (Option<i64>, Option<i64>) = self.conn.query_row(
                    "SELECT MIN(zoom_level), MAX(zoom_level) FROM tiles",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                self.min_zoom = min_row.unwrap_or(0) as i32;
                self.max_zoom = max_row.unwrap_or(18) as i32;
            }
        }

        self.metadata = meta;
        Ok(())
    }

    fn fetch_tile_bytes(&self, z: i32, x: i64, y: i64) -> rusqlite::Result<Option<Vec<u8>>> {
        let n = 1i64 << z; // 2^z
        let tms_y = n - 1 - y; // MBTiles utilise le schema TMS

        let mut stmt = self.conn.prepare(
            "SELECT tile_data FROM tiles WHERE zoom_level=?1 AND tile_column=?2 AND tile_row=?3",
        )?;
        let result = stmt
            .query_row((z, x, tms_y), |row| row.get::<_, Vec<u8>>(0))
            .ok();
        Ok(result)
    }

    fn get_tile_image(&mut self, z: i32, x: i64, y: i64) -> CachedTile {
        let key = (z, x, y);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }

        let data = self.fetch_tile_bytes(z, x, y).unwrap_or(None);
        let img = data.and_then(|bytes| {
            image::load_from_memory(&bytes)
                .ok()
                .map(|dyn_img| dyn_img.to_rgba8())
        });

        self.cache.put(key, img.clone());
        img
    }

    fn clamp_zoom(&self, zoom: i32) -> i32 {
        zoom.clamp(self.min_zoom, self.max_zoom)
    }

    fn render_view(&mut self, center_x: f64, center_y: f64) -> RgbaImage {
        let n_tiles: i64 = 1i64 << self.zoom;
        let tile_size = self.tile_size as f64;

        let origin_x = center_x - self.width as f64 / 2.0;
        let origin_y = center_y - self.height as f64 / 2.0;

        let mut canvas: RgbaImage =
            ImageBuffer::from_pixel(self.width, self.height, Rgba([245, 245, 245, 255]));

        let first_tx = (origin_x / tile_size).floor() as i64;
        let first_ty = (origin_y / tile_size).floor() as i64;
        let last_tx = ((origin_x + self.width as f64) / tile_size).floor() as i64;
        let last_ty = ((origin_y + self.height as f64) / tile_size).floor() as i64;

        for tx in first_tx..=last_tx {
            for ty in first_ty..=last_ty {
                if ty < 0 || ty >= n_tiles {
                    continue;
                }

                let wrapped_x = tx.rem_euclid(n_tiles);

                if let Some(tile_img) = self.get_tile_image(self.zoom, wrapped_x, ty) {
                    let px = (tx as f64 * tile_size - origin_x).round() as i64;
                    let py = (ty as f64 * tile_size - origin_y).round() as i64;
                    // overlay applique la fusion alpha, equivalent de
                    // canvas.paste(tile_img, (px, py), tile_img) en PIL
                    imageops::overlay(&mut canvas, &tile_img, px, py);
                }
            }
        }

        canvas
    }

    fn lonlat_to_pixel(&mut self, lon: f64, lat: f64) -> (f64, f64) {
        let n = (1i64 << self.zoom) as f64;
        let lat_rad = lat.to_radians();
        let tile_size = self.tile_size as f64;

        let x = (lon + 180.0) / 360.0 * n * tile_size;
        let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0
            * n
            * tile_size;

        self.resolution =
            (lat_rad.cos() * 2.0 * std::f64::consts::PI * RAYON_TERRE) / (tile_size * n);

        (x, y)
    }

    pub fn get_raw_rgba(
        &mut self,
        lon: f64,
        lat: f64,
        zoom: i32,
        cog: f64,
        forward_offset_px: f64,
    ) -> Vec<u8> {
        self.zoom = self.clamp_zoom(zoom);
        let (mut center_x, mut center_y) = self.lonlat_to_pixel(lon, lat);
        center_x += cog.sin() * forward_offset_px;
        center_y -= cog.cos() * forward_offset_px;
        let image = self.render_view(center_x, center_y);
        image.into_raw()
    }
}
