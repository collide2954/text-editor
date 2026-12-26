//! A wrapper around the iced renderer that measures the latency of the input.
//!
//! Each method calls the same method of iced. [`Screen::present`] also waits until the GPU has
//! finished a frame that shows a key press or a scroll, and records the time.

use std::borrow::Cow;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use iced::advanced::graphics::compositor::{self, Compositor, Information, SurfaceError};
use iced::advanced::graphics::{self, Shell, Viewport};
use iced::advanced::renderer::{Headless, Quad};
use iced::advanced::{image, text};
use iced::{Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation, wgpu};
use iced_wgpu::primitive::{self, Pipeline, Primitive};

type Inner = iced::Renderer;
type InnerScreen = <Inner as compositor::Default>::Compositor;

/// A kind of input whose latency is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Key,
    Scroll,
    /// A key press while the completion list is open.
    KeyInList,
    /// A key press during a scroll animation.
    KeyInGlide,
}

/// The measured latencies, and the inputs that wait for the next frame.
#[derive(Default)]
pub struct Clock {
    /// The names of the GPU and the graphics API.
    pub card: String,
    /// The start time of each key press or scroll.
    pub waiting: Vec<(Kind, Instant)>,
    pub times: Vec<(Kind, Duration)>,
    pub is_open: bool,
    /// The start time of the last scroll, if it moved the text.
    pub glide: Option<Instant>,
}

static CLOCK: LazyLock<Mutex<Clock>> = LazyLock::new(Mutex::default);
static CARD: OnceLock<wgpu::Device> = OnceLock::new();

pub fn clock() -> MutexGuard<'static, Clock> {
    CLOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
/// The wrapper around the iced renderer.
pub struct Timed(Inner);

impl std::fmt::Debug for Timed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Timed")
    }
}

/// An empty primitive that stores the GPU device in [`CARD`], so that [`Screen::present`] can wait
/// for it.
#[derive(Debug)]
struct Mark;

struct NoPipeline;

impl Pipeline for NoPipeline {
    fn new(_: &wgpu::Device, _: &wgpu::Queue, _: wgpu::TextureFormat) -> Self {
        Self
    }
}

impl Primitive for Mark {
    type Pipeline = NoPipeline;

    fn prepare(
        &self,
        _: &mut NoPipeline,
        device: &wgpu::Device,
        _: &wgpu::Queue,
        _: &Rectangle,
        _: &Viewport,
    ) {
        let _ = CARD.set(device.clone());
    }

    fn draw(&self, _: &NoPipeline, _: &mut wgpu::RenderPass<'_>) -> bool {
        true
    }
}

/// The wrapper around the iced compositor.
pub struct Screen(InnerScreen);

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Screen")
    }
}

impl compositor::Default for Timed {
    type Compositor = Screen;
}

impl Compositor for Screen {
    type Renderer = Timed;
    type Surface = <InnerScreen as Compositor>::Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display + Clone,
        compatible_window: impl compositor::Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        let inner =
            InnerScreen::with_backend(settings, display, compatible_window, shell, backend).await?;
        let Information { adapter, backend } = inner.information();
        clock().card = format!("{adapter}, {backend}");
        Ok(Self(inner))
    }

    fn create_renderer(&self) -> Timed {
        Timed(self.0.create_renderer())
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        self.0.create_surface(window, width, height)
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        self.0.configure_surface(surface, width, height);
    }

    fn information(&self) -> Information {
        self.0.information()
    }

    fn load_font(&mut self, font: Cow<'static, [u8]>) {
        self.0.load_font(font);
    }

    fn present(
        &mut self,
        renderer: &mut Timed,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), SurfaceError> {
        self.0.present(&mut renderer.0, surface, viewport, background_color, on_pre_present)?;
        // The normal window never waits for the GPU, so a frame without a measured input does not
        // wait either.
        let is_awaited = !clock().waiting.is_empty();
        if let Some(card) = CARD.get().filter(|_| is_awaited) {
            let _ = card.poll(wgpu::PollType::wait_indefinitely());
        }
        let clock = &mut *clock();
        let done = clock.waiting.drain(..).map(|(kind, start)| (kind, start.elapsed()));
        clock.times.extend(done);
        Ok(())
    }

    fn screenshot(
        &mut self,
        renderer: &mut Timed,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        self.0.screenshot(&mut renderer.0, viewport, background_color)
    }
}

impl Headless for Timed {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        <Inner as Headless>::new(default_font, default_text_size, backend).await.map(Self)
    }

    fn name(&self) -> String {
        self.0.name()
    }

    fn screenshot(&mut self, size: Size<u32>, scale_factor: f32, background: Color) -> Vec<u8> {
        self.0.screenshot(size, scale_factor, background)
    }
}

impl iced::advanced::Renderer for Timed {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.0.start_layer(bounds);
    }

    fn end_layer(&mut self) {
        self.0.end_layer();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.0.start_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.0.end_transformation();
    }

    fn fill_quad(&mut self, quad: Quad, background: impl Into<Background>) {
        if CARD.get().is_none() {
            primitive::Renderer::draw_primitive(&mut self.0, quad.bounds, Mark);
        }
        self.0.fill_quad(quad, background);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.0.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    ) {
        self.0.allocate_image(handle, callback);
    }
}

impl image::Renderer for Timed {
    type Handle = <Inner as image::Renderer>::Handle;

    fn load_image(&self, handle: &Self::Handle) -> Result<image::Allocation, image::Error> {
        self.0.load_image(handle)
    }

    fn measure_image(&self, handle: &Self::Handle) -> Option<Size<u32>> {
        self.0.measure_image(handle)
    }

    fn draw_image(
        &mut self,
        image: image::Image<Self::Handle>,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        self.0.draw_image(image, bounds, clip_bounds);
    }
}

impl text::Renderer for Timed {
    type Font = <Inner as text::Renderer>::Font;
    type Paragraph = <Inner as text::Renderer>::Paragraph;
    type Editor = <Inner as text::Renderer>::Editor;

    const ICON_FONT: Self::Font = <Inner as text::Renderer>::ICON_FONT;
    const CHECKMARK_ICON: char = <Inner as text::Renderer>::CHECKMARK_ICON;
    const ARROW_DOWN_ICON: char = <Inner as text::Renderer>::ARROW_DOWN_ICON;
    const SCROLL_UP_ICON: char = <Inner as text::Renderer>::SCROLL_UP_ICON;
    const SCROLL_DOWN_ICON: char = <Inner as text::Renderer>::SCROLL_DOWN_ICON;
    const SCROLL_LEFT_ICON: char = <Inner as text::Renderer>::SCROLL_LEFT_ICON;
    const SCROLL_RIGHT_ICON: char = <Inner as text::Renderer>::SCROLL_RIGHT_ICON;
    const ICED_LOGO: char = <Inner as text::Renderer>::ICED_LOGO;

    fn default_font(&self) -> Self::Font {
        self.0.default_font()
    }

    fn default_size(&self) -> Pixels {
        self.0.default_size()
    }

    fn fill_paragraph(
        &mut self,
        paragraph: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        self.0.fill_paragraph(paragraph, position, color, clip_bounds);
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        self.0.fill_editor(editor, position, color, clip_bounds);
    }

    fn fill_text(
        &mut self,
        text: text::Text<String, Self::Font>,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        self.0.fill_text(text, position, color, clip_bounds);
    }
}
