//! What the screen shows behind a window, for the glass to bend.
//!
//! Windows' own see-through effects only blur. This reads the screen itself,
//! on the graphics card, and leaves nothing of it anywhere: only the part
//! under the pop-up is copied, while it's up. The window has to be kept out
//! of what's read, or the glass would see itself:
//! [`super::window::Surface::hide_from_capture`].

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::core::{Error, Interface, Result};

use super::gfx::{Backdrop, Gpu, Rect};

/// Keeps the last picture instead of reading on, for the rehearsal's
/// screenshots.
pub static HOLD: AtomicBool = AtomicBool::new(false);

pub struct Behind {
    screen: IDXGIOutputDuplication,
    /// From the screen's corner.
    part: D3D11_BOX,
    backdrop: Backdrop,
    small: Small,
    seen: bool,
}

/// A tiny copy that the processor reads.
struct Small {
    texture: ID3D11Texture2D,
    level: u32,
    width: u32,
    height: u32,
    asked: bool,
    grey: Vec<f32>,
}

impl Behind {
    /// For the part `area` of the desktop, which has to be on one screen.
    pub fn new(gpu: &Gpu, area: (i32, i32, i32, i32)) -> Result<Behind> {
        let (left, top, right, bottom) = area;
        let (width, height) = ((right - left) as u32, (bottom - top) as u32);
        // SAFETY: COM calls as documented.
        unsafe {
            let mut n = 0;
            let (output, screen): (IDXGIOutput1, RECT) = loop {
                // Ends with an error when there are no more.
                let output = gpu.adapter.EnumOutputs(n)?;
                n += 1;
                let desc = output.GetDesc()?;
                let r = desc.DesktopCoordinates;
                if left >= r.left && top >= r.top && right <= r.right && bottom <= r.bottom {
                    let upright = [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED];
                    if !upright.contains(&desc.Rotation) {
                        return Err(Error::empty());
                    }
                    break (output.cast()?, r);
                }
            };
            let copies = output.DuplicateOutput(&gpu.d3d)?;
            let backdrop = gpu.backdrop(width, height, None)?;
            // About 30 across is plenty to tell light from dark.
            let level = (width / 30).max(1).ilog2().min(backdrop.levels - 1);
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            backdrop.texture.GetDesc(&mut desc);
            (desc.Width, desc.Height, desc.MipLevels) = (w, h, 1);
            desc.Usage = D3D11_USAGE_STAGING;
            (desc.BindFlags, desc.MiscFlags) = (0, 0);
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut texture = None;
            gpu.d3d.CreateTexture2D(&desc, None, Some(&mut texture))?;
            Ok(Behind {
                screen: copies,
                part: D3D11_BOX {
                    left: (left - screen.left) as u32,
                    top: (top - screen.top) as u32,
                    front: 0,
                    right: (right - screen.left) as u32,
                    bottom: (bottom - screen.top) as u32,
                    back: 1,
                },
                backdrop,
                small: Small {
                    texture: texture.expect("a texture"),
                    level,
                    width: w,
                    height: h,
                    asked: false,
                    grey: Vec::new(),
                },
                seen: false,
            })
        }
    }

    /// Takes in what changed on the screen since the last time. An error
    /// means starting over: the screen was locked, or changed its size.
    pub fn look(&mut self, gpu: &Gpu) -> Result<()> {
        if HOLD.load(Ordering::Relaxed) && self.seen {
            return Ok(());
        }
        // SAFETY: COM calls as documented; the part was checked to be on the
        // screen.
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut frame = None;
            match self.screen.AcquireNextFrame(0, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                Err(e) => return Err(e),
                Ok(()) => {
                    // Without a time only the mouse moved, or there's no
                    // picture yet.
                    if info.LastPresentTime != 0
                        && let Some(frame) = frame
                    {
                        let from: ID3D11Texture2D = frame.cast()?;
                        let to = &self.backdrop.texture;
                        gpu.context
                            .CopySubresourceRegion(to, 0, 0, 0, 0, &from, 0, Some(&self.part));
                        gpu.context.GenerateMips(&self.backdrop.view);
                        self.seen = true;
                        if !self.small.asked {
                            let small = &self.small;
                            gpu.context.CopySubresourceRegion(
                                &small.texture, 0, 0, 0, 0, to, small.level, None,
                            );
                            self.small.asked = true;
                        }
                    }
                    self.screen.ReleaseFrame()?;
                }
            }
        }
        self.small.read(gpu);
        Ok(())
    }

    /// What the glass takes, once there is something.
    pub fn backdrop(&self) -> Option<&Backdrop> {
        self.seen.then_some(&self.backdrop)
    }

    /// How light it is behind `r`, in pixels from the area's corner: 0 to 1.
    pub fn lightness(&self, r: Rect) -> Option<f32> {
        let s = &self.small;
        if s.grey.is_empty() {
            return None;
        }
        let size = (1u32 << s.level) as f32;
        let cell = |v: f32, max: u32| ((v / size).max(0.0) as u32).min(max - 1);
        let (mut sum, mut n) = (0.0, 0.0);
        for y in cell(r.y, s.height)..=cell(r.y + r.h, s.height) {
            for x in cell(r.x, s.width)..=cell(r.x + r.w, s.width) {
                sum += s.grey[(y * s.width + x) as usize];
                n += 1.0;
            }
        }
        Some(sum / n)
    }
}

impl Small {
    fn read(&mut self, gpu: &Gpu) {
        if !self.asked {
            return;
        }
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        // SAFETY: a copy in memory we may read, row by row.
        unsafe {
            let c = &gpu.context;
            // Not ready: at the next frame.
            if c.Map(&self.texture, 0, D3D11_MAP_READ, wait, Some(&mut map)).is_err() {
                return;
            }
            self.grey.clear();
            for y in 0..self.height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                let row = std::slice::from_raw_parts(row, self.width as usize * 4);
                self.grey.extend(row.chunks_exact(4).map(|p| {
                    let [b, g, r] = [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0);
                    0.2126 * r + 0.7152 * g + 0.0722 * b
                }));
            }
            c.Unmap(&self.texture, 0);
        }
        self.asked = false;
    }
}
