//! Just enough XNB to read the game's textures.

use lzxd::{Lzxd, WindowSize};

use crate::{Error, Result};

/// Premultiplied RGBA, the way XNA stores it.
#[derive(Debug, Clone)]
pub struct Texture {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Larger than any game texture; bounds the allocation for a corrupt header.
const MAX_SIZE: usize = 64 << 20;

fn bad(why: &str) -> Error {
    Error::new("bad_archive", format!("XNB: {why}"))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n).ok_or_else(|| bad("truncated"))?;
        self.0 = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16_be(&mut self) -> Result<usize> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn varint(&mut self) -> Result<usize> {
        let mut value = 0usize;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            value |= ((byte & 0x7f) as usize) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(bad("bad integer"))
    }
}

fn unlzx(data: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut input = Reader(data);
    let mut lzx = Lzxd::new(WindowSize::KB64);
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let first = input.u8()?;
        let (frame, block) = if first == 0xff {
            (input.u16_be()?, input.u16_be()?)
        } else {
            (0x8000, (first as usize) << 8 | input.u8()? as usize)
        };
        let chunk = input.take(block)?;
        out.extend_from_slice(lzx.decompress_next(chunk, frame).map_err(|e| bad(&e.to_string()))?);
    }
    Ok(out)
}

pub fn decode_texture(bytes: &[u8]) -> Result<Texture> {
    let mut header = Reader(bytes);
    if header.take(3)? != b"XNB" {
        return Err(bad("not an XNB file"));
    }
    let _platform = header.u8()?;
    if header.u8()? != 5 {
        return Err(bad("unsupported version"));
    }
    let flags = header.u8()?;
    let _total = header.u32()?;
    let owned;
    let body = if flags & 0x80 != 0 {
        let size = header.u32()? as usize;
        if size > MAX_SIZE {
            return Err(bad("too large"));
        }
        owned = unlzx(header.0, size)?;
        &owned[..]
    } else if flags & 0x40 != 0 {
        return Err(bad("LZ4 is not supported"));
    } else {
        header.0
    };
    let mut r = Reader(body);
    for _ in 0..r.varint()? {
        let len = r.varint()?;
        r.take(len)?;
        r.take(4)?;
    }
    r.varint()?; // shared resources
    r.varint()?; // type id of the asset
    if r.u32()? != 0 {
        return Err(bad("unsupported surface format"));
    }
    let (w, h) = (r.u32()?, r.u32()?);
    r.u32()?; // mip count
    let size = r.u32()? as usize;
    if (w as u64) * (h as u64) * 4 != size as u64 {
        return Err(bad("size mismatch"));
    }
    Ok(Texture { w, h, rgba: r.take(size)?.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_texture() {
        let mut body = vec![1, 4];
        body.extend_from_slice(b"Tex2");
        body.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
        for n in [0u32, 2, 1, 1, 8] {
            body.extend_from_slice(&n.to_le_bytes());
        }
        body.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mut file = b"XNBw\x05\x00".to_vec();
        file.extend_from_slice(&(10 + body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);
        let t = decode_texture(&file).unwrap();
        assert_eq!((t.w, t.h, &t.rgba[..]), (2, 1, &[1, 2, 3, 4, 5, 6, 7, 8][..]));
        assert_eq!(decode_texture(&file[..file.len() - 1]).unwrap_err().code, "bad_archive");
    }

    #[test]
    #[ignore = "needs the game: set STARDEW_DIR"]
    fn decodes_real_textures() {
        let dir = std::path::PathBuf::from(std::env::var_os("STARDEW_DIR").expect("STARDEW_DIR"));
        let load = |name: &str| decode_texture(&std::fs::read(dir.join("Content").join(name)).unwrap()).unwrap();
        let pixel = |t: &Texture, x: u32, y: u32| t.rgba[((y * t.w + x) * 4) as usize..][..4].to_vec();
        let menu = load("Maps/MenuTiles.xnb");
        assert_eq!((menu.w, menu.h), (256, 1152));
        assert_eq!(pixel(&menu, 30, 286), [253, 188, 110, 255]);
        let cursors = load("LooseSprites/Cursors.xnb");
        assert_eq!((cursors.w, cursors.h), (704, 2256));
        assert_eq!(pixel(&cursors, 436, 443), [250, 147, 5, 255]);
    }
}
