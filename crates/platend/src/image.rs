//! In-memory scan images: line conversion, PNG/JPEG encoding and the downscaled live view.

use anyhow::{bail, Context, Result};
use std::path::Path;

/// 8-bit gray (1 channel) or RGB (3 channels), rows packed without padding.
#[derive(Debug, Clone)]
pub struct RawImage {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub data: Vec<u8>,
}

/// Convert one SANE line (`depth` 1, 8 or 16 bits per sample, `samples` = pixels × channels in
/// the frame) to 8-bit samples. 16-bit samples are in host byte order (SANE standard); for
/// 1-bit lineart a set bit is black.
pub fn convert_line(line: &[u8], depth: i32, samples: usize, out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    match depth {
        8 => {
            let src = line.get(..samples).context("short line")?;
            out.extend_from_slice(src);
        }
        16 => {
            let src = line.get(..samples * 2).context("short line")?;
            out.extend(
                src.chunks_exact(2)
                    .map(|c| (u16::from_ne_bytes([c[0], c[1]]) >> 8) as u8),
            );
        }
        1 => {
            let src = line.get(..samples.div_ceil(8)).context("short line")?;
            out.extend((0..samples).map(|i| {
                if src[i / 8] & (0x80 >> (i % 8)) != 0 {
                    0
                } else {
                    255
                }
            }));
        }
        d => bail!("unsupported bit depth {d}"),
    }
    Ok(())
}

/// Write a PNG losslessly (fast compression), with the resolution in the pHYs chunk, via a temp
/// file + fsync + rename so a crash never leaves a half-written image.
pub fn write_png(path: &Path, img: &RawImage, dpi: u32) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", crate::store::new_id()));
    let res = (|| -> Result<()> {
        let f = std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
        let mut enc = png::Encoder::new(&mut w, img.width, img.height);
        enc.set_color(if img.channels == 3 {
            png::ColorType::Rgb
        } else {
            png::ColorType::Grayscale
        });
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let ppm = (dpi as f64 / 0.0254).round() as u32;
        enc.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
        let mut wr = enc.write_header()?;
        wr.write_image_data(&img.data)?;
        wr.finish()?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = res {
        std::fs::remove_file(&tmp).ok();
        return Err(e);
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        std::fs::remove_file(&tmp).ok();
    })?;
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all().ok();
        }
    }
    Ok(())
}

pub fn encode_jpeg(
    width: u32,
    height: u32,
    channels: u8,
    data: &[u8],
    quality: u8,
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || width > 65535 || height > 65535 {
        bail!("image size {width}x{height} not encodable as JPEG");
    }
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    let ct = if channels == 3 {
        jpeg_encoder::ColorType::Rgb
    } else {
        jpeg_encoder::ColorType::Luma
    };
    enc.encode(data, width as u16, height as u16, ct)?;
    Ok(out)
}

/// Box-filtered, integer-factor downscale that grows row by row while a scan comes in.
pub struct LiveView {
    factor: usize,
    src_width: usize,
    channels: usize,
    pub width: u32,
    pub rows: u32,
    data: Vec<u8>,
}

impl LiveView {
    /// `max_width`: the live image is at most this wide.
    pub fn new(src_width: u32, channels: u8, max_width: u32) -> LiveView {
        let factor = (src_width as usize)
            .div_ceil(max_width.max(1) as usize)
            .max(1);
        LiveView {
            factor,
            src_width: src_width as usize,
            channels: channels as usize,
            width: (src_width as usize / factor).max(1) as u32,
            rows: 0,
            data: Vec::new(),
        }
    }

    /// Add output rows for every complete block of `factor` source rows in `src`
    /// (packed rows of `src_width × channels`, `src_rows` of them valid).
    pub fn update(&mut self, src: &[u8], src_rows: usize) {
        let f = self.factor;
        let ch = self.channels;
        let stride = self.src_width * ch;
        let w = self.width as usize;
        let n = (f * f) as u32;
        while (self.rows as usize + 1) * f <= src_rows {
            let y0 = self.rows as usize * f;
            let mut acc = vec![0u32; w * ch];
            for y in y0..y0 + f {
                let row = &src[y * stride..(y + 1) * stride];
                for (x, a) in acc.chunks_exact_mut(ch).enumerate() {
                    let base = x * f * ch;
                    for dx in 0..f {
                        let p = &row[base + dx * ch..base + dx * ch + ch];
                        for c in 0..ch {
                            a[c] += p[c] as u32;
                        }
                    }
                }
            }
            self.data.extend(acc.iter().map(|&s| (s / n) as u8));
            self.rows += 1;
        }
    }

    pub fn into_image(self) -> RawImage {
        RawImage {
            width: self.width,
            height: self.rows,
            channels: self.channels as u8,
            data: self.data,
        }
    }

    pub fn jpeg(&self) -> Option<Vec<u8>> {
        if self.rows == 0 {
            return None;
        }
        encode_jpeg(self.width, self.rows, self.channels as u8, &self.data, 75).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_depths() {
        let mut out = Vec::new();
        convert_line(&[1, 2, 3, 99], 8, 3, &mut out).unwrap();
        assert_eq!(out, [1, 2, 3]);
        let v: Vec<u8> = [0xffffu16, 0x8000, 0x00ff]
            .iter()
            .flat_map(|s| s.to_ne_bytes())
            .collect();
        convert_line(&v, 16, 3, &mut out).unwrap();
        assert_eq!(out, [255, 128, 0]);
        convert_line(&[0b1010_0000], 1, 3, &mut out).unwrap();
        assert_eq!(out, [0, 255, 0]);
        assert!(convert_line(&[1], 8, 3, &mut out).is_err());
        assert!(convert_line(&[1], 4, 1, &mut out).is_err());
    }

    #[test]
    fn live_view_grows() {
        // 10x5 RGB, max width 4 -> factor 3, width 3
        let mut lv = LiveView::new(10, 3, 4);
        assert_eq!(lv.width, 3);
        let src = vec![90u8; 10 * 3 * 5];
        lv.update(&src, 2);
        assert_eq!(lv.rows, 0);
        assert!(lv.jpeg().is_none());
        lv.update(&src, 5);
        assert_eq!(lv.rows, 1);
        assert!(lv.data.iter().all(|&v| v == 90));
        assert!(lv.jpeg().is_some());
    }

    #[test]
    fn png_roundtrip_with_dpi() {
        let dir = std::env::temp_dir().join(format!("platen-png-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.png");
        let img = RawImage {
            width: 3,
            height: 2,
            channels: 3,
            data: (0..18).collect(),
        };
        write_png(&p, &img, 300).unwrap();
        let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&p).unwrap()));
        let r = dec.read_info().unwrap();
        let info = r.info();
        assert_eq!((info.width, info.height), (3, 2));
        let dims = info.pixel_dims.unwrap();
        assert_eq!(dims.xppu, 11811); // 300 dpi
        std::fs::remove_dir_all(dir).ok();
    }
}
