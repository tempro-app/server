//! The booking page as a QR code, for the business to print.

use std::fmt::Write as _;

use askama::Template;
use qrcodegen::{DataTooLong, QrCode, QrCodeEcc, QrSegment, Version};
use tempro_core::{BookingLinks as _, Slug};

use crate::public_url::PublicUrl;

/// The light margin a reader needs around the code, in modules.
const QUIET_ZONE: i32 = 4;

#[derive(Template)]
#[template(path = "qr.svg")]
pub(super) struct QrImage {
    /// Modules on each side, margins included.
    side: i32,
    address: String,
    /// The dark modules: one closed bar for each run of them in a row.
    path: String,
}

impl QrImage {
    /// `src=qr` tells these visits from the others. It is there from the first
    /// day because a printed code cannot change.
    pub(super) fn new(url: &PublicUrl, slug: &Slug) -> Result<Self, DataTooLong> {
        let address = format!("{}?src=qr", url.booking_page(slug));
        let code = QrCode::encode_segments_advanced(
            &QrSegment::make_segments(&address),
            QrCodeEcc::Quartile,
            Version::MIN,
            Version::MAX,
            None,
            false,
        )?;
        Ok(Self {
            side: code.size() + 2 * QUIET_ZONE,
            path: bars(&code),
            address,
        })
    }
}

fn bars(code: &QrCode) -> String {
    let mut path = String::new();
    for y in 0..code.size() {
        let mut x = 0;
        while x < code.size() {
            let start = x;
            // Outside the code every module is light.
            while code.get_module(x, y) {
                x += 1;
            }
            let length = x - start;
            if length > 0 {
                let (left, top) = (start + QUIET_ZONE, y + QUIET_ZONE);
                // Writing to a `String` never fails.
                let _ = write!(path, "M{left} {top}h{length}v1h-{length}z");
            }
            x += 1;
        }
    }
    path
}
