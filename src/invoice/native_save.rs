//! Save the delivered PDF through Chrome's owned print preview and Windows dialog.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
use windows::core::{BOOL, BSTR};

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: This guard follows a successful CoInitializeEx on this same thread.
        unsafe { CoUninitialize() };
    }
}

pub(super) fn save(browser_pid: u32, output: &Path, cancel: &AtomicBool) -> Result<(), String> {
    // SAFETY: The COM calls below run on the calling thread. No COM interfaces escape
    // this apartment, and owned interface wrappers drop before the apartment guard.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|error| error.to_string())?;
        let _com = ComApartment;
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .map_err(|error| error.to_string())?;
        automation
            .SetConnectionTimeout(400)
            .map_err(|error| error.to_string())?;
        automation
            .SetTransactionTimeout(800)
            .map_err(|error| error.to_string())?;
        let root = automation
            .GetRootElement()
            .map_err(|error| error.to_string())?;
        let owner = automation
            .CreatePropertyCondition(UIA_ProcessIdPropertyId, &(browser_pid as i32).into())
            .map_err(|error| error.to_string())?;
        let chrome = automation
            .CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &BSTR::from("Chrome_WidgetWin_1").into(),
            )
            .map_err(|error| error.to_string())?;
        let chrome = automation
            .CreateAndCondition(&owner, &chrome)
            .map_err(|error| error.to_string())?;
        let combo = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &UIA_ComboBoxControlTypeId.0.into(),
            )
            .map_err(|error| error.to_string())?;
        let destination = automation
            .CreatePropertyCondition(UIA_NamePropertyId, &BSTR::from("Destination").into())
            .map_err(|error| error.to_string())?;
        let destination = automation
            .CreateAndCondition(&destination, &combo)
            .map_err(|error| error.to_string())?;
        let button = automation
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &UIA_ButtonControlTypeId.0.into())
            .map_err(|error| error.to_string())?;
        let save = automation
            .CreatePropertyCondition(UIA_NamePropertyId, &BSTR::from("Save").into())
            .map_err(|error| error.to_string())?;
        let save = automation
            .CreateAndCondition(&save, &button)
            .map_err(|error| error.to_string())?;

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            check_active(
                deadline,
                cancel,
                "Could not uniquely locate Save as PDF in the owned Chrome preview.",
            )?;
            let matches = if let Ok(windows) = root.FindAll(TreeScope_Children, &chrome) {
                elements(&windows).into_iter().filter_map(|window| {
                    let destination = unique_visible(&window.FindAll(TreeScope_Descendants, &destination).ok()?)?;
                    let confirmed = destination.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|pattern| pattern.CurrentValue()).is_ok_and(|value| value == "Save as PDF")
                        || destination.GetCurrentPatternAs::<IUIAutomationSelectionPattern>(UIA_SelectionPatternId)
                            .and_then(|pattern| pattern.GetCurrentSelection()).is_ok_and(|selection| {
                                let choices = elements(&selection);
                                matches!(choices.as_slice(), [choice] if choice.CurrentName().is_ok_and(|name| name == "Save as PDF"))
                            });
                    if !confirmed {
                        return None;
                    }
                    let button = unique_visible(&window.FindAll(TreeScope_Descendants, &save).ok()?)?;
                    button.CurrentIsEnabled().ok()?.as_bool().then_some(button)
                }).collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            match matches.as_slice() {
                [button] => {
                    check_active(deadline, cancel, "Chrome preview timed out before Save.")?;
                    button
                        .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        .and_then(|pattern| pattern.Invoke())
                        .map_err(|error| error.to_string())?;
                    break;
                }
                [] => thread::sleep(Duration::from_millis(100)),
                _ => return Err("Ambiguous Save controls in the owned Chrome preview.".into()),
            }
        }
    }
    save_dialog(browser_pid, output, cancel)
}

fn elements(array: &IUIAutomationElementArray) -> Vec<IUIAutomationElement> {
    // SAFETY: The array is an owned interface from the live COM apartment.
    unsafe {
        (0..array.Length().unwrap_or_default())
            .filter_map(|index| array.GetElement(index).ok())
            .collect()
    }
}

fn unique_visible(array: &IUIAutomationElementArray) -> Option<IUIAutomationElement> {
    let mut visible = elements(array).into_iter().filter(|element| {
        // SAFETY: The element remains valid in the current COM apartment.
        unsafe { element.CurrentIsOffscreen() }.is_ok_and(|offscreen| !offscreen.as_bool())
    });
    let only = visible.next()?;
    visible.next().is_none().then_some(only)
}

fn check_active(deadline: Instant, cancel: &AtomicBool, timeout: &str) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Invoice save cancelled.".into());
    }
    if Instant::now() >= deadline {
        return Err(timeout.into());
    }
    Ok(())
}

fn save_dialog(browser_pid: u32, output: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let wide: Vec<u16> = output.as_os_str().encode_wide().collect();
    let path = wide.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&wide);
    if path.is_empty() || path.len() > 1023 || path.contains(&0) {
        return Err("Save destination is outside the supported path limits.".into());
    }
    let filename: Vec<_> = path.iter().copied().chain([0]).collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        check_active(
            deadline,
            cancel,
            "Could not verify the owned Save As dialog.",
        )?;
        let top_level = windows(None);
        let is_dialog = |window| {
            owned_by(window, browser_pid) && class_is(window, "#32770") && save_as_visible(window)
        };
        let mut dialogs: Vec<_> = top_level
            .iter()
            .copied()
            .filter(|&window| is_dialog(window))
            .collect();
        if dialogs.is_empty() {
            for window in top_level.into_iter().filter(|&window| {
                owned_by(window, browser_pid) && class_is(window, "Chrome_WidgetWin_1")
            }) {
                for dialog in windows(Some(window))
                    .into_iter()
                    .filter(|&child| is_dialog(child))
                {
                    if !dialogs.contains(&dialog) {
                        dialogs.push(dialog);
                    }
                }
            }
        }
        match dialogs.as_slice() {
            [dialog] => {
                if output.try_exists().map_err(|error| error.to_string())? {
                    return Err("Save destination already exists.".into());
                }
                if enter_save_path(*dialog, browser_pid, &filename, deadline, cancel)? {
                    return Ok(());
                }
            }
            [] => {}
            _ => return Err("Ambiguous owned Save As dialogs.".into()),
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn windows(parent: Option<HWND>) -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, state: LPARAM) -> BOOL {
        // SAFETY: The synchronous enumeration passes the pointer to its live vector.
        unsafe { (&mut *(state.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut result = Vec::new();
    let state = LPARAM((&mut result as *mut Vec<HWND>) as isize);
    // SAFETY: Both enumerators complete synchronously and do not retain state.
    unsafe {
        if let Some(parent) = parent {
            let _ = EnumChildWindows(Some(parent), Some(collect), state);
        } else {
            let _ = EnumWindows(Some(collect), state);
        }
    }
    result
}

fn owned_by(mut window: HWND, browser_pid: u32) -> bool {
    // SAFETY: Win32 validates the handles before querying ownership.
    unsafe {
        for _ in 0..8 {
            let mut pid = 0;
            if GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
                break;
            }
            if pid == browser_pid {
                return true;
            }
            let Ok(owner) = GetWindow(window, GW_OWNER) else {
                break;
            };
            window = owner;
        }
    }
    false
}

fn class_is(window: HWND, expected: &str) -> bool {
    let mut name = [0; 128];
    // SAFETY: The buffer is writable and alive for the Win32 call.
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    name[..length].iter().copied().eq(expected.encode_utf16())
}

fn save_as_visible(window: HWND) -> bool {
    let mut title = [0; 32];
    // SAFETY: Win32 validates the handle, and the title buffer is writable.
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            return false;
        }
        let count = GetWindowTextW(window, &mut title).max(0) as usize;
        String::from_utf16_lossy(&title[..count]).eq_ignore_ascii_case("Save As")
    }
}

fn enter_save_path(
    dialog: HWND,
    browser_pid: u32,
    filename: &[u16],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let children = windows(Some(dialog));
    let mut edits = Vec::new();
    let mut buttons = Vec::new();
    for window in children {
        // SAFETY: Win32 validates the child window handle.
        match unsafe { GetDlgCtrlID(window) } {
            1001 if class_is(window, "Edit") => edits.push(window),
            1 if class_is(window, "Button") => buttons.push(window),
            _ => {}
        }
    }
    let ([edit], [button]) = (edits.as_slice(), buttons.as_slice()) else {
        return Ok(false);
    };
    if !owned_by(dialog, browser_pid) {
        return Ok(false);
    }
    // SAFETY: These are the uniquely identified controls of the revalidated dialog.
    // WM_SETTEXT and WM_GETTEXT are synchronous system messages. The filename and
    // readback buffers remain live through each call, with an explicit buffer bound.
    unsafe {
        if GetWindowLongW(*button, GWL_STYLE) as u32 & WS_DISABLED.0 != 0 {
            return Ok(false);
        }
        let mut accepted = 0;
        let mut readback = [0u16; 1024];
        if SendMessageTimeoutW(
            *edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(filename.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            400,
            Some(&mut accepted),
        )
        .0 == 0
            || accepted == 0
        {
            return Ok(false);
        }
        if SendMessageTimeoutW(
            *edit,
            WM_GETTEXT,
            WPARAM(readback.len()),
            LPARAM(readback.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            400,
            Some(&mut accepted),
        )
        .0 == 0
            || accepted != filename.len() - 1
            || readback[..filename.len()] != *filename
        {
            return Ok(false);
        }
        check_active(deadline, cancel, "Save As timed out before commit.")?;
        if !owned_by(dialog, browser_pid) {
            return Ok(false);
        }
        PostMessageW(Some(*button), BM_CLICK, WPARAM(0), LPARAM(0))
            .map_err(|error| error.to_string())?;
    }
    Ok(true)
}
