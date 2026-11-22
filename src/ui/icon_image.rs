use std::sync::Arc;

use gpui::{ContentMask, IntoElement, ObjectFit, Pixels, RenderImage, Styled, canvas};
use image::{Frame, RgbaImage};

// 给缩放和设备像素取整留出余量。
const PADDING: i32 = 4;

pub(super) fn to_render_image(icon: RgbaImage) -> Arc<RenderImage> {
    let (width, height) = icon.dimensions();
    let padding = PADDING as u32;
    // GPUI 在 Windows 上把图标紧挨着存进图集，双线性采样可能读到相邻图标。
    // 复制最外圈像素，让原图边缘的采样只读到自身的颜色和 alpha。
    let buffer = RgbaImage::from_fn(width + 2 * padding, height + 2 * padding, |x, y| {
        let mut pixel = *icon.get_pixel(
            x.saturating_sub(padding).min(width - 1),
            y.saturating_sub(padding).min(height - 1),
        );
        pixel.0.swap(0, 2); // RGBA → GPUI 使用的非预乘 BGRA
        pixel
    });
    Arc::new(RenderImage::new([Frame::new(buffer)]))
}

pub(super) fn render(image: Arc<RenderImage>, size: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let original_size = image.size(0).map(|n| (n.0 - 2 * PADDING).into());
            let bounds = ObjectFit::Contain.get_bounds(bounds, original_size);
            let scale = bounds.size.width / Pixels::from(u32::from(original_size.width));
            let padding = Pixels::from(PADDING as u32) * scale;

            // 按原图尺寸布局，只在绘制时扩展并裁掉补边。
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if let Err(error) =
                    window.paint_image(bounds.dilate(padding), Default::default(), image, 0, false)
                {
                    eprintln!("绘制应用图标失败：{error:#}");
                }
            });
        },
    )
    .size(size)
}
