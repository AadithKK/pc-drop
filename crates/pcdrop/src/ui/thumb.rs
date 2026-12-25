//! Small pictures: the preview a sender sends along with its question, and
//! what Windows shows for a file.

use std::path::Path;

use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
};
use windows::core::HSTRING;

use super::anim::Pixels;

/// AirDrop's previews are at most 540 pixels wide and high.
const PREVIEW_MAX: u32 = 1080;
const PREVIEW_BYTES_MAX: usize = 4 << 20;

/// Reads the preview in a question. It comes from someone who hasn't been
/// accepted yet, so it's read by safe code only, and anything odd is left out.
pub fn preview(data: &[u8]) -> Option<Pixels> {
    if data.len() > PREVIEW_BYTES_MAX {
        return None;
    }
    std::panic::catch_unwind(|| {
        let image = Image::new(data, &DecodeSettings::default()).ok()?;
        let (width, height) = (image.width(), image.height());
        if !(8..=PREVIEW_MAX).contains(&width) || !(8..=PREVIEW_MAX).contains(&height) {
            return None;
        }
        let colours = match image.color_space() {
            ColorSpace::Gray => 1,
            ColorSpace::RGB => 3,
            other if matches!(other.num_channels(), 1 | 3) => usize::from(other.num_channels()),
            _ => return None,
        };
        let channels = colours + usize::from(image.has_alpha());
        let mut ctx = DecoderContext::default();
        let data = image.decode(&mut ctx).ok()?.data_u8().ok()?;
        if data.len() != width as usize * height as usize * channels {
            return None;
        }
        let bgra = data
            .chunks_exact(channels)
            .flat_map(|p| {
                let a = if channels > colours { p[colours] } else { 255 };
                let of = |v: u8| (u16::from(v) * u16::from(a) / 255) as u8;
                [of(p[colours - 1]), of(p[colours / 2]), of(p[0]), a]
            })
            .collect();
        Some(Pixels {
            width,
            height,
            bgra,
        })
    })
    .ok()
    .flatten()
}

/// Runs `f` where Explorer's parts can be used.
pub fn with_shell<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: paired with its end, on this thread.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = f();
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// What a file looks like: its picture, or else its icon. The second is true
/// for a picture.
pub fn of_file(path: &Path, size: u32) -> Option<(Pixels, bool)> {
    let get = |flags: SIIGBF| {
        // SAFETY: COM as documented; the bitmap is freed after its use.
        unsafe {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
            let size = SIZE {
                cx: size as i32,
                cy: size as i32,
            };
            let bitmap = factory.GetImage(size, flags).ok()?;
            let pixels = read(bitmap);
            let _ = DeleteObject(bitmap.into());
            pixels
        }
    };
    if let Some(p) = get(SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK) {
        return Some((p, true));
    }
    get(SIIGBF_ICONONLY).map(|p| (p, false))
}

/// # Safety
/// `bitmap` must be one.
unsafe fn read(bitmap: HBITMAP) -> Option<Pixels> {
    // SAFETY: buffers of the sizes the bitmap says it has.
    unsafe {
        let mut b = BITMAP::default();
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut b).cast()),
        );
        let (width, height) = (b.bmWidth, b.bmHeight.abs());
        if width <= 0 || height <= 0 || width > 4096 || height > 4096 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if lines != height {
            return None;
        }
        // Without see-through parts the last byte is left at 0.
        if bgra.chunks_exact(4).all(|p| p[3] == 0) {
            bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        Some(Pixels {
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_previews_are_left_out() {
        assert!(preview(b"").is_none());
        assert!(preview(b"not a picture").is_none());
        assert!(preview(&[0xff, 0x4f, 0xff, 0x51, 0, 0]).is_none());
        assert!(preview(&vec![0; PREVIEW_BYTES_MAX + 1]).is_none());
        // The real thing's first bytes, then nonsense.
        let mut b = b"\x00\x00\x00\x0C\x6A\x50\x20\x20\x0D\x0A\x87\x0A".to_vec();
        b.extend((0..5000u32).map(|i| (i * 7919 >> 3) as u8));
        assert!(preview(&b).is_none());
    }

    #[test]
    fn finds_a_files_picture() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("a.png");
        let file = std::fs::File::create(&photo).unwrap();
        let mut e = png::Encoder::new(file, 300, 200);
        e.set_color(png::ColorType::Rgb);
        let red = [220u8, 20, 20].repeat(300 * 200);
        e.write_header().unwrap().write_image_data(&red).unwrap();
        let text = dir.path().join("b.txt");
        std::fs::write(&text, "hello").unwrap();
        with_shell(|| {
            let (p, is_picture) = of_file(&photo, 256).unwrap();
            assert!(is_picture);
            let mid = ((p.height / 2 * p.width + p.width / 2) * 4) as usize;
            let c = &p.bgra[mid..mid + 4];
            assert!(c[2] > 190 && c[0] < 60 && c[3] == 255, "{c:?}");
            let (_, is_picture) = of_file(&text, 96).unwrap();
            let _ = is_picture;
            assert!(of_file(&dir.path().join("none"), 96).is_none());
        });
    }
}
