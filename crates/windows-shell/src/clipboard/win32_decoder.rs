//! System code-page decoding for legacy clipboard text.
//!
//! The Win32 clipboard delivers ANSI and OEM text as raw bytes tagged with a
//! code page. This adapter converts them through the system code pages so the
//! capture policy only sees decoded text.

use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP, MultiByteToWideChar};

use super::capture_policy::{CodePage, TextDecoder, decode_utf16_units, decoded_utf16_len};

/// Converts legacy clipboard bytes with the Windows system code pages.
pub(crate) struct Win32TextDecoder;

impl TextDecoder for Win32TextDecoder {
    fn decode(&self, bytes: &[u8], code_page: CodePage) -> String {
        let units = decode_units(bytes, code_page);
        let capacity = decoded_utf16_len(units.iter().copied());
        decode_utf16_units(units.iter().copied(), capacity)
    }

    fn decoded_len(&self, bytes: &[u8], code_page: CodePage) -> usize {
        decoded_utf16_len(decode_units(bytes, code_page).iter().copied())
    }
}

/// Converts bytes into UTF-16 code units with the selected system code page.
///
/// An empty conversion means the input was empty, oversized for the API or
/// rejected by it; the policy treats that as no text and falls through.
fn decode_units(bytes: &[u8], code_page: CodePage) -> Vec<u16> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let Ok(input_len) = i32::try_from(bytes.len()) else {
        return Vec::new();
    };
    let code_page = match code_page {
        CodePage::Ansi => CP_ACP,
        CodePage::Oem => CP_OEMCP,
    };

    let units_len = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if units_len <= 0 {
        return Vec::new();
    }

    let mut units = vec![0u16; units_len as usize];
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            input_len,
            units.as_mut_ptr(),
            units_len,
        )
    };
    if written <= 0 {
        return Vec::new();
    }
    units.truncate(written as usize);
    units
}
