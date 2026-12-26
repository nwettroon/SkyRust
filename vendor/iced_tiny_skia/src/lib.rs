#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod engine;
mod layer;
mod primitive;
mod settings;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
pub mod geometry;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::engine::Engine;
use crate::graphics::Viewport;
use crate::graphics::compositor;
use crate::graphics::text::{Editor, Paragraph};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
    /// SkyRust: one more engine for every further thread that draws.
    helpers: Vec<Engine>,
    masks: Vec<tiny_skia::Mask>,
}

impl Renderer {
    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
            helpers: Vec::new(),
            masks: Vec::new(),
        }
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    /// SkyRust: a large change is cut into bands that are drawn at the same time, one per thread,
    /// so that a window as large as the screen stays smooth without the graphics card.
    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        _clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        /// Below this many pixels a further thread costs more than it saves.
        const WORTH_A_THREAD: f32 = 600_000.0;

        let scale_factor = viewport.scale_factor();
        self.layers.flush();

        let (width, height) = (pixels.width(), pixels.height());
        let whole = Rectangle::with_size(Size::new(width as f32, height as f32));
        let damage: Vec<Rectangle> = damage
            .iter()
            .filter_map(|d| (*d * scale_factor).intersection(&whole))
            .collect();
        let damage = without_overlap(damage);
        if damage.is_empty() {
            return;
        }

        let first = damage.iter().map(|d| d.y).fold(f32::MAX, f32::min).floor() as u32;
        let last = damage.iter().map(|d| d.y + d.height).fold(0.0, f32::max).ceil() as u32;
        let (first, last) = (first.min(height - 1), last.min(height));
        // Shadows are computed from the whole picture
        let shadows = self.layers.as_slice().iter().any(|l| l.quads.iter().any(|(q, _)| q.shadow.color.a > 0.0));
        let (first, last) = if shadows { (0, height) } else { (first, last) };
        let rows = last.saturating_sub(first).max(1);
        let area: f32 = if shadows { 0.0 } else { damage.iter().map(Rectangle::area).sum() };
        let count = ((area / WORTH_A_THREAD) as usize).clamp(1, threads()).min(rows as usize);
        let band_rows = rows.div_ceil(count as u32);

        while self.helpers.len() + 1 < count {
            self.helpers.push(Engine::new());
        }
        self.masks.truncate(count);
        for i in 0..count {
            // A mask of another size than its band draws nothing; the last band may be shorter
            let band_rows = band_rows.min(rows.saturating_sub(i as u32 * band_rows)).max(1);
            let fits = self.masks.get(i).is_some_and(|m| m.width() == width && m.height() == band_rows);
            if !fits {
                let mask = tiny_skia::Mask::new(width, band_rows).expect("Create clip mask");
                if i < self.masks.len() {
                    self.masks[i] = mask;
                } else {
                    self.masks.push(mask);
                }
            }
        }

        let line = width as usize * 4;
        let data = &mut pixels.data_mut()[first as usize * line..(first + rows) as usize * line];
        let layers = self.layers.as_slice();
        let damage = &damage;
        let mut jobs: Vec<_> = std::iter::once(&mut self.engine)
            .chain(self.helpers.iter_mut())
            .zip(self.masks.iter_mut())
            .zip(data.chunks_mut(band_rows as usize * line))
            .enumerate()
            .map(|(i, ((engine, mask), data))| {
                move || {
                    let rows = (data.len() / line) as u32;
                    let mut pixels = tiny_skia::PixmapMut::from_bytes(data, width, rows)
                        .expect("Create band pixel map");
                    let top = first + i as u32 * band_rows;
                    draw_band(engine, &mut pixels, mask, layers, damage, top, scale_factor, background_color);
                }
            })
            .collect();

        // The last band is drawn here
        let mine = jobs.pop();
        std::thread::scope(|s| {
            for job in jobs {
                let _ = s.spawn(job);
            }
            if let Some(mut job) = mine {
                job();
            }
        });
    }
}

/// Joins areas that would be drawn twice. Scrolling reports the old and the new place of every card.
fn without_overlap(mut areas: Vec<Rectangle>) -> Vec<Rectangle> {
    let mut i = 0;
    while i < areas.len() {
        let joins = (i + 1..areas.len()).find(|&j| {
            areas[i].union(&areas[j]).area() <= areas[i].area() + areas[j].area()
        });
        if let Some(j) = joins {
            let other = areas.swap_remove(j);
            areas[i] = areas[i].union(&other);
            i = 0;
        } else {
            i += 1;
        }
    }
    areas
}

/// Half of what the processor can do at the same time: the models and the hearing need the rest.
fn threads() -> usize {
    static COUNT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *COUNT.get_or_init(|| {
        std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
    })
}

/// Everything that changed inside the rows from `top` on. `pixels` and `clip_mask` hold only those rows.
fn draw_band(
    engine: &mut Engine,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &mut tiny_skia::Mask,
    layers: &[Layer],
    damage: &[Rectangle],
    top: u32,
    scale_factor: f32,
    background_color: Color,
) {
    let band = Rectangle::with_size(Size::new(pixels.width() as f32, pixels.height() as f32));
    let to_band = Transformation::translate(0.0, -(top as f32)) * Transformation::scale(scale_factor);
    engine.set_top(top);

    for damage_bounds in damage {
        let damage_bounds = Rectangle { y: damage_bounds.y - top as f32, ..*damage_bounds };
        if !damage_bounds.intersects(&band) {
            continue;
        }

        let path = tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(
                damage_bounds.x,
                damage_bounds.y,
                damage_bounds.width,
                damage_bounds.height,
            )
            .expect("Create damage rectangle"),
        );

        pixels.fill_path(
            &path,
            &tiny_skia::Paint {
                shader: tiny_skia::Shader::SolidColor(engine::into_color(background_color)),
                anti_alias: false,
                blend_mode: tiny_skia::BlendMode::Source,
                ..Default::default()
            },
            tiny_skia::FillRule::default(),
            tiny_skia::Transform::identity(),
            None,
        );

        for layer in layers {
            let Some(layer_bounds) =
                damage_bounds.intersection(&(layer.bounds * to_band))
            else {
                continue;
            };

            if !layer_bounds.intersects(&band) {
                continue;
            }


            if !layer.quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                for (quad, background) in &layer.quads {
                    if quad.shadow.color.a == 0.0
                        && !(quad.bounds * to_band).expand(2.0).intersects(&band)
                    {
                        continue;
                    }
                    engine.draw_quad(
                        quad,
                        background,
                        to_band,
                        pixels,
                        clip_mask,
                        layer_bounds,
                    );
                }
                render_span.finish();
            }

            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Triangle);

                for group in &layer.primitives {
                    let Some(group_bounds) = (group.clip_bounds()
                        * to_band)
                        .intersection(&layer_bounds)
                    else {
                        continue;
                    };

                    engine.mask_to(clip_mask, group_bounds);

                    for primitive in group.as_slice() {
                        engine.draw_primitive(
                            primitive,
                            to_band
                                * group.transformation(),
                            pixels,
                            clip_mask,
                            group_bounds,
                        );
                    }

                    engine.mask_to(clip_mask, layer_bounds);
                }

                render_span.finish();
            }

            if !layer.images.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);

                engine.mask_to(clip_mask, layer_bounds);
                for image in &layer.images {
                    engine.draw_image(
                        image,
                        to_band,
                        pixels,
                        clip_mask,
                        layer_bounds,
                    );
                }

                render_span.finish();
            }

            if !layer.text.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);

                for group in &layer.text {
                    for text in group.as_slice() {
                        engine.draw_text(
                            text,
                            to_band
                                * group.transformation(),
                            pixels,
                            clip_mask,
                            layer_bounds,
                        );
                    }
                }

                render_span.finish();
            }
        }
    }

    engine.trim();
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(
                    primitives,
                    clip_bounds,
                    transformation,
                );

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(
                    cache.primitives,
                    cache.clip_bounds,
                    transformation,
                );

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(
                    cache.text,
                    cache.clip_bounds,
                    transformation,
                );
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(
        &self,
        handle: &Self::Handle,
    ) -> Option<crate::core::Size<u32>> {
        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(
        &self,
        handle: &core::svg::Handle,
    ) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| {
            !["tiny-skia", "tiny_skia"].contains(&backend)
        }) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}
