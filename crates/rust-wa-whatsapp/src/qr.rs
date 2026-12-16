use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, Luma};
use qrcode::QrCode;
use rust_wa_core::domain::QrLoginResponse;
use rust_wa_core::error::AppError;

pub const DEFAULT_QR_DURATION_SECS: u64 = 60;

/// Render `data` as a PNG image byte vector (minimum 256x256 px).
pub fn render_qr_png_bytes(data: &str) -> Result<Vec<u8>, AppError> {
    if data.is_empty() {
        return Err(AppError::InvalidRequest(
            "QR payload must not be empty".to_string(),
        ));
    }

    let code = QrCode::new(data.as_bytes())
        .map_err(|e| AppError::Internal(format!("failed to encode QR code: {e}")))?;

    let img = code.render::<Luma<u8>>().min_dimensions(256, 256).build();

    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageLuma8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| AppError::Internal(format!("failed to encode QR PNG: {e}")))?;

    Ok(png_bytes)
}

/// Render `data` as raw base64-encoded PNG bytes (without `data:image/png;base64,` prefix).
pub fn render_qr_png_raw_base64(data: &str) -> Result<String, AppError> {
    let png_bytes = render_qr_png_bytes(data)?;
    Ok(STANDARD.encode(&png_bytes))
}

/// Render `data` as a `data:image/png;base64,...` data URI.
pub fn render_qr_data_url(data: &str) -> Result<String, AppError> {
    let raw = render_qr_png_raw_base64(data)?;
    Ok(format!("data:image/png;base64,{raw}"))
}

/// Build a [`QrLoginResponse`] containing both the raw QR string and the base64 PNG data URI.
pub fn build_qr_login_response(
    device_id: &str,
    qr_code: String,
    duration_secs: u64,
) -> Result<QrLoginResponse, AppError> {
    let data_url = render_qr_data_url(&qr_code)?;
    Ok(QrLoginResponse {
        device_id: device_id.to_string(),
        qr_code,
        qr_link: data_url.clone(),
        qr_image_base64: data_url,
        qr_duration: if duration_secs == 0 {
            DEFAULT_QR_DURATION_SECS
        } else {
            duration_secs
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_png_and_data_url() {
        let png = render_qr_png_bytes("2@example-qr-payload,key,secret").expect("qr png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let resp =
            build_qr_login_response("dev-1", "2@example-qr-payload".to_string(), 60).unwrap();
        assert_eq!(resp.device_id, "dev-1");
        assert_eq!(resp.qr_code, "2@example-qr-payload");
        assert!(resp.qr_image_base64.starts_with("data:image/png;base64,"));
        assert_eq!(resp.qr_duration, 60);
    }

    #[test]
    fn rejects_empty_qr_payload() {
        assert!(render_qr_png_bytes("").is_err());
    }
}
