//! Windows reports display face names without having to infer them from file
//! names or open font files. Enumerate only for a custom family or the editor.
#[cfg(windows)]
pub(super) fn list() -> Vec<String> {
    use ruststeam::theme::valid_family;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct LogFont {
        metrics: [i32; 5],
        italic: u8,
        underline: u8,
        strike_out: u8,
        charset: u8,
        rendering: [u8; 4],
        face_name: [u16; 32],
    }
    const _: () = assert!(std::mem::size_of::<LogFont>() == 92);
    type Callback = unsafe extern "system" fn(*const LogFont, *const c_void, u32, isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(window: *mut c_void) -> *mut c_void;
        fn ReleaseDC(window: *mut c_void, context: *mut c_void) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn EnumFontFamiliesExW(
            dc: *mut c_void,
            font: *const LogFont,
            callback: Callback,
            data: isize,
            flags: u32,
        ) -> i32;
    }
    unsafe extern "system" fn collect(
        font: *const LogFont,
        _: *const c_void,
        _: u32,
        data: isize,
    ) -> i32 {
        // SAFETY: GDI calls us synchronously with a LOGFONTW prefix and the
        // exclusive Vec pointer supplied below. Neither escapes this call.
        let Some(font) = (unsafe { font.as_ref() }) else {
            return 1;
        };
        if font.charset == 2 {
            return 1;
        } // SYMBOL_CHARSET
        let length = font
            .face_name
            .iter()
            .position(|&u| u == 0)
            .unwrap_or(font.face_name.len());
        if let Ok(family) = String::from_utf16(&font.face_name[..length]) {
            if valid_family(&family) {
                // SAFETY: see above. Only this callback touches the vector.
                unsafe { &mut *(data as *mut Vec<String>) }.push(family);
            }
        }
        1
    }
    let mut result = Vec::<String>::new();
    let query = LogFont {
        charset: 1,
        ..Default::default()
    }; // DEFAULT_CHARSET
       // SAFETY: null HWND requests the screen DC. The query and result live
       // through enumeration. Release on this same worker even on an empty list.
    unsafe {
        let window = std::ptr::null_mut();
        let dc = GetDC(window);
        if !dc.is_null() {
            EnumFontFamiliesExW(
                dc,
                &query,
                collect,
                std::ptr::from_mut(&mut result) as isize,
                0,
            );
            ReleaseDC(window, dc);
        }
    }
    result.sort_by_cached_key(|name| name.to_lowercase());
    result.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    result
}

#[cfg(not(windows))]
pub(super) fn list() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn windows_enumerates_distinct_face_names_with_no_files_or_vertical_variants() {
        let names = super::list();
        assert!(!names.is_empty());
        assert!(names.iter().all(|s| ruststeam::theme::valid_family(s)));
        assert!(names
            .windows(2)
            .all(|pair| !pair[0].eq_ignore_ascii_case(&pair[1])));
        println!("{} installed font families", names.len());
    }
}
