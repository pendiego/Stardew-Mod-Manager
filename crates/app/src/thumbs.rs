//! Mod pictures: four download threads and a disk cache.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};

use hub_core::net;
use image::{ImageReader, imageops::FilterType};
use slint::{Rgba8Pixel, SharedPixelBuffer};

pub type Picture = SharedPixelBuffer<Rgba8Pixel>;

const HOST: &str = "https://staticdelivery.nexusmods.com/";
const MAX_SIZE: u64 = 5 << 20;

struct Request {
    id: u32,
    url: String,
    size: (u32, u32),
}

type Queue = Arc<(Mutex<Vec<Request>>, Condvar)>;

pub struct Thumbs(Queue);

impl Thumbs {
    /// `done` runs on a worker thread.
    pub fn new(cache: PathBuf, done: impl Fn(u32, Picture) + Send + Clone + 'static) -> Self {
        let queue = Queue::default();
        for _ in 0..4 {
            let (queue, cache, done) = (queue.clone(), cache.clone(), done.clone());
            std::thread::spawn(move || {
                loop {
                    let request = {
                        let (list, ready) = &*queue;
                        let mut list = ready.wait_while(list.lock().unwrap(), |l| l.is_empty()).unwrap();
                        // Newest first: older ones have probably scrolled away.
                        list.pop().unwrap()
                    };
                    let file = cache.join("thumbs").join(request.id.to_string());
                    if let Some(picture) = load(&request.url, Some(&file), request.size) {
                        done(request.id, picture);
                    }
                }
            });
        }
        Self(queue)
    }

    /// `size` is in physical pixels.
    pub fn request(&self, id: u32, url: String, size: (u32, u32)) {
        self.0.0.lock().unwrap().push(Request { id, url, size });
        self.0.1.notify_one();
    }
}

/// Downloads a picture, or reads it from `cache`, and crops it to `size`.
// shortcut: a picture changed on Nexus shows only after "Clear cache"; key the file by URL if that bites.
pub fn load(url: &str, cache: Option<&Path>, size: (u32, u32)) -> Option<Picture> {
    if let Some(picture) = cache.and_then(|c| fs::read(c).ok()).and_then(|b| crop(&b, size)) {
        return Some(picture);
    }
    if !url.starts_with(HOST) {
        return None;
    }
    let bytes = net::get_limited(url, &[], MAX_SIZE).ok()?;
    let picture = crop(&bytes, size)?;
    if let Some(cache) = cache {
        let _ = cache.parent().map(fs::create_dir_all);
        let _ = fs::write(cache, bytes);
    }
    Some(picture)
}

fn crop(bytes: &[u8], (w, h): (u32, u32)) -> Option<Picture> {
    let image = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.decode().ok()?;
    let image = image.resize_to_fill(w, h, FilterType::Triangle).into_rgba8();
    Some(Picture::clone_from_slice(&image, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_to_size_and_refuses_other_hosts() {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(30, 10, image::Rgb([9, 8, 7])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = crop(png.get_ref(), (14, 9)).unwrap();
        assert_eq!((picture.width(), picture.height()), (14, 9));
        assert_eq!(picture.as_bytes()[..4], [9, 8, 7, 255]);
        assert!(crop(b"nonsense", (1, 1)).is_none());
        assert!(load("https://example.com/a.png", None, (1, 1)).is_none());
    }
}
