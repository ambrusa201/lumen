//! Image decoding via Windows built-in GDI+ (`gdiplus.dll` + `ole32.dll`).
//! Zero third-party Rust image crates — supports PNG/JPEG/GIF/BMP/TIFF/ICO.
//! GDI+ is loaded lazily on first image decode, so text-only pages use 0 KB extra RAM.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, HALFTONE, HBITMAP, HDC,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

#[repr(C)]
struct GdiplusStartupInput {
    gdiplus_version: u32,
    debug_event_callback: *mut c_void,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

type FnGdiplusStartup = unsafe extern "system" fn(
    *mut usize,
    *const GdiplusStartupInput,
    *mut c_void,
) -> i32;
type FnCreateBitmapFromStream = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
type FnGetImageWidth = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
type FnGetImageHeight = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
type FnCreateHBitmapFromBitmap =
    unsafe extern "system" fn(*mut c_void, *mut HBITMAP, u32) -> i32;
type FnDisposeImage = unsafe extern "system" fn(*mut c_void) -> i32;
type FnCreateStreamOnHGlobal =
    unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32;

struct GdiPlusApi {
    create_bitmap_from_stream: FnCreateBitmapFromStream,
    get_width: FnGetImageWidth,
    get_height: FnGetImageHeight,
    create_hbitmap: FnCreateHBitmapFromBitmap,
    dispose_image: FnDisposeImage,
    create_stream: FnCreateStreamOnHGlobal,
}

unsafe impl Send for GdiPlusApi {}
unsafe impl Sync for GdiPlusApi {}

static API: OnceLock<Option<GdiPlusApi>> = OnceLock::new();

fn api() -> Option<&'static GdiPlusApi> {
    API.get_or_init(|| unsafe {
        let gdi_name: Vec<u16> = "gdiplus.dll\0".encode_utf16().collect();
        let ole_name: Vec<u16> = "ole32.dll\0".encode_utf16().collect();
        let h_gdi = LoadLibraryW(gdi_name.as_ptr());
        let h_ole = LoadLibraryW(ole_name.as_ptr());
        if h_gdi.is_null() || h_ole.is_null() {
            return None;
        }
        macro_rules! load {
            ($h:expr, $sym:literal, $ty:ty) => {{
                let p = GetProcAddress($h, concat!($sym, "\0").as_ptr())?;
                std::mem::transmute::<_, $ty>(p)
            }};
        }
        let startup: FnGdiplusStartup = load!(h_gdi, "GdiplusStartup", FnGdiplusStartup);
        let create_bitmap_from_stream = load!(
            h_gdi,
            "GdipCreateBitmapFromStream",
            FnCreateBitmapFromStream
        );
        let get_width = load!(h_gdi, "GdipGetImageWidth", FnGetImageWidth);
        let get_height = load!(h_gdi, "GdipGetImageHeight", FnGetImageHeight);
        let create_hbitmap = load!(
            h_gdi,
            "GdipCreateHBITMAPFromBitmap",
            FnCreateHBitmapFromBitmap
        );
        let dispose_image = load!(h_gdi, "GdipDisposeImage", FnDisposeImage);
        let create_stream = load!(h_ole, "CreateStreamOnHGlobal", FnCreateStreamOnHGlobal);

        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: std::ptr::null_mut(),
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        if startup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        Some(GdiPlusApi {
            create_bitmap_from_stream,
            get_width,
            get_height,
            create_hbitmap,
            dispose_image,
            create_stream,
        })
    })
    .as_ref()
}

/// Calls COM `IUnknown::Release` via the `IStream` vtable (slot 2).
unsafe fn release_com(stream: *mut c_void) {
    if stream.is_null() {
        return;
    }
    unsafe {
        let vtbl = *(stream as *const *const *const c_void);
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        release(stream);
    }
}

/// Decoded, scaled Win32 `HBITMAP` with RAII cleanup.
pub struct DecodedImage {
    pub hbitmap: HBITMAP,
    pub width: i32,
    pub height: i32,
}

impl Drop for DecodedImage {
    fn drop(&mut self) {
        if !self.hbitmap.is_null() {
            unsafe {
                DeleteObject(self.hbitmap as *mut c_void);
            }
            self.hbitmap = std::ptr::null_mut();
        }
    }
}

/// Decodes an in-memory image (PNG/JPEG/GIF/BMP/TIFF/ICO) into an `HBITMAP`
/// capped at `max_w x max_h` to bound RAM usage on oversized assets.
/// `bg_argb`: background fill color for transparent PNGs (`0xFFRRGGBB`).
pub fn decode_to_bitmap(
    bytes: &[u8],
    max_w: i32,
    max_h: i32,
    bg_argb: u32,
) -> Option<DecodedImage> {
    if bytes.len() < 16 {
        return None;
    }
    let api = api()?;
    unsafe {
        let hglob = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if hglob.is_null() {
            return None;
        }
        let ptr = GlobalLock(hglob) as *mut u8;
        if ptr.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        GlobalUnlock(hglob);

        let mut stream: *mut c_void = std::ptr::null_mut();
        // fDeleteOnRelease = 1 -> COM stream owns and frees the HGLOBAL
        if (api.create_stream)(hglob, 1, &mut stream) != 0 || stream.is_null() {
            return None;
        }

        let mut gp_bmp: *mut c_void = std::ptr::null_mut();
        let st = (api.create_bitmap_from_stream)(stream, &mut gp_bmp);
        release_com(stream);
        if st != 0 || gp_bmp.is_null() {
            return None;
        }

        let mut w: u32 = 0;
        let mut h: u32 = 0;
        (api.get_width)(gp_bmp, &mut w);
        (api.get_height)(gp_bmp, &mut h);
        if w == 0 || h == 0 || w > 12000 || h > 12000 {
            (api.dispose_image)(gp_bmp);
            return None;
        }

        let mut raw_hbmp: HBITMAP = std::ptr::null_mut();
        let ok = (api.create_hbitmap)(gp_bmp, &mut raw_hbmp, bg_argb);
        (api.dispose_image)(gp_bmp);
        if ok != 0 || raw_hbmp.is_null() {
            return None;
        }

        let (sw, sh) = (w as i32, h as i32);
        // Proportional downscale when larger than target bounds
        let mut dw = sw;
        let mut dh = sh;
        if dw > max_w {
            dh = (dh as i64 * max_w as i64 / dw as i64).max(1) as i32;
            dw = max_w;
        }
        if dh > max_h {
            dw = (dw as i64 * max_h as i64 / dh as i64).max(1) as i32;
            dh = max_h;
        }

        if dw == sw && dh == sh {
            return Some(DecodedImage {
                hbitmap: raw_hbmp,
                width: dw,
                height: dh,
            });
        }

        // GDI HALFTONE downscale to a compact target bitmap, then drop the raw bitmap
        let screen = GetDC(std::ptr::null_mut());
        let src_dc = CreateCompatibleDC(screen);
        let dst_dc = CreateCompatibleDC(screen);
        let small = CreateCompatibleBitmap(screen, dw, dh);
        ReleaseDC(std::ptr::null_mut(), screen);
        if src_dc.is_null() || dst_dc.is_null() || small.is_null() {
            if !src_dc.is_null() {
                DeleteDC(src_dc);
            }
            if !dst_dc.is_null() {
                DeleteDC(dst_dc);
            }
            if !small.is_null() {
                DeleteObject(small as *mut c_void);
            }
            return Some(DecodedImage {
                hbitmap: raw_hbmp,
                width: sw,
                height: sh,
            });
        }
        let old_src = SelectObject(src_dc, raw_hbmp as *mut c_void);
        let old_dst = SelectObject(dst_dc, small as *mut c_void);
        SetStretchBltMode(dst_dc, HALFTONE as i32);
        SetBrushOrgEx(dst_dc, 0, 0, std::ptr::null_mut());
        StretchBlt(dst_dc, 0, 0, dw, dh, src_dc, 0, 0, sw, sh, SRCCOPY);
        SelectObject(src_dc, old_src);
        SelectObject(dst_dc, old_dst);
        DeleteDC(src_dc);
        DeleteDC(dst_dc);
        DeleteObject(raw_hbmp as *mut c_void);

        Some(DecodedImage {
            hbitmap: small,
            width: dw,
            height: dh,
        })
    }
}

/// Draws a decoded image onto the destination DC at `(x, y)`.
pub unsafe fn draw_bitmap(hdc: HDC, img: &DecodedImage, x: i32, y: i32, draw_w: i32, draw_h: i32) {
    if img.hbitmap.is_null() || draw_w <= 0 || draw_h <= 0 {
        return;
    }
    unsafe {
        let mem_dc = CreateCompatibleDC(hdc);
        if mem_dc.is_null() {
            return;
        }
        let old = SelectObject(mem_dc, img.hbitmap as *mut c_void);
        if draw_w == img.width && draw_h == img.height {
            BitBlt(hdc, x, y, draw_w, draw_h, mem_dc, 0, 0, SRCCOPY);
        } else {
            SetStretchBltMode(hdc, HALFTONE as i32);
            StretchBlt(
                hdc,
                x,
                y,
                draw_w,
                draw_h,
                mem_dc,
                0,
                0,
                img.width,
                img.height,
                SRCCOPY,
            );
        }
        SelectObject(mem_dc, old);
        DeleteDC(mem_dc);
    }
}
