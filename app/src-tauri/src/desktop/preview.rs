use super::{error, native::Binding};
use hanaloom_core::AppError;
use std::{
    io::Cursor,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};

#[derive(Default)]
struct Frames {
    closed: AtomicBool,
    latest: Mutex<Option<Image>>,
    ready: Condvar,
}

pub(super) struct Image {
    pub native_size: (u32, u32),
    pub size: (u32, u32),
    bytes: Vec<u8>,
}

impl Image {
    pub fn png(&self) -> &[u8] {
        &self.bytes[4..]
    }

    fn pixels(&self) -> Result<Vec<u8>, AppError> {
        let invalid = || error("无法核对采集画面。");
        let mut decoder = png::Decoder::new(Cursor::new(self.png()))
            .read_info()
            .map_err(|_| invalid())?;
        let mut rgb = vec![0; decoder.output_buffer_size().ok_or_else(invalid)?];
        let info = decoder.next_frame(&mut rgb).map_err(|_| invalid())?;
        if (info.width, info.height) != self.size || info.color_type != png::ColorType::Rgb {
            return Err(invalid());
        }
        Ok(rgb)
    }

    pub fn same_area(&self, other: &Self, x: u16, y: u16) -> Result<bool, AppError> {
        if self.size != other.size || self.native_size != other.native_size {
            return Ok(false);
        }
        if self.png() == other.png() {
            return Ok(true);
        }
        let (width, height) = self.size;
        let (x, y) = (u32::from(x), u32::from(y));
        let radius = 16;
        let left = x.saturating_sub(radius);
        let right = (x + radius + 1).min(width);
        let top = y.saturating_sub(radius);
        let bottom = (y + radius + 1).min(height);
        let previous = self.pixels()?;
        let current = other.pixels()?;
        Ok((top..bottom).all(|row| {
            let start = ((row * width + left) * 3) as usize;
            let end = ((row * width + right) * 3) as usize;
            previous[start..end] == current[start..end]
        }))
    }
}

struct Capture {
    window: Arc<Binding>,
    frames: Arc<Frames>,
    last: Option<Instant>,
    sequence: u32,
    packed: Vec<u8>,
    scaled: Vec<u8>,
    previous: (u32, u32, Vec<u8>),
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (Arc<Binding>, Arc<Frames>);
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            window: ctx.flags.0,
            frames: ctx.flags.1,
            last: None,
            sequence: 0,
            packed: Vec::new(),
            scaled: Vec::new(),
            previous: (0, 0, Vec::new()),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        if self.frames.closed.load(Ordering::Acquire) || !self.window.alive() {
            capture.stop();
            return Ok(());
        }
        if !self.window.visible()
            || self
                .last
                .is_some_and(|last| last.elapsed() < Duration::from_millis(100))
        {
            return Ok(());
        }
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return Ok(());
        }
        self.last = Some(Instant::now());
        let longest = width.max(height);
        let (small_x, small_y) = if longest <= 960 {
            (width, height)
        } else {
            (
                (width * 960 / longest).max(1),
                (height * 960 / longest).max(1),
            )
        };
        let mapped = frame.buffer()?;
        let pixels = mapped.as_nopadding_buffer(&mut self.packed);
        self.scaled.clear();
        self.scaled.reserve((small_x * small_y * 3) as usize);
        for y in 0..small_y {
            let row = (y * height / small_y) * width;
            for x in 0..small_x {
                let pixel = ((row + x * width / small_x) * 4) as usize;
                self.scaled.extend_from_slice(&pixels[pixel..pixel + 3]);
            }
        }
        if (small_x, small_y) == (self.previous.0, self.previous.1)
            && self.scaled == self.previous.2
        {
            return Ok(());
        }
        std::mem::swap(&mut self.previous.2, &mut self.scaled);
        self.previous.0 = small_x;
        self.previous.1 = small_y;
        self.sequence += 1;
        // 二进制 IPC 首四字节为帧序号，其后是完整的 PNG。
        let mut bytes = self.sequence.to_le_bytes().to_vec();
        {
            let mut png = png::Encoder::new(&mut bytes, small_x, small_y);
            png.set_color(png::ColorType::Rgb);
            png.set_compression(png::Compression::Fast);
            png.write_header()?.write_image_data(&self.previous.2)?;
        }
        if let Ok(mut latest) = self.frames.latest.lock() {
            // 只保留最新一帧。关闭侧栏或换目标后，晚到的帧直接丢弃。
            if !self.frames.closed.load(Ordering::Acquire) {
                *latest = Some(Image {
                    native_size: (width, height),
                    size: (small_x, small_y),
                    bytes,
                });
                self.frames.ready.notify_one();
            }
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.frames.closed.store(true, Ordering::Release);
        self.frames.ready.notify_one();
        Ok(())
    }
}

pub(super) struct Preview {
    frames: Arc<Frames>,
    control: Option<CaptureControl<Capture, <Capture as GraphicsCaptureApiHandler>::Error>>,
}

impl Preview {
    pub fn start(window: Arc<Binding>) -> Result<Self, AppError> {
        window.validate()?;
        let frames = Arc::new(Frames::default());
        let secondary = windows_capture::graphics_capture_api::GraphicsCaptureApi::is_secondary_windows_supported()
            .is_ok_and(|supported| supported);
        let control = Capture::start_free_threaded(Settings::new(
            Window::from_raw_hwnd(window.identity.hwnd()),
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::Default,
            if secondary {
                SecondaryWindowSettings::Exclude
            } else {
                SecondaryWindowSettings::Default
            },
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Rgba8,
            (window, frames.clone()),
        ))
        .map_err(|_| error("无法捕获此窗口。请确认窗口已打开且允许 Windows 图形捕获。"))?;
        Ok(Self {
            frames,
            control: Some(control),
        })
    }

    pub fn connected(&self) -> bool {
        !self.frames.closed.load(Ordering::Acquire)
            && self
                .control
                .as_ref()
                .is_some_and(|capture| !capture.is_finished())
    }

    pub fn after(&self, sequence: u32) -> Vec<u8> {
        self.frames
            .latest
            .lock()
            .ok()
            .and_then(|latest| {
                let image = latest.as_ref()?;
                let current = u32::from_le_bytes(image.bytes[..4].try_into().ok()?);
                (current > sequence).then(|| image.bytes.clone())
            })
            .unwrap_or_default()
    }

    pub fn current_frame(window: Arc<Binding>) -> Result<Image, AppError> {
        let capture = Self::start(window)?;
        let frames = &capture.frames;
        let latest = frames
            .latest
            .lock()
            .map_err(|_| error("无法读取窗口画面。"))?;
        let (mut latest, _) = frames
            .ready
            .wait_timeout_while(latest, Duration::from_millis(1200), |frame| {
                frame.is_none() && !frames.closed.load(Ordering::Acquire)
            })
            .map_err(|_| error("无法读取窗口画面。"))?;
        latest
            .take()
            .ok_or_else(|| error("没有取得窗口画面，请检查原窗口。"))
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.frames.closed.store(true, Ordering::Release);
        if let Some(capture) = self.control.take() {
            // 停止捕获会等待系统线程，在已经释放会话状态锁的后台任务中完成。
            tauri::async_runtime::spawn_blocking(move || {
                let _ = capture.stop();
            });
        }
    }
}
