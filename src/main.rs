#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cast;
mod cli;
mod colors;
mod command_prompt;
mod config;
mod config_access;
mod desktop;
mod fonts;
mod framerate;
mod handoff;
mod identity;
mod input;
mod label_text;
mod launch;
mod layout;
mod logon;
mod mouse_cast;
mod neighbors;
mod overlay;
mod preview;
mod resident;
mod security;
mod settings;
mod target_marker;
mod topmost_marker;
mod tray;

use std::{
    io::BufRead,
    os::windows::{
        io::{FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Command, ExitCode, Stdio},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{Recovery::RegisterApplicationRestart, Threading::*},
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub enum ResidentExit {
    Quit,
    Restart(Option<bool>),
}

/// Keep this process available until a restart has been accepted. In particular,
/// denied UAC must return to a functioning resident instead of terminating it.
/// `problem` reports a handoff that already failed before the first run.
fn supervise_resident(
    problem: Option<String>,
    mut run: impl FnMut(Option<&str>) -> Result<ResidentExit, String>,
    mut restart: impl FnMut(Option<bool>) -> Result<(), String>,
) -> Result<(), String> {
    let mut recovery = problem;
    loop {
        match run(recovery.as_deref())? {
            ResidentExit::Quit => return Ok(()),
            ResidentExit::Restart(elevation) => match restart(elevation) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    recovery = Some(format!(
                        "Restart failed; previous permissions restored / 重启失败，已恢复原权限运行: {error}"
                    ))
                }
            },
        }
    }
}

pub fn quote_argument(text: &str) -> String {
    let mut result = String::from("\"");
    let mut slashes = 0;
    for ch in text.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        result.extend(std::iter::repeat_n(
            '\\',
            if ch == '"' { slashes * 2 + 1 } else { slashes },
        ));
        slashes = 0;
        result.push(ch);
    }
    result.extend(std::iter::repeat_n('\\', slashes * 2));
    result.push('"');
    result
}

pub fn elevated_helper(parameters: &str) -> Result<(), String> {
    let exe = desktop::wide(std::env::current_exe().map_err(|error| error.to_string())?);
    let parameters = desktop::wide(parameters);
    // SAFETY: the strings outlive ShellExecuteExW; the returned process handle is closed below.
    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: exe.as_ptr(),
            lpParameters: parameters.as_ptr(),
            nShow: SW_HIDE,
            ..Default::default()
        };
        if ShellExecuteExW(&mut info) == 0 {
            return Err(format!("UAC: {}", desktop::err()));
        }
        if info.hProcess.is_null() {
            return Err("UAC: no helper process / 未启动权限助手".into());
        }
        let waited = wait_process(info.hProcess, std::time::Duration::from_secs(30));
        if let Err(error) = waited {
            // The handle of an elevated helper usually lacks the right to terminate it.
            // The helper therefore ends itself before this wait expires (see the
            // --sync-logon-task arm); this call only covers same-level helpers.
            TerminateProcess(info.hProcess, 1);
            CloseHandle(info.hProcess);
            return Err(error);
        }
        let mut code = 1;
        let ok = GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        if ok == 0 || code != 0 {
            return Err(format!(
                "Autostart update failed / 自动启动更新失败 ({code})"
            ));
        }
    }
    Ok(())
}

/// Wait for our child without starving owned windows or waiting indefinitely.
pub fn wait_process(process: HANDLE, timeout: std::time::Duration) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    let mut deferred = Vec::new();
    let result = loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break Err("Helper timed out / 助手进程超时".into());
        }
        // SAFETY: the process handle is owned by the caller until this returns.
        unsafe {
            match MsgWaitForMultipleObjectsEx(
                1,
                &process,
                remaining.as_millis().min(100) as u32,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            ) {
                WAIT_OBJECT_0 => break Ok(()),
                n if n == WAIT_OBJECT_0 + 1 => {
                    let mut msg = MSG::default();
                    for _ in 0..64 {
                        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                            break;
                        }
                        if msg.hwnd.is_null() {
                            deferred.push(msg);
                        } else {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                WAIT_TIMEOUT => {}
                _ => break Err(desktop::err()),
            }
        }
    };
    // The outer loop owns application thread messages. Preserve them while a
    // synchronous helper is pending instead of discarding them in DispatchMessage.
    for msg in deferred {
        unsafe {
            if msg.message == WM_QUIT {
                PostQuitMessage(msg.wParam as i32);
            } else {
                PostThreadMessageW(GetCurrentThreadId(), msg.message, msg.wParam, msg.lParam);
            }
        }
    }
    result
}

fn launch_unelevated(reopen_settings: bool) -> Result<(), String> {
    launch_resident(false, reopen_settings)
}

fn launch(elevate: bool) -> Result<(), String> {
    if resident::running() {
        return Ok(());
    }
    launch_resident(elevate, false)
}

fn effective_elevation(requested: bool, current_elevated: bool, can_lower: bool) -> bool {
    requested || (current_elevated && !can_lower)
}

fn launch_resident(elevate: bool, reopen: bool) -> Result<(), String> {
    let current_elevated = security::elevated();
    let target_elevated = effective_elevation(elevate, current_elevated, security::can_lower());
    let handoff = handoff::Parent::new()?;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let parameters = format!(
        "--resident-handoff {} {} {}",
        handoff.id,
        u8::from(target_elevated),
        u8::from(reopen)
    );
    let process = if target_elevated && !current_elevated {
        let exe = desktop::wide(&exe);
        let parameters = desktop::wide(&parameters);
        // SAFETY: strings outlive the call and the process handle gains one owner.
        unsafe {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: w!("runas"),
                lpFile: exe.as_ptr(),
                lpParameters: parameters.as_ptr(),
                nShow: SW_HIDE,
                ..Default::default()
            };
            if ShellExecuteExW(&mut info) == 0 {
                return Err(format!("UAC: {}", desktop::err()));
            }
            if info.hProcess.is_null() {
                return Err("No successor process / 未启动新进程".into());
            }
            Some(OwnedHandle::from_raw_handle(info.hProcess))
        }
    } else if !target_elevated && current_elevated {
        launch::unelevated(&exe, &parameters)?
    } else {
        Some(OwnedHandle::from(
            Command::new(exe)
                .raw_arg(&parameters)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?,
        ))
    };
    handoff.wait(process.as_ref())
}

#[cfg(not(debug_assertions))]
fn attach_cli_console() {
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, System::Console::*};
    unsafe {
        let outputs = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|stream| (stream, GetStdHandle(stream)));
        let valid = |handle: windows_sys::Win32::Foundation::HANDLE| {
            !handle.is_null() && handle != INVALID_HANDLE_VALUE
        };
        if outputs.iter().any(|(_, handle)| !valid(*handle))
            && AttachConsole(ATTACH_PARENT_PROCESS) != 0
        {
            for (stream, handle) in outputs {
                if valid(handle) {
                    SetStdHandle(stream, handle);
                }
            }
        }
    }
}

fn run() -> Result<(), String> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let explicit_stdin = args.iter().any(|arg| arg.eq_ignore_ascii_case("--stdin"));
    let redirected = !explicit_stdin
        && args.is_empty()
        && unsafe {
            use windows_sys::Win32::Storage::FileSystem::*;
            let handle = windows_sys::Win32::System::Console::GetStdHandle(
                windows_sys::Win32::System::Console::STD_INPUT_HANDLE,
            );
            match GetFileType(handle) {
                FILE_TYPE_DISK => true,
                // Terminals such as mintty and IDE run buttons hand every child an open,
                // silent pipe. Without arguments that is a request to start the resident,
                // not a pipeline: only a pipe that delivers input promptly counts. A slow
                // producer can pass --stdin.
                FILE_TYPE_PIPE => {
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_millis(300);
                    loop {
                        let mut available = 0;
                        if windows_sys::Win32::System::Pipes::PeekNamedPipe(
                            handle,
                            null_mut(),
                            0,
                            null_mut(),
                            &mut available,
                            null_mut(),
                        ) == 0
                        {
                            // The writer already finished: an empty pipeline, not a launch.
                            break GetLastError() == ERROR_BROKEN_PIPE;
                        }
                        if available > 0 {
                            break true;
                        }
                        if std::time::Instant::now() >= deadline {
                            break false;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                _ => false,
            }
        };
    if explicit_stdin || redirected {
        #[cfg(not(debug_assertions))]
        attach_cli_console();
        let shared: Vec<_> = args
            .into_iter()
            .filter(|arg| !arg.eq_ignore_ascii_case("--stdin"))
            .collect();
        let mut failed = false;
        for (index, line) in std::io::stdin().lock().lines().enumerate() {
            let result = (|| {
                let line = line.map_err(|error| error.to_string())?;
                if line.trim().is_empty() {
                    return Ok(());
                }
                let mut values = if line.trim().parse::<u32>().is_ok() {
                    vec!["--pid".into(), line.trim().into()]
                } else {
                    cli::split(&line)?
                };
                values.extend(shared.iter().cloned());
                execute(&values)
            })();
            if let Err(error) = result {
                eprintln!("stdin:{}: {error}", index + 1);
                failed = true;
            }
        }
        return if failed {
            Err("Some pipeline requests failed / 部分管道请求失败".into())
        } else {
            Ok(())
        };
    }
    execute(&args)
}

fn execute(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    if let Some(first) = args.first_mut() {
        *first = match config::command_name(first).as_str() {
            "version" | "ver" | "--version" | "-v" => "--version".into(),
            "help" | "h" | "--help" | "-h" => "--help".into(),
            _ if first.starts_with("--") => first.to_ascii_lowercase(),
            _ => first.clone(),
        };
    }
    let startup = if args.first().is_some_and(|arg| arg == "--resident-handoff") {
        if args.len() != 4
            || !matches!(args[2].as_str(), "0" | "1")
            || !matches!(args[3].as_str(), "0" | "1")
        {
            return Err("Invalid restart arguments".into());
        }
        let child = handoff::Child::open(&args[1])?;
        if security::elevated() != (args[2] == "1") {
            return Err("Successor has incorrect permissions / 新进程权限不符".into());
        }
        let reopen = args[3] == "1";
        args = vec!["--resident".into()];
        if reopen {
            args.push("--reopen-settings".into());
        }
        Some(child)
    } else {
        None
    };
    let values: Vec<_> = args.iter().map(String::as_str).collect();
    #[cfg(not(debug_assertions))]
    if !matches!(
        values.as_slice(),
        [] | ["--resident"] | ["--resident", "--reopen-settings"] | ["--settings"]
    ) {
        attach_cli_console();
    }
    let path = config::path()?;
    match values.as_slice() {
        ["--shell-launch", exe, parameters] => {
            return launch::shell_helper(std::path::Path::new(exe), parameters);
        }
        ["--version"] => println!("{}", identity::VERSION_TEXT),
        ["--help"] => {
            println!(
                "{}\n\nwinsizep --pid 123 --preset Center\nwinsizep --name notepad.exe --size 900,600 --opacity 80\nwinsizep --stdin [shared options]\n--settings  --check  --version",
                config::load(&path, None)?.console_help_text()
            );
        }
        ["--settings"] => return settings::run(&path),
        ["--sync-logon-task", enabled, elevated, owner]
            if matches!(*enabled, "0" | "1") && matches!(*elevated, "0" | "1") =>
        {
            // The parent gives up after 30 seconds and may then act on a newer edit.
            // A stalled update must not commit after that, so this helper ends first.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(25));
                std::process::exit(1);
            });
            if let Err(error) = logon::sync_direct(*enabled == "1", *elevated == "1", owner) {
                eprintln!("{error}");
                // Private helper protocol: the parent may request consent only for
                // access denial, not for malformed XML or an unavailable service.
                std::process::exit(
                    if error.code() == windows::core::WIN32_ERROR(5).to_hresult() {
                        5
                    } else {
                        1
                    },
                );
            }
            return Ok(());
        }
        ["--check"] => {
            let cfg = config::load(&path, None)?;
            if !cfg.warnings.is_empty() {
                eprintln!(
                    "{}: {}",
                    cfg.tr("Fields restored to defaults", "已恢复默认值的字段"),
                    cfg.warnings.join(", ")
                );
            }
            println!(
                "{} {}",
                cfg.tr("Valid configuration", "配置有效"),
                path.display()
            )
        }
        [] => {
            if !resident::running() {
                // The initial background host chooses permissions from the configuration
                // and can remain resident if consent is refused.
                Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
                    .arg("--resident")
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| e.to_string())?;
            }
        }
        ["--resident"] | ["--resident", "--reopen-settings"] => {
            if startup.is_none() {
                config_access::wait_for_desktop_user()?;
            }
            let requested = config::requested_elevation(&path)?;
            let reopen = values.contains(&"--reopen-settings");
            let mut problem = None;
            if startup.is_none() && requested && !security::elevated() {
                // A canceled prompt must not leave the user without a resident.
                match launch(true) {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        security::raise_declined(true);
                        problem = Some(format!(
                            "Elevation failed; running with normal permissions / 提权失败，以普通权限运行: {error}"
                        ))
                    }
                }
            } else if startup.is_none()
                && !requested
                && security::elevated()
                && security::can_lower()
            {
                // Started elevated by hand, by an installer or by an outdated task. The
                // configuration decides: staying elevated would also register a task that
                // a normal start can no longer update without asking for consent.
                match launch_unelevated(reopen) {
                    Ok(()) => return Ok(()),
                    Err(_) => security::lowering_failed(),
                }
            }
            unsafe {
                RegisterApplicationRestart(w!("--resident"), 0);
            }
            let reopen_settings = std::cell::Cell::new(reopen);
            let mut fallback = None;
            let mut startup = startup;
            return supervise_resident(
                problem,
                |recovery| {
                    let confirmation = startup.take();
                    resident::run(
                        &path,
                        recovery,
                        reopen_settings.replace(false),
                        confirmation.as_ref(),
                        &mut fallback,
                    )
                },
                |elevation| {
                    // A plain restart keeps the configured permissions. Resolving them here
                    // keeps a canceled prompt inside this still-running process.
                    let elevation = elevation.unwrap_or_else(|| {
                        config::requested_elevation(&path).unwrap_or(security::elevated())
                    });
                    if !elevation && security::elevated() && security::can_lower() {
                        let reopen = settings::close_for_restart()?;
                        let result = launch_unelevated(reopen);
                        if result.is_err() {
                            security::lowering_failed();
                            reopen_settings.set(reopen);
                        }
                        result
                    } else {
                        let result = launch(elevation);
                        security::raise_declined(elevation && result.is_err());
                        result
                    }
                },
            );
        }
        _ => {
            let req = cli::parse(&args)?;
            let hwnd = desktop::target(&req.target)?;
            let cfg = config::load(&path, None)?;
            desktop::apply(hwnd, &req, &cfg, &path, desktop::cursor()?)?;
            println!("HWND=0x{:X} OK", hwnd as usize);
        }
    }
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("WinSizeP: {err}");
            if std::env::args()
                .nth(1)
                .is_none_or(|arg| matches!(arg.as_str(), "--resident" | "--settings"))
            {
                // Background launches intentionally have no stderr. Show failures
                // where the user can see them rather than silently losing the tray.
                unsafe {
                    MessageBoxW(
                        null_mut(),
                        desktop::wide(&err).as_ptr(),
                        w!("WinSizeP"),
                        MB_OK | MB_ICONERROR,
                    );
                }
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn denied_elevation_resumes_the_resident_with_a_visible_error() {
        let mut runs = 0;
        let mut requests = 0;
        super::supervise_resident(
            None,
            |recovery| {
                runs += 1;
                if runs == 1 {
                    assert!(recovery.is_none());
                    Ok(super::ResidentExit::Restart(Some(true)))
                } else {
                    assert!(recovery.unwrap().contains("UAC canceled"));
                    Ok(super::ResidentExit::Quit)
                }
            },
            |elevation| {
                requests += 1;
                assert_eq!(elevation, Some(true));
                Err("UAC canceled".into())
            },
        )
        .unwrap();
        assert_eq!((runs, requests), (2, 1));
    }
    #[test]
    fn quotes_windows_paths_without_losing_backslashes_or_quotes() {
        assert_eq!(
            super::quote_argument(r"C:\Program Files\WinSizeP\"),
            "\"C:\\Program Files\\WinSizeP\\\\\""
        );
        assert_eq!(super::quote_argument("a\"b"), "\"a\\\"b\"");
    }
    #[test]
    fn effective_elevation_keeps_unsplit_elevated_sessions_elevated() {
        assert!(!super::effective_elevation(false, false, false));
        assert!(super::effective_elevation(true, false, false));
        assert!(!super::effective_elevation(false, true, true));
        assert!(super::effective_elevation(true, true, true));
        assert!(super::effective_elevation(false, true, false));
        assert!(super::effective_elevation(true, true, false));
    }
}

#[cfg(test)]
mod test_support;
