//! Direct2D + DirectWrite drawing into Composition surfaces. Only runs when content changes,
//! never per animation frame: the motion itself is done by DWM.

use std::mem::ManuallyDrop;

use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionGraphicsDevice, Compositor};
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorInterop};
use windows_core::{Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::media::Art;

pub const WHITE: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
pub const MUTED: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.64, g: 0.64, b: 0.68, a: 1.0 };
pub const DIM: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.42, g: 0.42, b: 0.46, a: 1.0 };
pub const TILE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.16, g: 0.16, b: 0.18, a: 1.0 };
const CLEAR: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

pub struct Fonts {
    pub time: IDWriteTextFormat,
    pub date: IDWriteTextFormat,
    pub title_small: IDWriteTextFormat,
    pub title: IDWriteTextFormat,
    pub sub: IDWriteTextFormat,
    pub big_time: IDWriteTextFormat,
    pub center_sub: IDWriteTextFormat,
    pub pct: IDWriteTextFormat,
    pub stat: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_r: IDWriteTextFormat,
    pub small_c: IDWriteTextFormat,
}

pub struct Icons {
    pub play: ID2D1PathGeometry1,
    pub next: ID2D1PathGeometry1,
    pub prev: ID2D1PathGeometry1,
    pub speaker: ID2D1PathGeometry1,
    pub wave_small: ID2D1PathGeometry1,
    pub wave_big: ID2D1PathGeometry1,
    pub bolt: ID2D1PathGeometry1,
    pub headband: ID2D1PathGeometry1,
    pub round: ID2D1StrokeStyle1,
}

pub struct Gfx {
    pub device: CompositionGraphicsDevice,
    pub fonts: Fonts,
    pub icons: Icons,
    factory: ID2D1Factory1,
    dw: IDWriteFactory,
    _d2d: ID2D1Device,
}

impl Gfx {
    pub fn new(compositor: &Compositor) -> Result<Self> {
        unsafe {
            // WARP (software) by default: we only redraw a few small surfaces when content changes, and
            // skipping the GPU driver saves ~40 MB and never wakes a discrete GPU. All motion still runs on
            // the GPU inside DWM. NOTCH_GPU=1 opts into a hardware device.
            let d3d = if std::env::var_os("NOTCH_GPU").is_some() {
                create_d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create_d3d(D3D_DRIVER_TYPE_WARP))?
            } else {
                create_d3d(D3D_DRIVER_TYPE_WARP).or_else(|_| create_d3d(D3D_DRIVER_TYPE_HARDWARE))?
            };
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = factory.CreateDevice(&dxgi)?;
            let device = compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&d2d)?;

            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = Fonts {
                time: text_format(&dw, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                date: text_format(&dw, 12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                title_small: text_format(&dw, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                title: text_format(&dw, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                sub: text_format(&dw, 12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                big_time: text_format(&dw, 34.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                center_sub: text_format(&dw, 12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                pct: text_format(&dw, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                stat: text_format(&dw, 25.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                small: text_format(&dw, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                small_r: text_format(&dw, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                small_c: text_format(&dw, 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            };

            // Icons live in a 24×24 box centred on (12, 12).
            let icons = Icons {
                play: polygon(&factory, &[(8.5, 5.5), (19.0, 12.0), (8.5, 18.5)])?,
                next: polygon(&factory, &[(4.5, 6.0), (14.5, 12.0), (4.5, 18.0)])?,
                prev: polygon(&factory, &[(19.5, 6.0), (9.5, 12.0), (19.5, 18.0)])?,
                speaker: polygon(&factory, &[(3.0, 9.5), (6.5, 9.5), (11.0, 5.5), (11.0, 18.5), (6.5, 14.5), (3.0, 14.5)])?,
                wave_small: arc(&factory, 11.5, 12.0, 4.0, 40.0)?,
                wave_big: arc(&factory, 11.5, 12.0, 8.0, 42.0)?,
                bolt: polygon(&factory, &[(13.0, 3.0), (6.0, 13.5), (11.0, 13.5), (10.0, 21.0), (18.0, 9.5), (12.5, 9.5)])?,
                headband: open_arc(&factory, (5.0, 15.0), (19.0, 15.0), 7.0)?,
                round: factory.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 1.0,
                        ..Default::default()
                    },
                    None,
                )?,
            };

            Ok(Self { device, fonts, icons, factory, dw, _d2d: d2d })
        }
    }

    /// Width of one line of text in DIPs.
    pub fn text_width(&self, s: &str, fmt: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            match self.dw.CreateTextLayout(&wide, fmt, 4096.0, 256.0).and_then(|l| l.GetMetrics(&mut m)) {
                Ok(()) => m.widthIncludingTrailingWhitespace,
                Err(_) => s.chars().count() as f32 * 7.0,
            }
        }
    }

    pub fn surface(&self, w: i32, h: i32) -> Result<CompositionDrawingSurface> {
        self.device.CreateDrawingSurface2(
            SizeInt32 { Width: w.max(1), Height: h.max(1) },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )
    }

    /// Copies premultiplied BGRA pixels 1:1 into a surface (no scaling, no filtering).
    pub fn upload(&self, surface: &CompositionDrawingSurface, w: u32, h: u32, pixels: &[u8]) -> Result<()> {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.Clear(Some(&CLEAR));
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let drawn = dc
                .CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(pixels.as_ptr() as *const _), w * 4, &props)
                .map(|bmp| dc.DrawBitmap(&bmp, None, 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None));
            interop.EndDraw()?;
            drawn
        }
    }

    /// A blurred rounded rect for a nine-grid shadow, rendered once on the CPU (analytic Gaussian edge).
    /// Returns the surface, the blur padding around the rect, and the nine-grid inset, all in pixels.
    pub fn soft_shadow(&self, sigma: f32, radius: f32, opacity: f32) -> Result<(CompositionDrawingSurface, f32, f32)> {
        let pad = (sigma * 3.0).ceil();
        let corner = (pad + radius).ceil();
        let size = (corner * 2.0) as u32 + 2;
        let half = size as f32 / 2.0;
        let inner = half - pad - radius;
        let mut px = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let (qx, qy) = ((x as f32 + 0.5 - half).abs() - inner, (y as f32 + 0.5 - half).abs() - inner);
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                let d = outside + qx.max(qy).min(0.0) - radius;
                let a = opacity * 0.5 * erfc(d / (sigma * std::f32::consts::SQRT_2));
                px[((y * size + x) * 4 + 3) as usize] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        let surface = self.surface(size as i32, size as i32)?;
        self.upload(&surface, size, size, &px)?;
        Ok((surface, pad, corner))
    }

    /// Clears the surface and hands the closure a context already scaled so it can draw in DIPs.
    pub fn draw<F>(&self, surface: &CompositionDrawingSurface, scale: f32, f: F) -> Result<()>
    where
        F: FnOnce(&Pen) -> Result<()>,
    {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            let base = Matrix3x2::scale(scale, scale) * Matrix3x2::translation(offset.x as f32, offset.y as f32);
            dc.SetTransform(&base);
            dc.Clear(Some(&CLEAR));
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let result = f(&Pen { dc: &dc, base, gfx: self });
            interop.EndDraw()?;
            result
        }
    }
}

/// A drawing session on one surface, in DIP coordinates.
pub struct Pen<'a> {
    dc: &'a ID2D1DeviceContext,
    base: Matrix3x2,
    gfx: &'a Gfx,
}

impl Pen<'_> {
    pub fn fonts(&self) -> &Fonts {
        &self.gfx.fonts
    }

    fn brush(&self, c: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&c, None) }
    }

    pub fn text(&self, s: &str, fmt: &IDWriteTextFormat, rect: (f32, f32, f32, f32), color: D2D1_COLOR_F) -> Result<()> {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let brush = self.brush(color)?;
        let r = D2D_RECT_F { left: rect.0, top: rect.1, right: rect.2, bottom: rect.3 };
        unsafe {
            self.dc.DrawText(&wide, fmt, &r, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }

    pub fn round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        unsafe { self.dc.FillRoundedRectangle(&rr(x, y, w, h, r), &brush) };
        Ok(())
    }

    /// Album art clipped to a rounded square. Falls back to a plain tile with a note when there is no art.
    pub fn art(&self, art: Option<&Art>, x: f32, y: f32, size: f32, r: f32) -> Result<()> {
        let Some(art) = art else {
            self.round_rect(x, y, size, size, r, TILE)?;
            let fmt = &self.gfx.fonts.center_sub;
            return self.text("\u{266A}", fmt, (x, y, x + size, y + size), MUTED);
        };
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = self.dc.CreateBitmap(
                D2D_SIZE_U { width: art.size, height: art.size },
                Some(art.pixels.as_ptr() as *const _),
                art.size * 4,
                &props,
            )?;
            let brush = self.dc.CreateBitmapBrush(
                &bmp,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                }),
                None,
            )?;
            let k = size / art.size as f32;
            brush.SetTransform(&(Matrix3x2::scale(k, k) * Matrix3x2::translation(x, y)));
            self.dc.FillRoundedRectangle(&rr(x, y, size, size, r), &brush);
        }
        Ok(())
    }

    /// Draws a 24-DIP icon centred at (cx, cy), scaled by `k`. Fill plus a round-joined stroke gives soft corners.
    pub fn icon(&self, geo: &ID2D1PathGeometry1, cx: f32, cy: f32, k: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        unsafe {
            let m = Matrix3x2::translation(-12.0, -12.0) * Matrix3x2::scale(k, k) * Matrix3x2::translation(cx, cy) * self.base;
            self.dc.SetTransform(&m);
            self.dc.FillGeometry(geo, &brush, None);
            self.dc.DrawGeometry(geo, &brush, 2.2, &self.gfx.icons.round);
            self.dc.SetTransform(&self.base);
        }
        Ok(())
    }

    /// Strokes an open 24-DIP icon path (sound waves) centred at (cx, cy).
    pub fn stroke(&self, geo: &ID2D1PathGeometry1, cx: f32, cy: f32, width: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        unsafe {
            self.dc.SetTransform(&(Matrix3x2::translation(cx - 12.0, cy - 12.0) * self.base));
            self.dc.DrawGeometry(geo, &brush, width, &self.gfx.icons.round);
            self.dc.SetTransform(&self.base);
        }
        Ok(())
    }

    pub fn round_rect_outline(&self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        unsafe { self.dc.DrawRoundedRectangle(&rr(x, y, w, h, r), &brush, width, &self.gfx.icons.round) };
        Ok(())
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        unsafe {
            self.dc.DrawLine(Vector2::new(x0, y0), Vector2::new(x1, y1), &brush, width, &self.gfx.icons.round);
        }
        Ok(())
    }

    /// Clips everything drawn until `pop_clip` to the rectangle.
    pub fn push_clip(&self, x: f32, y: f32, w: f32, h: f32) {
        let r = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        unsafe { self.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    pub fn pop_clip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() };
    }

    pub fn ring(&self, cx: f32, cy: f32, r: f32, width: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        let e = D2D1_ELLIPSE { point: Vector2::new(cx, cy), radiusX: r, radiusY: r };
        unsafe { self.dc.DrawEllipse(&e, &brush, width, None) };
        Ok(())
    }

    /// An arc opening upward around (cx, cy), `half_deg` either side of straight up (a Wi-Fi wave).
    pub fn arc_up(&self, cx: f32, cy: f32, r: f32, half_deg: f32, width: f32, color: D2D1_COLOR_F) -> Result<()> {
        let a = half_deg.to_radians();
        let (dx, dy) = (r * a.sin(), r * a.cos());
        unsafe {
            let g = self.gfx.factory.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(Vector2::new(cx - dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2::new(cx + dx, cy - dy),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.dc.DrawGeometry(&g, &self.brush(color)?, width, &self.gfx.icons.round);
        }
        Ok(())
    }

    pub fn dot(&self, cx: f32, cy: f32, r: f32, color: D2D1_COLOR_F) -> Result<()> {
        let brush = self.brush(color)?;
        let e = D2D1_ELLIPSE { point: Vector2::new(cx, cy), radiusX: r, radiusY: r };
        unsafe { self.dc.FillEllipse(&e, &brush) };
        Ok(())
    }

    /// A sparkline of 0..1 values in the box, newest at the right edge, `slots` samples wide:
    /// a soft area fill under a thin line.
    pub fn spark(&self, values: &[f32], slots: usize, rect: (f32, f32, f32, f32), color: D2D1_COLOR_F) -> Result<()> {
        let (x0, y0, x1, y1) = rect;
        // A faint floor shows the graph's full width while history is still filling in.
        self.line(x0, y1, x1, y1, 1.0, D2D1_COLOR_F { a: 0.12, ..WHITE })?;
        if values.len() < 2 {
            return Ok(());
        }
        let step = (x1 - x0) / (slots.max(2) - 1) as f32;
        let start = x1 - step * (values.len() - 1) as f32;
        let pt = |i: usize, v: f32| Vector2::new(start + step * i as f32, y1 - v.clamp(0.0, 1.0) * (y1 - y0));
        unsafe {
            let area = self.gfx.factory.CreatePathGeometry()?;
            let sink = area.Open()?;
            sink.BeginFigure(Vector2::new(start, y1), D2D1_FIGURE_BEGIN_FILLED);
            for (i, v) in values.iter().enumerate() {
                sink.AddLine(pt(i, *v));
            }
            sink.AddLine(Vector2::new(x1, y1));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            // Fades from the top of the graph down to nothing, so a flat line doesn't read as a solid block.
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { a: 0.34, ..color } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { a: 0.0, ..color } },
            ];
            // The plain render-target overload (the device-context one wants colour-space options we don't need).
            let stops = ID2D1RenderTarget::CreateGradientStopCollection(&**self.dc, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let fade = self.dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2::new(0.0, y0), endPoint: Vector2::new(0.0, y1) },
                None,
                &stops,
            )?;
            self.dc.FillGeometry(&area, &fade, None);

            let line = self.gfx.factory.CreatePathGeometry()?;
            let sink = line.Open()?;
            sink.BeginFigure(pt(0, values[0]), D2D1_FIGURE_BEGIN_HOLLOW);
            for (i, v) in values.iter().enumerate().skip(1) {
                sink.AddLine(pt(i, *v));
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.dc.DrawGeometry(&line, &self.brush(color)?, 1.5, &self.gfx.icons.round);
        }
        Ok(())
    }

    /// Premultiplied BGRA pixels, scaled to fit the square (x, y, size) and centred in it.
    pub fn image(&self, pixels: &[u8], w: u32, h: u32, x: f32, y: f32, size: f32) -> Result<()> {
        let k = size / w.max(h) as f32;
        let (dw, dh) = (w as f32 * k, h as f32 * k);
        let dest = D2D_RECT_F { left: x + (size - dw) / 2.0, top: y + (size - dh) / 2.0, right: x + (size + dw) / 2.0, bottom: y + (size + dh) / 2.0 };
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(pixels.as_ptr() as *const _), w * 4, &props)?;
            self.dc.DrawBitmap(&bmp, Some(&dest), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
        Ok(())
    }

    /// Skip icons get their bar drawn next to the triangle.
    pub fn bar(&self, cx: f32, cy: f32, k: f32, color: D2D1_COLOR_F) -> Result<()> {
        self.round_rect(cx - 1.4 * k, cy - 6.5 * k, 2.8 * k, 13.0 * k, 1.4 * k, color)
    }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

unsafe fn create_d3d(kind: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(windows_core::Error::empty)
}

unsafe fn text_format(
    dw: &IDWriteFactory,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR::from_raw(w!("").as_ptr()),
        )?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetTextAlignment(align)?;
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        f.SetTrimming(&trim, &sign)?;
        Ok(f)
    }
}

unsafe fn polygon(f: &ID2D1Factory1, pts: &[(f32, f32)]) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let g = f.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.BeginFigure(Vector2::new(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
        for p in &pts[1..] {
            sink.AddLine(Vector2::new(p.0, p.1));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(g)
    }
}

/// An open arc from `from` to `to`, bulging upwards (clockwise in y-down space).
unsafe fn open_arc(f: &ID2D1Factory1, from: (f32, f32), to: (f32, f32), r: f32) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let g = f.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.BeginFigure(Vector2::new(from.0, from.1), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(to.0, to.1),
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(g)
    }
}

/// An open arc on the right of (cx, cy), spanning ±`half_deg` from horizontal: a speaker sound wave.
unsafe fn arc(f: &ID2D1Factory1, cx: f32, cy: f32, r: f32, half_deg: f32) -> Result<ID2D1PathGeometry1> {
    let a = half_deg.to_radians();
    let (dx, dy) = (r * a.cos(), r * a.sin());
    unsafe {
        let g = f.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.BeginFigure(Vector2::new(cx + dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2::new(cx + dx, cy + dy),
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(g)
    }
}

/// Complementary error function (Abramowitz & Stegun 7.1.26), plenty for a shadow edge.
fn erfc(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let poly = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let erf = 1.0 - poly * (-x * x).exp();
    if x >= 0.0 { 1.0 - erf } else { 1.0 + erf }
}
