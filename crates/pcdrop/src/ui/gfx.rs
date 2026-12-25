//! Drawing: a shader for the glass, then shapes and text on top, into a
//! window or a picture.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_BRUSH_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap1, ID2D1BitmapBrush1,
    D2D1_BITMAP_BRUSH_PROPERTIES1, ID2D1Brush, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1SolidColorBrush, ID2D1StrokeStyle1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIEWPORT, D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
    ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

/// A colour, 0 to 1, not premultiplied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color(pub f32, pub f32, pub f32, pub f32);

impl Color {
    pub const fn hex(v: u32) -> Color {
        Color(
            (v >> 16 & 0xff) as f32 / 255.0,
            (v >> 8 & 0xff) as f32 / 255.0,
            (v & 0xff) as f32 / 255.0,
            1.0,
        )
    }
    pub fn alpha(self, a: f32) -> Color {
        Color(self.0, self.1, self.2, self.3 * a)
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Color(m(self.0, o.0), m(self.1, o.1), m(self.2, o.2), m(self.3, o.3))
    }
    pub fn luminance(self) -> f32 {
        let lin = |c: f32| c.powf(2.2);
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }
    pub fn vec(self) -> [f32; 4] {
        [self.0, self.1, self.2, self.3]
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.0,
            g: self.1,
            b: self.2,
            a: self.3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }
    pub fn moved(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

/// The lettering. Names and files can be in any script, which Segoe and what
/// Windows falls back to cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Text,
    Icon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    pub weight: i32,
    pub align: Align,
    /// Goes on to the next line rather than being cut with "…".
    pub wrap: bool,
}

impl Style {
    pub const fn new(face: Face, size: f32, weight: i32) -> Style {
        Style {
            face,
            size,
            weight,
            align: Align::Left,
            wrap: false,
        }
    }
    pub const fn center(mut self) -> Style {
        self.align = Align::Center;
        self
    }
    pub const fn right(mut self) -> Style {
        self.align = Align::Right;
        self
    }
    pub const fn wrap(mut self) -> Style {
        self.wrap = true;
        self
    }
}

/// What `glass.hlsl` takes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Glass {
    pub view: [f32; 4],
    pub body: [f32; 4],
    pub form: [f32; 4],
    pub look: [f32; 4],
}

/// What lies behind the glass, at every size down to a dot.
pub struct Backdrop {
    pub(super) texture: ID3D11Texture2D,
    pub(super) view: ID3D11ShaderResourceView,
    pub(super) levels: u32,
}

/// A picture ready to draw.
#[derive(Clone)]
pub struct Picture {
    bitmap: ID2D1Bitmap1,
    pub width: u32,
    pub height: u32,
}

/// The graphics card, and everything made once.
pub struct Gpu {
    pub(super) d3d: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) adapter: IDXGIAdapter,
    d2d: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    dxgi: IDXGIFactory2,
    compositor: IDCompositionDevice,
    screen: ID3D11VertexShader,
    glass: ID3D11PixelShader,
    uniforms: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle1,
    factory: ID2D1Factory1,
    formats: RefCell<HashMap<(Face, u32, i32, bool), IDWriteTextFormat>>,
    icons: HSTRING,
}

/// Something to draw into.
pub struct Target {
    view: Option<ID3D11RenderTargetView>,
    bitmap: Option<ID2D1Bitmap1>,
    chain: Option<IDXGISwapChain1>,
    texture: Option<ID3D11Texture2D>,
    _parts: Option<(IDCompositionTarget, IDCompositionVisual)>,
    pub width: u32,
    pub height: u32,
}

fn bitmap_properties(target: bool, chain: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: match (target, chain) {
            (true, true) => D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            (true, false) => D2D1_BITMAP_OPTIONS_TARGET,
            _ => D2D1_BITMAP_OPTIONS_NONE,
        },
        ..Default::default()
    }
}

impl Gpu {
    pub fn new() -> Result<Gpu> {
        Gpu::on(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Gpu::on(D3D_DRIVER_TYPE_WARP))
    }

    fn on(kind: D3D_DRIVER_TYPE) -> Result<Gpu> {
        // SAFETY: COM calls as documented, with buffers of the sizes given.
        unsafe {
            let (mut d3d, mut context) = (None, None);
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0]),
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                Some(&mut context),
            )?;
            let d3d: ID3D11Device = d3d.expect("a device");
            let context = context.expect("a context");
            let device: IDXGIDevice = d3d.cast()?;
            let adapter = device.GetAdapter()?;
            let dxgi: IDXGIFactory2 = adapter.GetParent()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = factory
                .CreateDevice(&device)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // Letters with coloured fringes need a solid background.
            d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            d2d.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let (mut screen, mut glass) = (None, None);
            d3d.CreateVertexShader(include_bytes!("../../shaders/screen.cso"), None, Some(&mut screen))?;
            d3d.CreatePixelShader(include_bytes!("../../shaders/glass.cso"), None, Some(&mut glass))?;
            let mut uniforms = None;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Glass>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            d3d.CreateBuffer(&desc, None, Some(&mut uniforms))?;
            let mut sampler = None;
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            d3d.CreateSamplerState(&desc, Some(&mut sampler))?;

            let brush = d2d.CreateSolidColorBrush(
                &Color::hex(0).d2d(),
                Some(&D2D1_BRUSH_PROPERTIES {
                    opacity: 1.0,
                    transform: Matrix3x2::identity(),
                }),
            )?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;

            // Windows 11's icons, or Windows 10's.
            let mut fonts = None;
            dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let (mut at, mut there) = (0, false.into());
            if let Some(fonts) = &fonts {
                fonts.FindFamilyName(w!("Segoe Fluent Icons"), &mut at, &mut there)?;
            }
            let icons = if there.as_bool() {
                "Segoe Fluent Icons"
            } else {
                "Segoe MDL2 Assets"
            };
            Ok(Gpu {
                compositor: DCompositionCreateDevice(&device)?,
                d3d,
                context,
                adapter,
                d2d,
                dwrite,
                dxgi,
                screen: screen.expect("a shader"),
                glass: glass.expect("a shader"),
                uniforms: uniforms.expect("a buffer"),
                sampler: sampler.expect("a sampler"),
                brush,
                round,
                factory,
                formats: RefCell::default(),
                icons: icons.into(),
            })
        }
    }

    /// The device is gone, and everything with it: the graphics driver was
    /// updated or crashed.
    pub fn is_lost(&self) -> bool {
        // SAFETY: only asks.
        unsafe { self.d3d.GetDeviceRemovedReason() }.is_err()
    }

    /// A window's surface, see-through where nothing is drawn.
    pub fn window(&self, window: isize, width: u32, height: u32) -> Result<Target> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: COM calls as documented, for one of our own windows.
        unsafe {
            let chain = self.dxgi.CreateSwapChainForComposition(&self.d3d, &desc, None)?;
            let target = self
                .compositor
                .CreateTargetForHwnd(HWND(window as *mut _), true)?;
            let visual = self.compositor.CreateVisual()?;
            visual.SetContent(&chain)?;
            target.SetRoot(&visual)?;
            self.compositor.Commit()?;
            let mut t = Target {
                view: None,
                bitmap: None,
                chain: Some(chain),
                texture: None,
                _parts: Some((target, visual)),
                width: desc.Width,
                height: desc.Height,
            };
            self.attach(&mut t)?;
            Ok(t)
        }
    }

    pub fn resize(&self, t: &mut Target, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (t.width, t.height) == (width, height) {
            return Ok(());
        }
        // SAFETY: nothing refers to the old buffers any more.
        unsafe {
            self.d2d.SetTarget(None);
            self.context.OMSetRenderTargets(None, None);
            (t.view, t.bitmap) = (None, None);
            self.context.Flush();
            if let Some(chain) = &t.chain {
                chain.ResizeBuffers(
                    0,
                    width,
                    height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
            }
        }
        (t.width, t.height) = (width, height);
        self.attach(t)
    }

    fn attach(&self, t: &mut Target) -> Result<()> {
        // SAFETY: COM calls as documented.
        unsafe {
            let texture: ID3D11Texture2D = match (&t.chain, &t.texture) {
                (Some(chain), _) => chain.GetBuffer(0)?,
                (None, Some(texture)) => texture.clone(),
                _ => unreachable!("a target has one or the other"),
            };
            self.d3d
                .CreateRenderTargetView(&texture, None, Some(&mut t.view))?;
            let surface: IDXGISurface = texture.cast()?;
            t.bitmap = Some(self.d2d.CreateBitmapFromDxgiSurface(
                &surface,
                Some(&bitmap_properties(true, t.chain.is_some())),
            )?);
        }
        Ok(())
    }

    /// A picture to draw into, for checking how things look.
    pub fn offscreen(&self, width: u32, height: u32) -> Result<Target> {
        let texture = self.texture(width, height, false, None)?;
        let mut t = Target {
            view: None,
            bitmap: None,
            chain: None,
            texture: Some(texture),
            _parts: None,
            width,
            height,
        };
        self.attach(&mut t)?;
        Ok(t)
    }

    /// `whole` adds smaller copies, the whole way down.
    fn texture(
        &self,
        width: u32,
        height: u32,
        whole: bool,
        pixels: Option<&[u8]>,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: if whole { 0 } else { 1 },
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            MiscFlags: if whole {
                D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32
            } else {
                0
            },
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: the pixels are checked to be all there.
        unsafe {
            self.d3d
                .CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.expect("a texture");
            if let Some(p) = pixels {
                assert_eq!(p.len(), width as usize * height as usize * 4);
                self.context
                    .UpdateSubresource(&texture, 0, None, p.as_ptr().cast(), width * 4, 0);
            }
            Ok(texture)
        }
    }

    /// Something for the glass to lie on, empty or with pixels as
    /// [`Gpu::picture`] takes them.
    pub fn backdrop(&self, width: u32, height: u32, bgra: Option<&[u8]>) -> Result<Backdrop> {
        let texture = self.texture(width, height, true, bgra)?;
        // SAFETY: COM calls as documented.
        unsafe {
            let mut view = None;
            self.d3d
                .CreateShaderResourceView(&texture, None, Some(&mut view))?;
            let view = view.expect("a view");
            self.context.GenerateMips(&view);
            Ok(Backdrop {
                texture,
                view,
                levels: width.max(height).ilog2() + 1,
            })
        }
    }

    /// Takes a picture's pixels: blue, green, red and premultiplied alpha.
    pub fn picture(&self, width: u32, height: u32, bgra: &[u8]) -> Result<Picture> {
        assert_eq!(bgra.len(), width as usize * height as usize * 4);
        // SAFETY: COM calls as documented; the pixels were checked above.
        unsafe {
            let bitmap = self.d2d.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(bgra.as_ptr().cast()),
                width * 4,
                &bitmap_properties(false, false),
            )?;
            Ok(Picture {
                bitmap,
                width,
                height,
            })
        }
    }

    /// Draws one frame: the glass, then what `draw` adds.
    pub fn frame(
        &self,
        target: &Target,
        glass: &Glass,
        behind: Option<&Backdrop>,
        scale: f32,
        draw: impl FnOnce(&Canvas),
    ) -> Result<()> {
        // SAFETY: plain numbers, and COM calls as documented.
        unsafe {
            let c = &self.context;
            c.UpdateSubresource(&self.uniforms, 0, None, std::ptr::from_ref(glass).cast(), 0, 0);
            c.OMSetRenderTargets(Some(std::slice::from_ref(&target.view)), None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: target.width as f32,
                Height: target.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.screen, None);
            c.GSSetShader(None, None);
            c.PSSetShader(&self.glass, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.uniforms.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[behind.map(|b| b.view.clone())]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);

            match &target.bitmap {
                Some(b) => self.d2d.SetTarget(b),
                None => self.d2d.SetTarget(None),
            }
            self.d2d.BeginDraw();
            self.d2d.SetTransform(&Matrix3x2::scale(scale, scale));
            draw(&Canvas { gpu: self, scale });
            self.d2d.SetTransform(&Matrix3x2::identity());
            let result = self.d2d.EndDraw(None, None);
            self.d2d.SetTarget(None);
            result?;
            if let Some(chain) = &target.chain {
                chain.Present(0, DXGI_PRESENT(0)).ok()?;
            }
        }
        Ok(())
    }

    /// An offscreen target's pixels, as [`Gpu::picture`] takes them.
    pub fn read(&self, target: &Target) -> Result<Vec<u8>> {
        let texture = target.texture.as_ref().expect("an offscreen target");
        // SAFETY: a copy in memory we may read, row by row.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut copy = None;
            self.d3d.CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy = copy.expect("a texture");
            self.context.CopyResource(&copy, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = target.width as usize * 4;
            let mut out = Vec::with_capacity(row * target.height as usize);
            for y in 0..target.height as usize {
                let from = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                out.extend(std::slice::from_raw_parts(from, row));
            }
            self.context.Unmap(&copy, 0);
            Ok(out)
        }
    }

    fn format(&self, s: Style) -> Result<IDWriteTextFormat> {
        let key = (s.face, s.size.to_bits(), s.weight, s.wrap);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        let family = match s.face {
            Face::Text => &HSTRING::from("Segoe UI Variable Text"),
            Face::Icon => &self.icons,
        };
        // SAFETY: COM calls as documented.
        let format = unsafe {
            let f = self.dwrite.CreateTextFormat(
                family,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT(s.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                s.size,
                w!(""),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if s.wrap {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            f.SetTrimming(&trimming, &sign)?;
            f
        };
        self.formats.borrow_mut().insert(key, format.clone());
        Ok(format)
    }

    fn layout(&self, text: &str, s: Style, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let format = self.format(s)?;
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: COM calls as documented.
        unsafe {
            let l = self
                .dwrite
                .CreateTextLayout(&text, &format, w.max(1.0), h.max(1.0))?;
            l.SetTextAlignment(match s.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            Ok(l)
        }
    }

    /// How wide and high text comes out, within `width`.
    pub fn measure(&self, text: &str, s: Style, width: f32) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(l) = self.layout(text, s, width, 4000.0) {
            // SAFETY: a structure for it to fill in.
            let _ = unsafe { l.GetMetrics(&mut m) };
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }
}

/// Draws on top of the glass, in units of 1/96 inch. What can't be drawn is
/// left out.
pub struct Canvas<'a> {
    gpu: &'a Gpu,
    pub scale: f32,
}

impl Canvas<'_> {
    fn brush(&self, c: Color) -> &ID2D1Brush {
        // SAFETY: COM calls as documented.
        unsafe { self.gpu.brush.SetColor(&c.d2d()) };
        &self.gpu.brush
    }

    pub fn text(&self, text: &str, r: Rect, s: Style, c: Color) {
        if c.3 <= 0.003 || text.is_empty() {
            return;
        }
        if let Ok(l) = self.gpu.layout(text, s, r.w, r.h) {
            // SAFETY: COM calls as documented.
            unsafe {
                self.gpu.d2d.DrawTextLayout(
                    Vector2 { X: r.x, Y: r.y },
                    &l,
                    self.brush(c),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                )
            };
        }
    }

    pub fn measure(&self, text: &str, s: Style) -> f32 {
        self.gpu.measure(text, s, 4000.0).0
    }

    /// How high text gets when it wraps at `width`.
    pub fn height(&self, text: &str, s: Style, width: f32) -> f32 {
        self.gpu.measure(text, s, width).1
    }

    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        let shape = D2D1_ROUNDED_RECT {
            rect: r.d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: COM calls as documented.
        unsafe { self.gpu.d2d.FillRoundedRectangle(&shape, self.brush(c)) };
    }

    pub fn outline(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let shape = D2D1_ROUNDED_RECT {
            rect: r.d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: COM calls as documented.
        unsafe {
            self.gpu
                .d2d
                .DrawRoundedRectangle(&shape, self.brush(c), width, None)
        };
    }

    pub fn ellipse(&self, x: f32, y: f32, rx: f32, ry: f32, c: Color) {
        let shape = D2D1_ELLIPSE {
            point: Vector2 { X: x, Y: y },
            radiusX: rx,
            radiusY: ry,
        };
        // SAFETY: COM calls as documented.
        unsafe { self.gpu.d2d.FillEllipse(&shape, self.brush(c)) };
    }

    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: Color) {
        let v = |p: (f32, f32)| Vector2 { X: p.0, Y: p.1 };
        // SAFETY: COM calls as documented.
        unsafe {
            self.gpu
                .d2d
                .DrawLine(v(a), v(b), self.brush(c), width, &self.gpu.round)
        };
    }

    /// Draws a picture to cover `r`, cutting off what doesn't fit.
    pub fn picture(&self, p: &Picture, r: Rect, radius: f32, opacity: f32) {
        let (w, h) = (p.width as f32, p.height as f32);
        let zoom = (r.w / w).max(r.h / h);
        let place = Matrix3x2 {
            M11: zoom,
            M12: 0.0,
            M21: 0.0,
            M22: zoom,
            M31: r.x + (r.w - w * zoom) / 2.0,
            M32: r.y + (r.h - h * zoom) / 2.0,
        };
        let shape = D2D1_ROUNDED_RECT {
            rect: r.d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: COM calls as documented.
        unsafe {
            let brush: Result<ID2D1BitmapBrush1> = self.gpu.d2d.CreateBitmapBrush(
                &p.bitmap,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                }),
                Some(&D2D1_BRUSH_PROPERTIES {
                    opacity,
                    transform: place,
                }),
            );
            if let Ok(brush) = brush {
                self.gpu.d2d.FillRoundedRectangle(&shape, &brush);
            }
        }
    }

    /// Runs `draw` made `size` times as large around a point.
    pub fn zoomed(&self, size: f32, x: f32, y: f32, draw: impl FnOnce()) {
        let zoom = Matrix3x2 {
            M11: size,
            M12: 0.0,
            M21: 0.0,
            M22: size,
            M31: x - x * size,
            M32: y - y * size,
        };
        let scale = Matrix3x2::scale(self.scale, self.scale);
        // SAFETY: COM calls as documented.
        unsafe {
            self.gpu.d2d.SetTransform(&(zoom * scale));
            draw();
            self.gpu.d2d.SetTransform(&scale);
        }
    }

    /// Part of a circle, clockwise from the top: `part` is 0 to 1.
    pub fn arc(&self, x: f32, y: f32, r: f32, part: f32, width: f32, c: Color) {
        if part <= 0.001 {
            return;
        }
        let (s, k) = (part.min(0.9995) * std::f32::consts::TAU).sin_cos();
        // SAFETY: COM calls as documented.
        let _ = unsafe {
            (|| -> Result<()> {
                let path = self.gpu.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(Vector2 { X: x, Y: y - r }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: Vector2 { X: x + r * s, Y: y - r * k },
                    size: D2D_SIZE_F { width: r, height: r },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: if part > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                sink.Close()?;
                let round = &self.gpu.round;
                self.gpu.d2d.DrawGeometry(&path, self.brush(c), width, round);
                Ok(())
            })()
        };
    }

    /// Runs `draw`, showing only what falls in `r`.
    pub fn clipped(&self, r: Rect, draw: impl FnOnce()) {
        // SAFETY: a push and its pop.
        unsafe {
            self.gpu
                .d2d
                .PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            draw();
            self.gpu.d2d.PopAxisAlignedClip();
        }
    }
}
