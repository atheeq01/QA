#[cfg(windows)]
pub(super) fn confirm(title: &str, message: &str) -> Result<String, String> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            window: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetUserNameW(name: *mut u16, size: *mut u32) -> i32;
    }
    let mut username = [0_u16; 257];
    let mut size = username.len() as u32;
    // The writable buffer and length live through the system call.
    let ok = unsafe { GetUserNameW(username.as_mut_ptr(), &mut size) };
    if ok == 0 || size < 2 || size as usize > username.len() {
        return Err("The Windows approver could not be identified.".into());
    }
    let actor =
        String::from_utf16(&username[..size as usize - 1]).map_err(|error| error.to_string())?;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let title = wide(title);
    let prompt = wide(&format!("{message}\n\nWindows approver: {actor}"));
    const YES_NO_DEFAULT_NO: u32 = 0x0001_2114;
    // The UTF-16 buffers are valid and NUL-terminated for the modal call.
    let answer = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            prompt.as_ptr(),
            title.as_ptr(),
            YES_NO_DEFAULT_NO,
        )
    };
    if answer != 6 {
        return Err("Local human confirmation was declined or unavailable.".into());
    }
    Ok(actor)
}

#[cfg(not(windows))]
pub(super) fn confirm(_: &str, _: &str) -> Result<String, String> {
    Err("Controlled checkout approval requires the Windows desktop.".into())
}
