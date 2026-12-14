use super::{
    adapter,
    native::Binding,
    preview::{Image, Preview},
};
use hanaloom_core::{AppError, ChatImageData};
use std::{cell::Cell, ptr::null_mut, sync::Arc};
use windows_sys::Win32::{
    Foundation::{GetLastError, POINT, RECT, SetLastError},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{MapWindowPoints, PtInRect},
    },
    UI::{
        HiDpi::{
            GetDpiForWindow, GetWindowDpiAwarenessContext, PhysicalToLogicalPointForPerMonitorDPI,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetClientRect, GetForegroundWindow, PostMessageW, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WindowFromPhysicalPoint,
        },
    },
};

pub(super) fn refresh_frame() -> AppError {
    AppError::new(
        "desktop_frame",
        "窗口画面、位置或焦点已变化，请重新 capture 后再操作。",
    )
}

#[derive(PartialEq, Eq)]
struct Geometry {
    bounds: [i32; 4],
    dpi: u32,
    foreground: bool,
}

impl Geometry {
    fn read(target: &Binding) -> Result<Self, AppError> {
        target.validate()?;
        let hwnd = target.identity.hwnd();
        let mut bounds = RECT::default();
        if unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut bounds as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        } < 0
        {
            return Err(refresh_frame());
        }
        Ok(Self {
            bounds: [bounds.left, bounds.top, bounds.right, bounds.bottom],
            dpi: unsafe { GetDpiForWindow(hwnd) },
            foreground: unsafe { GetForegroundWindow() == hwnd },
        })
    }
}

pub(super) struct Frame {
    image: Image,
    geometry: Geometry,
}

impl Frame {
    pub fn capture(target: &Arc<Binding>) -> Result<Self, AppError> {
        adapter::check_dialog(target)?;
        let geometry = Geometry::read(target)?;
        let image = Preview::current_frame(target.clone())?;
        let [left, top, right, bottom] = geometry.bounds;
        if geometry.dpi == 0
            || geometry != Geometry::read(target)?
            || image.native_size != ((right - left) as u32, (bottom - top) as u32)
        {
            return Err(refresh_frame());
        }
        Ok(Self { image, geometry })
    }

    pub fn size(&self) -> (u32, u32) {
        self.image.size
    }

    pub fn image(&self) -> ChatImageData {
        ChatImageData {
            mime: "image/png".into(),
            bytes: self.image.png().to_vec(),
        }
    }

    pub fn validate(&self, target: &Binding) -> Result<(), AppError> {
        adapter::check_dialog(target)?;
        if self.geometry != Geometry::read(target)? {
            return Err(refresh_frame());
        }
        Ok(())
    }

    fn point(&self, x: u16, y: u16) -> Result<POINT, AppError> {
        let (width, height) = self.size();
        let (x, y) = (u32::from(x), u32::from(y));
        if x >= width || y >= height {
            return Err(AppError::new(
                "desktop_frame",
                "坐标超出当前图像范围，请重新取得画面。",
            ));
        }
        let [left, top, _, _] = self.geometry.bounds;
        let (native_width, native_height) = self.image.native_size;
        Ok(POINT {
            x: left + (x * native_width / width) as i32,
            y: top + (y * native_height / height) as i32,
        })
    }

    pub fn verify_pixels(&self, target: &Arc<Binding>, x: u16, y: u16) -> Result<(), AppError> {
        self.point(x, y)?;
        self.validate(target)?;
        if !self.geometry.foreground {
            return Err(AppError::new(
                "desktop_control",
                "请从 Windows 任务栏切到已授权的窗口，再发消息继续按图点击。",
            ));
        }
        let latest = Self::capture(target)?;
        if self.geometry != latest.geometry || !self.image.same_area(&latest.image, x, y)? {
            return Err(refresh_frame());
        }
        Ok(())
    }

    pub fn click(
        &self,
        target: &Binding,
        x: u16,
        y: u16,
        dispatched: &Cell<bool>,
    ) -> Result<(), AppError> {
        self.validate(target)?;
        let physical = self.point(x, y)?;
        let hwnd = unsafe { WindowFromPhysicalPoint(physical) };
        let root = target.identity.hwnd();
        if hwnd.is_null() || unsafe { GetAncestor(hwnd, GA_ROOT) != root } {
            return Err(AppError::new(
                "desktop_frame",
                "点击位置被其他窗口遮挡，请在原窗口确认或重新观察。",
            ));
        }
        if !target.identity.matches(hwnd) {
            return Err(AppError::new(
                "desktop_frame",
                "点击位置不属于已授权窗口的内容。",
            ));
        }
        // 坐标来自物理帧，窗口消息需要接收控件自身 DPI 下的客户区坐标。
        let previous = unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd)) };
        if previous.is_null() {
            return Err(refresh_frame());
        }
        let mut point = physical;
        let mut client = RECT::default();
        let in_client = unsafe {
            SetLastError(0);
            PhysicalToLogicalPointForPerMonitorDPI(hwnd, &mut point) != 0
                && (MapWindowPoints(null_mut(), hwnd, &mut point, 1) != 0 || GetLastError() == 0)
                && GetClientRect(hwnd, &mut client) != 0
                && PtInRect(&client, point) != 0
        };
        unsafe { SetThreadDpiAwarenessContext(previous) };
        let coordinate = i16::try_from(point.x).ok().zip(i16::try_from(point.y).ok());
        let Some((x, y)) = coordinate.filter(|_| in_client) else {
            return Err(AppError::new(
                "desktop_frame",
                "点击位置须在已授权窗口的内容区。",
            ));
        };
        if !target.alive()
            || unsafe { GetForegroundWindow() } != root
            || unsafe { WindowFromPhysicalPoint(physical) } != hwnd
        {
            return Err(refresh_frame());
        }
        let position = (u32::from(x as u16) | (u32::from(y as u16) << 16)) as isize;
        // 动作只投递给已核实的前台窗口，系统指针无需移动。
        if unsafe { PostMessageW(hwnd, WM_LBUTTONDOWN, 1, position) } == 0 {
            return Err(AppError::new("desktop_control", "窗口未接收点击请求。"));
        }
        dispatched.set(true);
        if unsafe { PostMessageW(hwnd, WM_LBUTTONUP, 0, position) } == 0 {
            return Err(AppError::new(
                "desktop_control",
                "无法确认点击投递，请核对原窗口。",
            ));
        }
        Ok(())
    }
}
