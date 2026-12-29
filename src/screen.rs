use sdl2::gfx::primitives::DrawRenderer;
use sdl2::pixels::Color;
use sdl2::rect::Rect;
use sdl2::render::BlendMode;
use sdl2::render::{Texture, TextureQuery, WindowCanvas};
use sdl2::{
    ttf::{Font, Sdl2TtfContext},
    Sdl,
};

const FONT_FILE: &str = "assets/Montserrat-Regular.ttf";
const FONT_SIZE: u16 = 48;
const TITLE: &str = "KALYMNOS";
const BOAT_SIZE: i16 = 6;
const BOAT_CIRCLE: i16 = 50;
const COG_SIZE: f64 = 250.0;
const WP_THICK: u8 = 6;
const COG_THICK: u8 = 4;
const WP_COLOR: Color = gfx_color(0, 0, 255, 255);
const COG_COLOR: Color = gfx_color(255, 0, 0, 255);

pub struct MoteurSdl {
    pub context: Sdl,
    pub ttf_context: Sdl2TtfContext,
}

impl MoteurSdl {
    pub fn init() -> Result<Self, String> {
        let context = sdl2::init()?;
        let ttf_context = sdl2::ttf::init().map_err(|e| e.to_string())?;
        Ok(MoteurSdl {
            context,
            ttf_context: ttf_context,
        })
    }
}

pub struct Map<'ttf> {
    font: Font<'ttf, 'static>,
    pub canvas: WindowCanvas,
    screen_width: u32,
    screen_height: u32,
    x_center: i32,
    y_center: i32,
    boat_x: i16,
    boat_y: i16,
}

impl<'ttf> Map<'ttf> {
    pub fn new(
        ttf_context: &'ttf Sdl2TtfContext,
        context: &Sdl,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let font = ttf_context.load_font(FONT_FILE, FONT_SIZE)?;
        let video_subsystem = context.video().unwrap();
        let window = video_subsystem
            .window(TITLE, width, height)
            .position_centered()
            .build()
            .unwrap();
        let canvas = window.into_canvas().accelerated().build().unwrap();
        let screen_width = width;
        let screen_height = height;
        let x_center = (width / 2) as i32;
        let y_center = (height / 2) as i32;
        Ok(Map {
            font,
            canvas,
            screen_width,
            screen_height,
            x_center,
            y_center,
            boat_x: x_center as i16,
            boat_y: y_center as i16,
        })
    }

    pub fn set_boat_position(&mut self, bearing: Option<f64>, forward_offset_px: f64) {
        let Some(mut radians) = bearing else {
            self.boat_x = self.x_center as i16;
            self.boat_y = self.y_center as i16;
            return;
        };

        radians -= std::f64::consts::PI / 2.0;
        self.boat_x = (self.x_center as f64 - radians.cos() * forward_offset_px) as i16;
        self.boat_y = (self.y_center as f64 - radians.sin() * forward_offset_px) as i16;
    }

    pub fn show_map(&mut self, texture: &Texture) -> Result<(), String> {
        self.canvas.copy(texture, None, None)?;
        Ok(())
    }

    pub fn show_boat(&mut self) -> Result<(), String> {
        self.canvas
            .filled_circle(self.boat_x, self.boat_y, BOAT_SIZE, COG_COLOR)?;
        self.canvas
            .circle(self.boat_x, self.boat_y, BOAT_CIRCLE, COG_COLOR)?;
        Ok(())
    }

    pub fn show_next_wp(&mut self, mut radians: f64, long: f64) -> Result<(), String> {
        radians -= std::f64::consts::PI / 2.0;
        let x = self.boat_x as f64 + (radians.cos() * long);
        let y = self.boat_y as f64 + (radians.sin() * long);

        let _ = self.canvas.thick_line(
            self.boat_x,
            self.boat_y,
            x as i16,
            y as i16,
            WP_THICK, // Épaisseur de 6 pixels
            WP_COLOR,
        );
        self.canvas
            .filled_circle(x as i16, y as i16, BOAT_SIZE, WP_COLOR)?;

        Ok(())
    }

    pub fn show_cog(&mut self, mut radians: f64) -> Result<(), String> {
        radians -= std::f64::consts::PI / 2.0;
        let x = self.boat_x as f64 + (radians.cos() * COG_SIZE);
        let y = self.boat_y as f64 + (radians.sin() * COG_SIZE);

        let _ = self.canvas.thick_line(
            self.boat_x,
            self.boat_y,
            x as i16,
            y as i16,
            COG_THICK, // Épaisseur de 4 pixels
            COG_COLOR,
        );
        Ok(())
    }

    pub fn show_value(&mut self, texte: &str, x: i32) -> Result<(), String> {
        let texture_creator = self.canvas.texture_creator();
        let font = &self.font;

        let surface = font
            .render(texte)
            .blended(Color::WHITE)
            .map_err(|e| e.to_string())?;
        let texture = texture_creator
            .create_texture_from_surface(&surface)
            .map_err(|e| e.to_string())?;

        let TextureQuery { width, height, .. } = texture.query();

        let y: i32 = 500;
        let cible = Rect::new(x, y, width, height);

        self.canvas.set_blend_mode(BlendMode::Blend);
        self.canvas.set_draw_color(Color::RGBA(0, 0, 0, 160));
        self.canvas.fill_rect(cible).unwrap();

        self.canvas.copy(&texture, None, Some(cible))?;
        unsafe {
            texture.destroy();
        }

        Ok(())
    }

    pub fn show_depth(&mut self, depth: f64) -> Result<(), String> {
        let texture_creator = self.canvas.texture_creator();
        let surface = self
            .font
            .render(&format!("Depth: {:.1} m", depth))
            .blended(sdl2::pixels::Color::WHITE)
            .map_err(|e| e.to_string())?;
        let texture = texture_creator
            .create_texture_from_surface(&surface)
            .map_err(|e| e.to_string())?;
        let TextureQuery { width, height, .. } = texture.query();
        let banner = Rect::new(10, 10, width + 20, height + 12);

        self.canvas.set_blend_mode(BlendMode::Blend);
        self.canvas.set_draw_color(Color::RGBA(0, 0, 0, 160));
        self.canvas.fill_rect(banner)?;
        self.canvas
            .copy(&texture, None, Some(Rect::new(20, 16, width, height)))?;
        unsafe {
            texture.destroy();
        }
        Ok(())
    }

    pub fn show_alarm(&mut self, message: &str) -> Result<(), String> {
        let texture_creator = self.canvas.texture_creator();
        let surface = self
            .font
            .render(message)
            .blended(sdl2::pixels::Color::WHITE)
            .map_err(|e| e.to_string())?;
        let texture = texture_creator
            .create_texture_from_surface(&surface)
            .map_err(|e| e.to_string())?;
        let TextureQuery { width, height, .. } = texture.query();
        let banner = Rect::new(10, 10, width + 20, height + 12);

        self.canvas.set_blend_mode(BlendMode::Blend);
        self.canvas.set_draw_color(Color::RGBA(180, 0, 0, 230));
        self.canvas.fill_rect(banner)?;
        self.canvas
            .copy(&texture, None, Some(Rect::new(20, 16, width, height)))?;
        unsafe {
            texture.destroy();
        }
        Ok(())
    }

    pub fn night_layer(&mut self, opacity: u8) -> Result<(), String> {
        self.canvas.set_blend_mode(BlendMode::Blend);
        self.canvas.set_draw_color(Color::RGBA(255, 0, 0, opacity));

        let ecran_total = Rect::new(0, 0, self.screen_width, self.screen_height);
        self.canvas.fill_rect(ecran_total).unwrap();
        self.canvas.present();
        Ok(())
    }

    pub fn info(&mut self, texte: &str) -> Result<(), String> {
        println!("{}", &texte);
        self.canvas.set_draw_color(Color::RGB(0, 0, 0));
        self.canvas.clear();
        let texture_creator = self.canvas.texture_creator();
        let font = &self.font;

        let surface = font
            .render(texte)
            .blended_wrapped(sdl2::pixels::Color::WHITE, 700)
            .map_err(|e| e.to_string())?;
        let texture = texture_creator
            .create_texture_from_surface(&surface)
            .map_err(|e| e.to_string())?;

        let TextureQuery { width, height, .. } = texture.query();

        let x: i32 = ((self.screen_width as i32) - (width as i32)) / 2;
        let y: i32 = ((self.screen_height as i32) - (height as i32)) / 2;
        let cible = Rect::new(x, y, width, height);
        self.canvas.copy(&texture, None, Some(cible))?;
        unsafe {
            texture.destroy();
        }
        self.canvas.present();
        Ok(())
    }
}

const fn gfx_color(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::RGBA(a, b, g, r)
}
