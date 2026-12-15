use crate::desktop::{err, wide};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    System::Threading::*,
};

struct LocalMemory(HLOCAL);
impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn integrity(process: HANDLE) -> Result<u32, String> {
    // SAFETY: all token buffers are pointer-aligned and live through the synchronous calls.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(err());
        }
        let mut size = 0;
        GetTokenInformation(token, TokenIntegrityLevel, null_mut(), 0, &mut size);
        if size < size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
            let error = err();
            CloseHandle(token);
            return Err(error);
        }
        let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            storage.as_mut_ptr().cast(),
            size,
            &mut size,
        );
        let error = err();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let label = &*(storage.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        if label.Label.Sid.is_null() || IsValidSid(label.Label.Sid) == 0 {
            return Err("Invalid integrity SID".into());
        }
        let count_ptr = GetSidSubAuthorityCount(label.Label.Sid);
        if count_ptr.is_null() {
            return Err("Invalid integrity SID".into());
        }
        let count = *count_ptr;
        if count == 0 {
            return Err("Empty integrity SID".into());
        }
        let authority = GetSidSubAuthority(label.Label.Sid, u32::from(count - 1));
        if authority.is_null() {
            return Err("Invalid integrity SID".into());
        }
        Ok(*authority)
    }
}
fn token_elevated(token: HANDLE) -> std::io::Result<bool> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: token is live and the output buffer matches TOKEN_ELEVATION.
    if unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(elevation.TokenIsElevated != 0)
}

fn token_elevation_type(token: HANDLE) -> std::io::Result<TOKEN_ELEVATION_TYPE> {
    let mut kind = 0;
    let mut size = 0;
    // SAFETY: token is live and the output buffer matches TOKEN_ELEVATION_TYPE.
    if unsafe {
        GetTokenInformation(
            token,
            TokenElevationType,
            (&mut kind as *mut TOKEN_ELEVATION_TYPE).cast(),
            size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &mut size,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(kind)
}

/// Whether `token` is elevated without a UAC split half (for example, the built-in
/// Administrator account with Admin Approval Mode disabled, or UAC disabled).
pub fn token_unsplit_elevated(token: HANDLE) -> std::io::Result<bool> {
    Ok(token_elevated(token)? && token_elevation_type(token)? == TokenElevationTypeDefault)
}

pub fn process_elevated(process: HANDLE) -> Result<bool, String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(err());
        }
        let result = token_elevated(token).map_err(|error| error.to_string());
        CloseHandle(token);
        result
    }
}

/// Whether `process` is elevated as the full half of a UAC split token.
pub fn process_split_elevated(process: HANDLE) -> Result<bool, String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(err());
        }
        let result = (|| {
            Ok(token_elevated(token)? && token_elevation_type(token)? == TokenElevationTypeFull)
        })()
        .map_err(|error: std::io::Error| error.to_string());
        CloseHandle(token);
        result
    }
}
static LOWERING_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process runs with an elevated token. Membership of the Administrators
/// group says nothing about that, so the token is asked directly.
pub fn elevated() -> bool {
    process_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
}

/// Whether a normal instance can be started in place of this elevated one. Only a
/// split token has a normal half: with UAC disabled or the built-in Administrator
/// account every process is elevated, and asking to "lower" could never succeed.
pub fn can_lower() -> bool {
    if LOWERING_FAILED.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let kind = token_elevation_type(token);
        CloseHandle(token);
        matches!(kind, Ok(kind) if kind == TokenElevationTypeFull)
    }
}

/// A desktop shell that is itself elevated offers no normal token either. Remember
/// the failed attempt so every later configuration change does not repeat it.
pub fn lowering_failed() {
    LOWERING_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
}

static RAISE_DECLINED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Record whether the last consent prompt was refused, so that automatic reloads do
/// not ask again after every edit. An explicit reload or restart still retries.
pub fn raise_declined(declined: bool) {
    RAISE_DECLINED.store(declined, std::sync::atomic::Ordering::Relaxed);
}
pub fn raise_was_declined() -> bool {
    RAISE_DECLINED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn can_control_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use std::{
        collections::HashMap,
        time::{Duration, Instant},
    };
    thread_local! {
        static CURRENT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
        static PID_CACHE: std::cell::RefCell<HashMap<u32, (bool, Instant)>> =
            std::cell::RefCell::new(HashMap::new());
    }
    let current = CURRENT.with(|cached| {
        let level = cached
            .get()
            .or_else(|| integrity(unsafe { GetCurrentProcess() }).ok());
        cached.set(level);
        level
    });
    let Some(current) = current else {
        return false;
    };
    let mut pid = 0;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return false;
    }
    let now = Instant::now();
    if let Some(allowed) = PID_CACHE.with_borrow(|cache| {
        cache
            .get(&pid)
            .filter(|(_, at)| now.saturating_duration_since(*at) < Duration::from_secs(2))
            .map(|(allowed, _)| *allowed)
    }) {
        return allowed;
    }
    let allowed = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            false
        } else {
            let target = integrity(process);
            CloseHandle(process);
            target.is_ok_and(|target| target <= current)
        }
    };
    PID_CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 64 {
            cache.retain(|_, (_, at)| now.saturating_duration_since(*at) < Duration::from_secs(2));
            if cache.len() >= 64 {
                cache.clear();
            }
        }
        cache.insert(pid, (allowed, now));
    });
    allowed
}

fn user_sid() -> Result<String, String> {
    unsafe {
        let mut token = null_mut();
        if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) == 0
            && (GetLastError() != ERROR_NO_TOKEN
                || OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0)
        {
            return Err(err());
        }
        let mut length = 0;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length);
        if length < size_of::<TOKEN_USER>() as u32 {
            let error = err();
            CloseHandle(token);
            return Err(error);
        }
        // TOKEN_USER contains a pointer and requires pointer-aligned storage.
        let mut storage = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            length,
            &mut length,
        );
        let error = err();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let user = &*(storage.as_ptr() as *const TOKEN_USER);
        if user.User.Sid.is_null() || IsValidSid(user.User.Sid) == 0 {
            return Err("Invalid user SID".into());
        }
        let mut text = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(err());
        }
        let _text = LocalMemory(text.cast());
        let mut length = 0;
        while *text.add(length) != 0 {
            length += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, length,
        )))
    }
}

/// Allow the same user's normal and elevated processes to coordinate without allowing
/// another user's process to modify the mutex. The medium label avoids no-write-up denial.
pub fn config_mutex() -> Result<HANDLE, String> {
    let sid = user_sid()?;
    user_object(&sid, |attributes| unsafe {
        let name = wide(format!("Local\\WinSizeP.Config.v2.{sid}"));
        CreateMutexExW(
            attributes,
            name.as_ptr(),
            0,
            SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE,
        )
    })
}

/// Create a named single-instance mutex protected with the current user's DACL and
/// medium mandatory label, returning `(handle, last_error)` captured before cleanup.
pub fn instance_mutex(name: &[u16]) -> Result<(HANDLE, u32), (u32, String)> {
    let sid = user_sid().map_err(|error| (0, error))?;
    let sddl = wide(format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err((GetLastError(), err()));
        }
        let _descriptor = LocalMemory(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // A successful CreateMutexExW does not reset the last error; clear it so a new
        // instance never mistakes a stale value for ERROR_ALREADY_EXISTS.
        SetLastError(ERROR_SUCCESS);
        let handle = CreateMutexExW(
            &attributes,
            name.as_ptr(),
            0,
            SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE,
        );
        let status = GetLastError();
        if handle.is_null() {
            Err((
                status,
                std::io::Error::from_raw_os_error(status as i32).to_string(),
            ))
        } else {
            Ok((handle, status))
        }
    }
}

pub fn handoff_event(name: &str) -> Result<usize, String> {
    user_object(&user_sid()?, |attributes| unsafe {
        CreateEventExW(
            attributes,
            wide(name).as_ptr(),
            CREATE_EVENT_MANUAL_RESET,
            SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE,
        )
    })
    .map(|handle| handle as usize)
}

fn user_object(
    sid: &str,
    create: impl FnOnce(&SECURITY_ATTRIBUTES) -> HANDLE,
) -> Result<HANDLE, String> {
    let sddl = wide(format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(err());
        }
        let _descriptor = LocalMemory(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let handle = create(&attributes);
        if handle.is_null() {
            Err(err())
        } else {
            Ok(handle)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_and_unsplit_elevation_partition_elevated_tokens() {
        let current = unsafe { GetCurrentProcess() };
        let is_elevated = process_elevated(current).unwrap();
        let is_split = process_split_elevated(current).unwrap();
        let mut token = null_mut();
        assert_ne!(
            unsafe { OpenProcessToken(current, TOKEN_QUERY, &mut token) },
            0
        );
        let is_unsplit = token_unsplit_elevated(token).unwrap();
        unsafe {
            CloseHandle(token);
        }
        assert_eq!(is_elevated, is_split || is_unsplit);
        assert!(!(is_split && is_unsplit));
        if !is_elevated {
            assert!(!can_lower());
        }
    }
    #[test]
    fn configuration_mutex_can_be_reopened_with_only_required_rights() {
        let first = config_mutex().unwrap();
        let second = config_mutex().unwrap();
        unsafe {
            assert_eq!(WaitForSingleObject(first, 1000), WAIT_OBJECT_0);
            assert_ne!(ReleaseMutex(first), 0);
            assert_eq!(WaitForSingleObject(second, 1000), WAIT_OBJECT_0);
            assert_ne!(ReleaseMutex(second), 0);
            CloseHandle(second);
            CloseHandle(first);
        }
    }
}
