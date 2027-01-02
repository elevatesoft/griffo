use std::collections::VecDeque;

use windows::{
    Win32::{
        Foundation::{E_FAIL, RPC_E_CHANGED_MODE},
        Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_PROPERTIES, ID2D1Bitmap, ID2D1RenderTarget,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::*,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::{Error, Result},
};

use super::flow::Illustration;

const MAX_BYTES: u32 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 12;
const MAX_SIDE: f32 = 1536.0;

type Key = ((usize, usize), u32, u32);

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<(Key, u32, Option<ID2D1Bitmap>)>,
    bytes: u32,
}

impl Cache {
    #[cfg(test)]
    pub(super) fn usage(&self) -> (usize, u32) {
        (self.entries.len(), self.bytes)
    }

    pub(super) fn get(
        &mut self,
        device: &ID2D1RenderTarget,
        picture: &Illustration,
        scale: f32,
    ) -> Option<ID2D1Bitmap> {
        let scale = scale.min(MAX_SIDE / picture.width.max(picture.height));
        let (w, h) = (
            pixels(picture.width * scale),
            pixels(picture.height * scale),
        );
        let key = (picture.picture.key(), w, h);
        if let Some(i) = self.entries.iter().position(|entry| entry.0 == key) {
            let entry = self.entries.remove(i)?;
            let bitmap = entry.2.clone();
            self.entries.push_back(entry);
            return bitmap;
        }
        let limit = 4 * w * h;
        while self.entries.len() == MAX_ENTRIES || self.bytes + limit > MAX_BYTES {
            if let Some((_, size, _)) = self.entries.pop_front() {
                self.bytes -= size;
            }
        }
        let bitmap = picture
            .picture
            .load()
            .and_then(|data| decode(device, &data, w, h).ok());
        let size = bitmap.as_ref().map_or(0, |image| {
            let size = unsafe { image.GetPixelSize() };
            size.width * size.height * 4
        });
        self.bytes += size;
        self.entries.push_back((key, size, bitmap.clone()));
        bitmap
    }
}

fn pixels(value: f32) -> u32 {
    value.ceil().clamp(1.0, MAX_SIDE) as u32
}

struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn decode(device: &ID2D1RenderTarget, data: &[u8], width: u32, height: u32) -> Result<ID2D1Bitmap> {
    let codec = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        &CLSID_WICPngDecoder
    } else if data.starts_with(b"\xff\xd8") {
        &CLSID_WICJpegDecoder
    } else {
        return Err(Error::from_hresult(E_FAIL));
    };
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init != RPC_E_CHANGED_MODE {
            init.ok()?;
        }
        let _apartment = Apartment(init.is_ok());
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(data)?;
        let decoder: IWICBitmapDecoder = CoCreateInstance(codec, None, CLSCTX_INPROC_SERVER)?;
        decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > 16_000_000 {
            return Err(Error::from_hresult(E_FAIL));
        }
        let convert = factory.CreateFormatConverter()?;
        let scaler = factory.CreateBitmapScaler()?;
        let scale = 1.0f32
            .min(width as f32 / w as f32)
            .min(height as f32 / h as f32);
        let source: &IWICBitmapSource = if scale < 1.0 {
            scaler.Initialize(
                &frame,
                (w as f32 * scale).floor().max(1.0) as u32,
                (h as f32 * scale).floor().max(1.0) as u32,
                WICBitmapInterpolationModeFant,
            )?;
            &scaler
        } else {
            &frame
        };
        convert.Initialize(
            source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        convert.GetSize(&mut w, &mut h)?;
        let stride = 4 * w;
        let mut pixels = vec![0; (stride * h) as usize];
        convert.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
        device.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(pixels.as_ptr().cast()),
            stride,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            },
        )
    }
}
