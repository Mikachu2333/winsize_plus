//! Configuration operations always use the interactive user's ordinary token.
use std::{
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{SystemInformation::GetSystemDirectoryW, Threading::*},
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

fn token(process: HANDLE) -> io::Result<OwnedHandle> {
    let mut handle = null_mut();
    // SAFETY: the returned token is owned exactly once; process remains live for this call.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY | TOKEN_DUPLICATE, &mut handle) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn ordinary(token: HANDLE) -> io::Result<bool> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut length = 0;
    // SAFETY: both outputs are initialized, correctly sized and aligned.
    if unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if elevation.TokenIsElevated != 0 {
        return Ok(false);
    }
    let mut size = 0;
    unsafe { GetTokenInformation(token, TokenIntegrityLevel, null_mut(), 0, &mut size) };
    if size < size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: pointer-aligned storage owns the complete TOKEN_MANDATORY_LABEL and SID.
    unsafe {
        if GetTokenInformation(
            token,
            TokenIntegrityLevel,
            storage.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sid = (*(storage.as_ptr() as *const TOKEN_MANDATORY_LABEL))
            .Label
            .Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return Err(io::Error::other("Invalid integrity SID"));
        }
        let count_ptr = GetSidSubAuthorityCount(sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return Err(io::Error::other("Invalid integrity SID"));
        }
        let authority = GetSidSubAuthority(sid, u32::from(*count_ptr - 1));
        if authority.is_null() {
            return Err(io::Error::other("Invalid integrity SID"));
        }
        Ok(*authority <= 0x2000)
    }
}

fn desktop_token_allowed(is_ordinary: bool, is_unsplit_elevated: bool) -> bool {
    is_ordinary || is_unsplit_elevated
}

/// Accept an ordinary (non-elevated, medium-or-lower integrity) token, or an
/// elevated token that has no UAC split half (the built-in Administrator account
/// with Admin Approval Mode disabled, or UAC disabled).
fn desktop_token_usable(token: HANDLE) -> io::Result<bool> {
    let is_ordinary = ordinary(token)?;
    let is_unsplit = !is_ordinary && crate::security::token_unsplit_elevated(token)?;
    Ok(desktop_token_allowed(is_ordinary, is_unsplit))
}

fn token_user(token: HANDLE) -> io::Result<Vec<usize>> {
    let mut length = 0;
    // SAFETY: querying the required size first; pointer-aligned storage holds TOKEN_USER.
    unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length) };
    if length < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(storage)
}

fn same_user(first: HANDLE, second: HANDLE) -> io::Result<bool> {
    let first = token_user(first)?;
    let second = token_user(second)?;
    // SAFETY: both buffers contain valid TOKEN_USER structures while EqualSid runs.
    unsafe {
        let a = (*(first.as_ptr() as *const TOKEN_USER)).User.Sid;
        let b = (*(second.as_ptr() as *const TOKEN_USER)).User.Sid;
        Ok(!a.is_null()
            && !b.is_null()
            && IsValidSid(a) != 0
            && IsValidSid(b) != 0
            && EqualSid(a, b) != 0)
    }
}

fn direct_launch_allowed(
    current_ordinary: bool,
    current_unsplit: bool,
    target_unsplit: bool,
    is_same_user: bool,
) -> bool {
    current_ordinary || (current_unsplit && target_unsplit && is_same_user)
}

fn can_launch_directly(current: HANDLE, target: HANDLE) -> io::Result<bool> {
    if ordinary(current)? {
        return Ok(true);
    }
    let current_unsplit = crate::security::token_unsplit_elevated(current)?;
    let target_unsplit = current_unsplit && crate::security::token_unsplit_elevated(target)?;
    let is_same_user = target_unsplit && same_user(current, target)?;
    Ok(direct_launch_allowed(
        false,
        current_unsplit,
        target_unsplit,
        is_same_user,
    ))
}

fn can_impersonate(token: HANDLE) -> io::Result<bool> {
    let mut kind = 0;
    let mut length = 0;
    // SAFETY: token is live and the outputs have the Win32 types and sizes requested.
    unsafe {
        if GetTokenInformation(
            token,
            TokenType,
            (&mut kind as *mut TOKEN_TYPE).cast(),
            size_of::<TOKEN_TYPE>() as u32,
            &mut length,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if kind == TokenPrimary {
            return Ok(true);
        }
        let mut level = 0;
        if GetTokenInformation(
            token,
            TokenImpersonationLevel,
            (&mut level as *mut SECURITY_IMPERSONATION_LEVEL).cast(),
            size_of::<SECURITY_IMPERSONATION_LEVEL>() as u32,
            &mut length,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(level >= SecurityImpersonation)
    }
}

fn shell_token() -> io::Result<Option<OwnedHandle>> {
    let mut pid = 0;
    // SAFETY: the window and process are queried synchronously; handles are owned once.
    unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
    if pid == 0 {
        return Ok(None);
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            // Explorer exited between the window lookup and OpenProcess.
            return Ok(None);
        }
        return Err(error);
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let shell = token(process.as_raw_handle())?;
    if desktop_token_usable(shell.as_raw_handle())? {
        Ok(Some(shell))
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Desktop shell is elevated / 桌面外壳以管理员权限运行",
        ))
    }
}

fn linked_token(current: HANDLE) -> io::Result<Option<OwnedHandle>> {
    let mut linked = TOKEN_LINKED_TOKEN::default();
    let mut length = 0;
    // SAFETY: GetTokenInformation returns a separately owned linked-token handle.
    if unsafe {
        GetTokenInformation(
            current,
            TokenLinkedToken,
            (&mut linked as *mut TOKEN_LINKED_TOKEN).cast(),
            size_of::<TOKEN_LINKED_TOKEN>() as u32,
            &mut length,
        )
    } != 0
        && !linked.LinkedToken.is_null()
    {
        let linked = unsafe { OwnedHandle::from_raw_handle(linked.LinkedToken) };
        // Without SeTcbPrivilege this can be an identification-only token. It cannot
        // be upgraded to SecurityImpersonation by DuplicateTokenEx (error 1346).
        if ordinary(linked.as_raw_handle())? && can_impersonate(linked.as_raw_handle())? {
            return Ok(Some(linked));
        }
    }
    Ok(None)
}

fn normal_token() -> io::Result<OwnedHandle> {
    normal_token_with_shell(
        token(unsafe { GetCurrentProcess() })?,
        shell_token,
        Duration::from_secs(10),
    )
}

/// Logon tasks can start minutes before Explorer on a busy machine. Wait before
/// launching a successor, so its initialization watchdog only covers startup work.
/// Later configuration operations retain their short timeout.
pub fn wait_for_desktop_user() -> Result<(), String> {
    let wait = || {
        normal_token_with_shell(
            token(unsafe { GetCurrentProcess() })?,
            shell_token,
            Duration::from_secs(6 * 60),
        )
    };
    wait()
        .map(|_| ())
        .map_err(|error| format!("Waiting for desktop user / 等待桌面用户就绪: {error}"))
}

fn normal_token_with_shell(
    current: OwnedHandle,
    mut shell: impl FnMut() -> io::Result<Option<OwnedHandle>>,
    timeout: Duration,
) -> io::Result<OwnedHandle> {
    if ordinary(current.as_raw_handle())? {
        return Ok(current);
    }
    // The desktop owner can differ from the administrator who supplied UAC credentials.
    let shell_error = match shell() {
        Ok(Some(shell)) => return Ok(shell),
        Ok(None) => None,
        Err(error) => Some(error),
    };
    // An elevated desktop shell is refused above, but this process may still hold its
    // own ordinary linked token; try that before surfacing the shell failure.
    if let Some(linked) = linked_token(current.as_raw_handle())? {
        return Ok(linked);
    }
    if let Some(error) = shell_error {
        return Err(error);
    }
    // A logon task can run before Explorer creates its desktop window. Keep this
    // below the resident initialization watchdog and retry only a missing shell.
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Timed out waiting for the desktop user's ordinary token / 等待桌面用户的普通权限令牌超时",
            ));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
        if let Some(shell) = shell()? {
            return Ok(shell);
        }
    }
}

fn duplicate(token: HANDLE, kind: TOKEN_TYPE) -> io::Result<OwnedHandle> {
    let rights = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | if kind == TokenPrimary {
            TOKEN_ASSIGN_PRIMARY
        } else {
            TOKEN_IMPERSONATE
        };
    let mut copy = null_mut();
    // SAFETY: token is live; the duplicated handle has a single OwnedHandle owner.
    if unsafe {
        DuplicateTokenEx(
            token,
            rights,
            null(),
            SecurityImpersonation,
            kind,
            &mut copy,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(copy) })
}

/// No GUI callbacks run on this short-lived worker. Its impersonation token expires
/// with the thread, including on errors and unwinding; it is never reused for other work.
pub fn run<T: Send>(action: impl FnOnce() -> T + Send) -> Result<T, String> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("config-user".into())
            .spawn_scoped(scope, || {
                let token =
                    normal_token().map_err(|e| format!("Ordinary configuration token: {e}"))?;
                let impersonation = duplicate(token.as_raw_handle(), TokenImpersonation)
                    .map_err(|e| format!("DuplicateTokenEx (configuration): {e}"))?;
                // SAFETY: this worker owns the impersonation token and runs no message loop.
                if unsafe { SetThreadToken(null(), impersonation.as_raw_handle()) } == 0 {
                    return Err(format!(
                        "SetThreadToken (configuration): {}",
                        io::Error::last_os_error()
                    ));
                }
                Ok(action())
            })
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "Configuration worker failed / 配置操作线程失败".to_owned())?
    })
}

#[cfg(test)]
fn read(path: &Path) -> Result<Vec<u8>, String> {
    run(|| std::fs::read(path))?.map_err(|e| error(path, &e.to_string()))
}

pub fn error(path: &Path, reason: &str) -> String {
    format!(
        "Configuration access with normal user permissions failed / 普通用户权限无法访问配置文件 {}: {reason}",
        path.display()
    )
}

pub fn watch(path: &Path) -> Result<usize, String> {
    run(|| {
        use windows_sys::Win32::Storage::FileSystem::*;
        // SAFETY: the name lives through the call; the caller owns a successful handle.
        let handle = unsafe {
            FindFirstChangeNotificationW(
                crate::desktop::wide(path).as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_SIZE,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            Err(error(path, &io::Error::last_os_error().to_string()))
        } else {
            Ok(handle as usize)
        }
    })?
}

fn editor() -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])).join("notepad.exe"))
}

pub fn open(path: &Path) -> Result<(), String> {
    // Verify access before launching an editor; never delegate an elevated file read.
    read(path)?;
    let exe = editor().map_err(|e| e.to_string())?;
    let parameters = crate::quote_argument(
        path.to_str()
            .ok_or("Invalid configuration path / 配置路径无效")?,
    );
    crate::launch::unelevated(&exe, &parameters)
        .map(|_| ())
        .map_err(|e| error(path, &e))
}

/// Start a process with the same desktop user identity used for configuration access.
pub fn launch(exe: &Path, parameters: &str) -> Result<OwnedHandle, String> {
    use std::os::windows::process::CommandExt;
    let user_token = normal_token().map_err(|e| e.to_string())?;
    let current = token(unsafe { GetCurrentProcess() }).map_err(|e| e.to_string())?;
    if can_launch_directly(current.as_raw_handle(), user_token.as_raw_handle())
        .map_err(|e| e.to_string())?
    {
        return std::process::Command::new(exe)
            .raw_arg(parameters)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(OwnedHandle::from)
            .map_err(|e| e.to_string());
    }
    let primary = duplicate(user_token.as_raw_handle(), TokenPrimary)
        .map_err(|e| format!("Duplicate ordinary primary token: {e}"))?;
    let exe_text = exe.to_str().ok_or("Invalid editor path")?;
    let mut command =
        crate::desktop::wide(format!("{} {parameters}", crate::quote_argument(exe_text),));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: the primary token is verified ordinary; all strings live through creation.
    if unsafe {
        CreateProcessWithTokenW(
            primary.as_raw_handle(),
            0,
            crate::desktop::wide(exe).as_ptr(),
            command.as_mut_ptr(),
            CREATE_NO_WINDOW,
            null(),
            null(),
            &startup,
            &mut child,
        )
    } == 0
    {
        return Err(format!(
            "CreateProcessWithTokenW: {}",
            io::Error::last_os_error()
        ));
    }
    unsafe {
        CloseHandle(child.hThread);
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(child.hProcess) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_worker_has_an_ordinary_token_and_does_not_change_the_caller() {
        let before = crate::security::elevated();
        let unsplit = crate::security::token_unsplit_elevated(
            token(unsafe { GetCurrentProcess() })
                .unwrap()
                .as_raw_handle(),
        )
        .unwrap();
        let worker = run(move || unsafe {
            let mut token = null_mut();
            assert_ne!(
                OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token),
                0
            );
            let token = OwnedHandle::from_raw_handle(token);
            if unsplit {
                desktop_token_usable(token.as_raw_handle()).unwrap()
            } else {
                ordinary(token.as_raw_handle()).unwrap()
            }
        })
        .unwrap();
        assert!(worker);
        assert_eq!(crate::security::elevated(), before);
        assert_eq!(
            run(|| Err::<(), _>("expected failure")).unwrap(),
            Err("expected failure")
        );
        assert!(run(|| 42).is_ok());
    }

    #[test]
    fn unsplit_elevated_desktop_token_is_accepted_without_weakening_split_or_ots_checks() {
        assert!(desktop_token_allowed(true, false));
        assert!(desktop_token_allowed(false, true));
        assert!(!desktop_token_allowed(false, false));

        // Ordinary processes always launch directly.
        assert!(direct_launch_allowed(true, false, false, false));
        // Built-in Administrator (Admin Approval Mode off) or UAC off: same unsplit user.
        assert!(direct_launch_allowed(false, true, true, true));
        // Over-the-shoulder built-in Administrator on an ordinary user's desktop must NOT launch directly.
        assert!(!direct_launch_allowed(false, true, false, false));
        assert!(!direct_launch_allowed(false, true, true, false));
        // Split-token elevated process must never launch directly.
        assert!(!direct_launch_allowed(false, false, false, true));
        assert!(!direct_launch_allowed(false, false, true, true));

        let current = token(unsafe { GetCurrentProcess() }).unwrap();
        let copy = duplicate(current.as_raw_handle(), TokenImpersonation).unwrap();
        assert!(same_user(current.as_raw_handle(), copy.as_raw_handle()).unwrap());
    }

    #[test]
    fn editor_path_is_absolute_and_cannot_resolve_beside_the_application() {
        let editor = editor().unwrap();
        assert!(editor.is_absolute());
        assert_eq!(editor.file_name().unwrap(), "notepad.exe");
        assert_ne!(editor.parent(), std::env::current_exe().unwrap().parent());
    }

    #[test]
    fn config_permission_errors_include_the_file_and_leave_pending_contents_intact() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::current_dir()
            .unwrap()
            .join("target/config-access-test");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("locked.toml");
        std::fs::write(&path, crate::config::help()).unwrap();
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let error = read(&path).unwrap_err();
        assert!(error.contains("普通用户权限"), "{error}");
        assert!(error.contains("locked.toml"), "{error}");
        drop(locked);
        assert_eq!(read(&path).unwrap(), crate::config::help().as_bytes());
    }

    #[test]
    fn identification_token_is_rejected_before_impersonation() {
        let current = token(unsafe { GetCurrentProcess() }).unwrap();
        assert!(can_impersonate(current.as_raw_handle()).unwrap());
        let mut identified = null_mut();
        // SAFETY: all outputs are initialized; the duplicate is adopted exactly once.
        unsafe {
            assert_ne!(
                DuplicateTokenEx(
                    current.as_raw_handle(),
                    TOKEN_QUERY | TOKEN_DUPLICATE,
                    null(),
                    SecurityIdentification,
                    TokenImpersonation,
                    &mut identified,
                ),
                0,
                "{}",
                io::Error::last_os_error()
            );
        }
        let identified = unsafe { OwnedHandle::from_raw_handle(identified) };
        assert!(!can_impersonate(identified.as_raw_handle()).unwrap());
        assert_eq!(
            duplicate(identified.as_raw_handle(), TokenImpersonation)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_BAD_IMPERSONATION_LEVEL as i32)
        );
        let impersonation = duplicate(current.as_raw_handle(), TokenImpersonation).unwrap();
        assert!(can_impersonate(impersonation.as_raw_handle()).unwrap());
    }

    #[test]
    #[ignore = "requires elevation and Explorer; simulates a desktop that is not ready at logon"]
    fn elevated_configuration_waits_for_desktop_and_times_out_if_missing() {
        assert!(crate::security::elevated());
        let current = || token(unsafe { GetCurrentProcess() }).unwrap();
        assert!(
            linked_token(current().as_raw_handle()).unwrap().is_none(),
            "This regression probe needs an identification-only or unavailable linked token"
        );
        let mut attempts = 0;
        let selected = normal_token_with_shell(
            current(),
            || {
                attempts += 1;
                if attempts <= 3 {
                    Ok(None)
                } else {
                    shell_token()
                }
            },
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(attempts, 4);
        if crate::security::can_lower() {
            assert!(ordinary(selected.as_raw_handle()).unwrap());
        } else {
            assert!(desktop_token_usable(selected.as_raw_handle()).unwrap());
        }
        let impersonation = duplicate(selected.as_raw_handle(), TokenImpersonation).unwrap();
        std::thread::scope(|scope| {
            scope
                .spawn(|| unsafe {
                    assert_ne!(
                        SetThreadToken(null(), impersonation.as_raw_handle()),
                        0,
                        "{}",
                        io::Error::last_os_error()
                    );
                    crate::security::config_mutex()
                        .map(|handle| CloseHandle(handle))
                        .unwrap();
                })
                .join()
                .unwrap()
        });

        let timeout = normal_token_with_shell(current(), || Ok(None), Duration::ZERO).unwrap_err();
        assert_eq!(timeout.kind(), io::ErrorKind::TimedOut);
        let denied = normal_token_with_shell(
            current(),
            || Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32)),
            Duration::from_secs(10),
        )
        .unwrap_err();
        assert_eq!(denied.raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
    }

    #[test]
    #[ignore = "requires elevation; creates and removes only a protected temporary configuration"]
    fn elevated_configuration_access_still_obeys_normal_user_permissions() {
        use windows_sys::{Win32::Storage::FileSystem::*, core::w};
        assert!(crate::security::elevated(), "Run this probe elevated");
        configuration_worker_has_an_ordinary_token_and_does_not_change_the_caller();
        let writable = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("normal-config-probe-{}.toml", std::process::id()));
        let loaded = crate::config::load_snapshot(&writable, None).unwrap();
        let mut draft = loaded.document;
        draft["general"]["preview_mode"] = toml_edit::value("off");
        crate::config::save_settings(&writable, &loaded.text, &draft).unwrap();
        assert_eq!(
            crate::config::load(&writable, None).unwrap().preview_mode,
            "off"
        );
        std::fs::remove_file(writable).unwrap();
        let folder = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("config-permission-probe-{}", std::process::id()));
        let mut descriptor = null_mut();
        unsafe {
            assert_ne!(windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
                windows_sys::Win32::Security::Authorization::SDDL_REVISION_1,
                &mut descriptor, null_mut(),
            ), 0);
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(crate::desktop::wide(&folder).as_ptr(), &attributes);
            let error = io::Error::last_os_error();
            LocalFree(descriptor);
            assert_ne!(created, 0, "{error}");
        }
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(folder.clone());
        let path = folder.join("config.toml");
        let original = crate::config::help();
        std::fs::write(&path, original).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
        assert!(read(&path).is_err());
        assert!(crate::config::read_settings(&path).is_err());
        assert!(crate::config::requested_elevation(&path).is_err());
        assert!(crate::config::load_snapshot(&path, None).is_err());
        let mut draft = original.parse::<toml_edit::DocumentMut>().unwrap();
        draft["general"]["preview"] = toml_edit::value(false);
        assert!(crate::config::save_settings(&path, original, &draft).is_err());
        assert!(open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
        let new_path = folder.join("new.toml");
        assert!(crate::config::load_snapshot(&new_path, None).is_err());
        assert!(!new_path.exists());
        assert!(crate::security::elevated());
    }
}
