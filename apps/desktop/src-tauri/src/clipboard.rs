//! Picture on the system clipboard, saved as a file the page tools can place.
//!
//! Read natively: web views only hand out pasted images while a text field has the focus.

use std::path::{Path, PathBuf};

fn is_image_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

fn save_png(width: usize, height: usize, rgba: Vec<u8>, dest: &Path) -> Result<(), String> {
    let image = u32::try_from(width)
        .ok()
        .zip(u32::try_from(height).ok())
        .and_then(|(w, h)| image::RgbaImage::from_raw(w, h, rgba))
        .ok_or("The clipboard image is damaged.")?;
    image
        .save_with_format(dest, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

/// `None` when the clipboard holds no picture.
pub fn image_file() -> Result<Option<PathBuf>, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    // A copied image file also puts its icon on the clipboard, so look for the file first.
    if let Ok(files) = clipboard.get().file_list()
        && let Some(file) = files.into_iter().find(|f| is_image_file(f))
    {
        return Ok(Some(file));
    }
    let picture = match clipboard.get_image() {
        Ok(picture) => picture,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        // Some programs answer a request for a picture with their text.
        Err(_) if clipboard.get_text().is_ok() => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let dir = crate::session_temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(format!("pasted_{}.png", crate::next_temp_seq()));
    save_png(
        picture.width,
        picture.height,
        picture.bytes.into_owned(),
        &dest,
    )?;
    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_clipboard_pixels_as_png() {
        let dest = std::env::temp_dir().join(format!("paperbat-clip-{}.png", std::process::id()));
        save_png(2, 1, vec![255, 0, 0, 255, 0, 0, 0, 0], &dest).unwrap();
        let back = image::open(&dest).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (2, 1));
        assert_eq!(back.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(back.get_pixel(1, 0).0[3], 0);
        assert!(save_png(9, 9, vec![0; 4], &dest).is_err());
        std::fs::remove_file(dest).unwrap();
    }

    #[test]
    fn recognises_image_files_by_extension() {
        assert!(is_image_file(Path::new("/a/Shot.PNG")));
        assert!(!is_image_file(Path::new("/a/contract.pdf")));
    }
}
