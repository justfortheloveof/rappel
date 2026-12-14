//! System code-page decoding for legacy clipboard text.
//!
//! The Win32 clipboard delivers ANSI and OEM text as raw bytes tagged with a
//! code page. This adapter converts them through the system code pages so the
//! capture policy only sees decoded text.

use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP, MultiByteToWideChar};

use super::capture_policy::{CodePage, TextDecoder};

/// Converts legacy clipboard bytes with the Windows system code pages.
pub(crate) struct Win32TextDecoder;

impl TextDecoder for Win32TextDecoder {
    fn decode(&self, bytes: &[u8], code_page: CodePage) -> String {
        String::from_utf16_lossy(&decode_units(bytes, code_page))
    }

    fn decoded_len(&self, bytes: &[u8], code_page: CodePage) -> usize {
        char::decode_utf16(decode_units(bytes, code_page))
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
            .sum()
    }
}

/// Converts bytes up to the first NUL into UTF-16 code units.
fn decode_units(bytes: &[u8], code_page: CodePage) -> Vec<u16> {
    let text = match bytes.iter().position(|&byte| byte == 0) {
        Some(end) => &bytes[..end],
        None => bytes,
    };
    if text.is_empty() {
        return Vec::new();
    }
    let Ok(input_len) = i32::try_from(text.len()) else {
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
            text.as_ptr(),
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
            text.as_ptr(),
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
