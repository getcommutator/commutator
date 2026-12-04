//! A PDF's pages as images for the Files preview, drawn by macOS's own
//! CoreGraphics. Elsewhere the preview says it's unavailable.
use crate::image_media::MediaImage;

// ponytail: every page is rendered up front, so a long PDF stops at
// MAX_PAGES; render pages as they scroll into view if longer ones matter.
pub(crate) const MAX_PAGES: usize = 20;
/// Pixels across a page: sharp at 2× up to a ~700 pt wide pane.
const PAGE_WIDTH_PX: usize = 1400;

pub(crate) struct Pages {
    pub pages: Vec<MediaImage>,
    /// The document's page count, which can exceed `pages.len()`.
    pub total: usize,
}

pub(crate) fn is_pdf(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pdf"))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn render(_: &[u8]) -> Result<Pages, String> {
    Err("PDF preview is available on macOS.".into())
}

#[cfg(target_os = "macos")]
pub(crate) fn render(bytes: &[u8]) -> Result<Pages, String> {
    use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImageAlphaInfo,
        CGPDFBox, CGPDFDocument, CGPDFPage,
    };
    let data = CFData::from_bytes(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data)).ok_or("Couldn't read the PDF.")?;
    let document =
        CGPDFDocument::with_provider(Some(&provider)).ok_or("This isn't a readable PDF.")?;
    if CGPDFDocument::is_encrypted(Some(&document)) && !CGPDFDocument::is_unlocked(Some(&document))
    {
        return Err("This PDF is password-protected.".into());
    }
    let total = CGPDFDocument::number_of_pages(Some(&document));
    if total == 0 {
        return Err("This PDF has no pages.".into());
    }
    let space = CGColorSpace::new_device_rgb().ok_or("No RGB color space.")?;
    let mut pages = Vec::new();
    for number in 1..=total.min(MAX_PAGES) {
        let Some(page) = CGPDFDocument::page(Some(&document), number) else {
            continue;
        };
        let crop = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox);
        // A page turned 90° or 270° shows its box on its side.
        let turned = CGPDFPage::rotation_angle(Some(&page)).rem_euclid(180) == 90;
        let (w, h) = if turned {
            (crop.size.height, crop.size.width)
        } else {
            (crop.size.width, crop.size.height)
        };
        if !(w > 0.0 && h > 0.0) {
            continue;
        }
        let width = PAGE_WIDTH_PX;
        let height = (width as f64 * h / w).round().clamp(1.0, 4096.0) as usize;
        let mut buffer = vec![0u8; width * height * 4];
        // RGBA, premultiplied; the white fill leaves every pixel opaque.
        let context = unsafe {
            CGBitmapContextCreate(
                buffer.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .ok_or("Couldn't make a bitmap for the page.")?;
        let full = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        );
        CGContext::set_rgb_fill_color(Some(&context), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(Some(&context), full);
        let scale = width as f64 / w;
        CGContext::scale_ctm(Some(&context), scale, scale);
        // Rotation and the crop box's origin; it never scales up, so the
        // scale above does that.
        let fit = CGPDFPage::drawing_transform(
            Some(&page),
            CGPDFBox::CropBox,
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h)),
            0,
            true,
        );
        CGContext::concat_ctm(Some(&context), fit);
        CGContext::draw_pdf_page(Some(&context), Some(&page));
        drop(context);
        let frame = image::RgbaImage::from_raw(width as u32, height as u32, buffer)
            .ok_or("Page bitmap has the wrong size.")?;
        pages.push(crate::image_media::media_from_frame(
            image::DynamicImage::ImageRgba8(frame),
        )?);
    }
    if pages.is_empty() {
        return Err("This PDF's pages couldn't be drawn.".into());
    }
    Ok(Pages { pages, total })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// A one-page 200×100 pt PDF: a black bar across the top half.
    fn sample() -> Vec<u8> {
        let content = "0 0 0 rg 0 50 200 50 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (ix, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", ix + 1));
        }
        let xref = pdf.len();
        pdf.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
        for offset in offsets {
            pdf.push_str(&format!("{offset:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        ));
        pdf.into_bytes()
    }

    #[test]
    fn draws_a_page_upright_at_its_aspect() {
        let pages = super::render(&sample()).unwrap();
        assert_eq!((pages.total, pages.pages.len()), (1, 1));
        let page = &pages.pages[0];
        assert_eq!((page.width, page.height), (1400.0, 700.0));
        let png = image::load_from_memory(page.image.bytes()).unwrap().to_rgba8();
        // The bar is at the top, the bottom stays white.
        assert_eq!(png.get_pixel(700, 100).0, [0, 0, 0, 255]);
        assert_eq!(png.get_pixel(700, 600).0, [255, 255, 255, 255]);
        assert!(super::render(b"not a pdf").is_err());
    }
}
