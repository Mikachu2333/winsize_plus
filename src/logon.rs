use crate::desktop::err;
use windows::{
    Win32::System::{Com::*, TaskScheduler::*, Variant::VARIANT},
    core::{BSTR, Interface},
};
use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn account() -> Result<String, String> {
    let mut account = [0u16; 512];
    let mut size = account.len() as u32;
    if unsafe { GetUserNameExW(NameSamCompatible, account.as_mut_ptr(), &mut size) } == 0 {
        return Err(err());
    }
    Ok(String::from_utf16_lossy(&account[..size as usize]))
}

fn account_sid(owner: &str) -> Result<String, String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::ConvertSidToStringSidW, *},
    };
    let owner = crate::desktop::wide(owner);
    let mut sid_size = 0;
    let mut domain_size = 0;
    let mut kind = 0;
    // SAFETY: SID storage is pointer-aligned and all buffers outlive the Win32 calls.
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            owner.as_ptr(),
            std::ptr::null_mut(),
            &mut sid_size,
            std::ptr::null_mut(),
            &mut domain_size,
            &mut kind,
        );
        if sid_size == 0 {
            return Err(err());
        }
        let mut sid = vec![0usize; (sid_size as usize).div_ceil(size_of::<usize>())];
        let mut domain = vec![0u16; domain_size as usize];
        if LookupAccountNameW(
            std::ptr::null(),
            owner.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sid_size,
            domain.as_mut_ptr(),
            &mut domain_size,
            &mut kind,
        ) == 0
        {
            return Err(err());
        }
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut text) == 0 {
            return Err(err());
        }
        let mut length = 0;
        while *text.add(length) != 0 {
            length += 1;
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(result)
    }
}

fn definition(account: &str, elevated: bool) -> Result<String, String> {
    let account = xml(account);
    let level = if elevated {
        "HighestAvailable"
    } else {
        "LeastPrivilege"
    };
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let exe = xml(exe
        .to_str()
        .ok_or("Invalid executable path / 程序路径无效")?);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger></LogonTrigger></Triggers>
  <Principals><Principal id="Owner"><UserId>{account}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>{level}</RunLevel></Principal></Principals>
  <Settings><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
  <Actions Context="Owner"><Exec><Command>{exe}</Command><Arguments>--resident</Arguments></Exec></Actions>
</Task>"#
    ))
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub fn sync_direct(enabled: bool, elevated: bool, owner: &str) -> Result<(), windows::core::Error> {
    let sid = account_sid(owner).map_err(|message| {
        windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
    })?;
    let name = BSTR::from(format!(
        "{}-{}",
        crate::identity::NAME.replace(' ', "-"),
        owner.replace('!', "!!").replace('\\', "!")
    ));
    let task = if enabled {
        Some(definition(&sid, elevated).map_err(|message| {
            windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
        })?)
    } else {
        None
    };
    sync_task(name, task)
}

fn sync_task(name: BSTR, task: Option<String>) -> windows::core::Result<()> {
    let update = || -> windows::core::Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let _apartment = Apartment;
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty)?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            if let Some(xml) = task {
                let expected = service.NewTask(0)?;
                expected.SetXmlText(&BSTR::from(&xml))?;
                if let Ok(existing) = folder.GetTask(&name)
                    && task_matches(&existing.Definition()?, &expected)?
                {
                    return Ok(());
                }
                let registered = folder.RegisterTask(
                    &name,
                    &BSTR::from(xml),
                    TASK_CREATE_OR_UPDATE.0,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )?;
                if !task_matches(&registered.Definition()?, &expected)? {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "Autostart task verification failed / 自启动任务校验失败",
                    ));
                }
            } else if let Err(error) = folder.DeleteTask(&name, 0)
                && error.code() != windows::core::WIN32_ERROR(2).to_hresult()
            {
                return Err(error);
            }
            Ok(())
        }
    };
    update()
}

fn task_matches(
    actual: &ITaskDefinition,
    expected: &ITaskDefinition,
) -> windows::core::Result<bool> {
    // Normalize account names to SIDs and ignore registration metadata.
    unsafe {
        let principal = actual.Principal()?;
        let mut user = BSTR::new();
        principal.UserId(&mut user)?;
        let normalize = |user: &BSTR| -> windows::core::Result<BSTR> {
            let text = user.display().to_string();
            if text.is_empty() || text.starts_with("S-1-") {
                return Ok(user.clone());
            }
            account_sid(&text).map(BSTR::from).map_err(|message| {
                windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
            })
        };
        principal.SetUserId(&normalize(&user)?)?;
        let triggers = actual.Triggers()?;
        let mut count = 0;
        triggers.Count(&mut count)?;
        for index in 1..=count {
            if let Ok(logon) = triggers.get_Item(index)?.cast::<ILogonTrigger>() {
                let mut trigger_user = BSTR::new();
                logon.UserId(&mut trigger_user)?;
                logon.SetUserId(&normalize(&trigger_user)?)?;
            }
        }
        actual.SetRegistrationInfo(&expected.RegistrationInfo()?)?;
        let mut actual_xml = BSTR::new();
        let mut expected_xml = BSTR::new();
        actual.XmlText(&mut actual_xml)?;
        expected.XmlText(&mut expected_xml)?;
        Ok(actual_xml == expected_xml)
    }
}

/// Run the task update in a child at this process's own level: (exit code, message).
fn update(enabled: bool, elevated: bool, owner: &str) -> Result<(Option<i32>, String), String> {
    use std::{
        io::Read,
        os::windows::{io::AsRawHandle, process::CommandExt},
        process::{Command, Stdio},
    };
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args([
            "--sync-logon-task",
            if enabled { "1" } else { "0" },
            if elevated { "1" } else { "0" },
            owner,
        ])
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let reader = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        })
    });
    if let Err(error) =
        crate::wait_process(child.as_raw_handle(), std::time::Duration::from_secs(30))
    {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        return Err(error);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let error = reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    Ok((status.code(), format!("{} ({status})", error.trim())))
}

pub fn sync(enabled: bool, elevated: bool) -> Result<(), String> {
    // Query the desktop user's SAM account so over-the-shoulder UAC elevation still
    // registers/removes the task for the interactive desktop owner.
    let owner = crate::config_access::run(account)??;
    let failed = |message: String| Err(format!("Autostart / 自动启动: {message}"));
    let helper = |enabled: bool, elevated: bool| {
        crate::elevated_helper(&format!(
            "--sync-logon-task {} {} {}",
            u8::from(enabled),
            u8::from(elevated),
            crate::quote_argument(&owner)
        ))
    };
    match update(enabled, elevated, &owner)? {
        (Some(0), _) => Ok(()),
        (Some(5), _) if !crate::security::elevated() => {
            // An all-user logon trigger needs administrator rights even when the
            // action runs at LeastPrivilege. Matching tasks are left intact above.
            helper(enabled, elevated)
        }
        (_, message) => failed(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_comparison_detects_startup_changes_and_ignores_registration_metadata() {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let _apartment = Apartment;
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).unwrap();
            let xml = definition(&account_sid(&account().unwrap()).unwrap(), true).unwrap();
            let expected = service.NewTask(0).unwrap();
            expected.SetXmlText(&BSTR::from(&xml)).unwrap();
            for (text, matches) in [
                (xml.clone(), true),
                (
                    xml.replacen(
                        &format!(
                            "<UserId>{}</UserId>",
                            account_sid(&account().unwrap()).unwrap()
                        ),
                        &format!("<UserId>{}</UserId>", super::xml(&account().unwrap())),
                        1,
                    ),
                    true,
                ),
                (
                    xml.replace(
                        "<Triggers>",
                        "<RegistrationInfo><URI>\\WinSizeP.Test</URI></RegistrationInfo><Triggers>",
                    ),
                    true,
                ),
                (xml.replace("HighestAvailable", "LeastPrivilege"), false),
                (xml.replace("--resident", "--settings"), false),
                (xml.replace("<Command>", "<Command>C:\\Other\\"), false),
                (
                    xml.replace("<Settings>", "<Settings><Enabled>false</Enabled>"),
                    false,
                ),
                (
                    xml.replace("<LogonTrigger>", "<LogonTrigger><Enabled>false</Enabled>"),
                    false,
                ),
                (
                    xml.replace(
                        "<LogonTrigger>",
                        &format!(
                            "<LogonTrigger><UserId>{}</UserId>",
                            account_sid(&account().unwrap()).unwrap()
                        ),
                    ),
                    false,
                ),
            ] {
                let actual = service.NewTask(0).unwrap();
                actual.SetXmlText(&BSTR::from(&text)).unwrap();
                assert_eq!(task_matches(&actual, &expected).unwrap(), matches, "{text}");
            }
        }
    }

    #[test]
    #[ignore = "creates and removes one disabled temporary task"]
    fn temporary_task_round_trip_matches_and_repairs() {
        let name = BSTR::from(format!("WinSizeP.Test.Sync.{}", std::process::id()));
        struct Cleanup(BSTR);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = sync_task(self.0.clone(), None);
            }
        }
        let _cleanup = Cleanup(name.clone());
        let xml = definition(
            &account_sid(&account().unwrap()).unwrap(),
            crate::security::elevated(),
        )
        .unwrap()
        .replace("<Settings>", "<Settings><Enabled>false</Enabled>");
        sync_task(name.clone(), Some(xml.clone())).unwrap();
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let _apartment = Apartment;
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).unwrap();
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty).unwrap();
            let folder = service.GetFolder(&BSTR::from("\\")).unwrap();
            let expected = service.NewTask(0).unwrap();
            expected.SetXmlText(&BSTR::from(&xml)).unwrap();
            let actual = folder.GetTask(&name).unwrap().Definition().unwrap();
            let matches = task_matches(&actual, &expected).unwrap();
            let mut actual_xml = BSTR::new();
            let mut expected_xml = BSTR::new();
            actual.XmlText(&mut actual_xml).unwrap();
            expected.XmlText(&mut expected_xml).unwrap();
            assert!(
                matches,
                "actual: {}\nexpected: {}",
                actual_xml.display(),
                expected_xml.display()
            );
            sync_task(name.clone(), Some(xml.replace("--resident", "--settings"))).unwrap();
            assert!(
                !task_matches(
                    &folder.GetTask(&name).unwrap().Definition().unwrap(),
                    &expected
                )
                .unwrap()
            );
            sync_task(name.clone(), Some(xml)).unwrap();
            assert!(
                task_matches(
                    &folder.GetTask(&name).unwrap().Definition().unwrap(),
                    &expected
                )
                .unwrap()
            );
            let legacy = definition(
                &account_sid(&account().unwrap()).unwrap(),
                crate::security::elevated(),
            )
            .unwrap()
            .replace("<Settings>", "<Settings><Enabled>false</Enabled>")
            .replace(
                "<LogonTrigger>",
                &format!(
                    "<LogonTrigger><UserId>{}</UserId>",
                    account_sid(&account().unwrap()).unwrap()
                ),
            );
            sync_task(name.clone(), Some(legacy)).unwrap();
            let mut desired = BSTR::new();
            expected.XmlText(&mut desired).unwrap();
            sync_task(name.clone(), Some(desired.display().to_string())).unwrap();
            assert!(
                task_matches(
                    &folder.GetTask(&name).unwrap().Definition().unwrap(),
                    &expected
                )
                .unwrap()
            );
        }
    }

    fn temporary_name() -> BSTR {
        BSTR::from(format!(
            "WinSizeP.Test.DeElevation.{}",
            std::env::current_exe()
                .unwrap()
                .file_stem()
                .unwrap()
                .to_string_lossy()
        ))
    }
    fn probe_path(operation: &str) -> std::path::PathBuf {
        std::env::current_exe()
            .unwrap()
            .with_file_name(format!("logon-{operation}-probe.txt"))
    }
    fn temporary_definition(elevated: bool) -> String {
        let owner = account_sid(&account().unwrap()).unwrap();
        definition(&owner, elevated)
            .unwrap()
            .replace("<Settings>", "<Settings><Enabled>false</Enabled>")
    }
    fn wait_probe(operation: &str) -> String {
        let path = probe_path(operation);
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }
        crate::launch::unelevated(
            &std::env::current_exe().unwrap(),
            &format!("--exact logon::tests::normal_{operation}_probe --ignored --nocapture"),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !path.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::read_to_string(path).expect("Normal task probe did not finish")
    }
    #[test]
    #[ignore = "normal helper for the temporary task permission test"]
    fn normal_deletion_probe() {
        assert!(
            !crate::security::process_elevated(unsafe {
                windows_sys::Win32::System::Threading::GetCurrentProcess()
            })
            .unwrap()
        );
        assert!(!crate::security::elevated() && !crate::security::can_lower());
        let result = sync_task(temporary_name(), None);
        std::fs::write(probe_path("deletion"), format!("{result:?}")).unwrap();
    }
    #[test]
    #[ignore = "normal helper verifies an existing disabled WinSizeP.Test task"]
    fn normal_verification_probe() {
        assert!(
            !crate::security::process_elevated(unsafe {
                windows_sys::Win32::System::Threading::GetCurrentProcess()
            })
            .unwrap()
        );
        let result = sync_task(temporary_name(), Some(temporary_definition(false)));
        std::fs::write(probe_path("verification"), format!("{result:?}")).unwrap();
    }
    #[test]
    #[ignore = "requires administrator rights; creates and removes one disabled WinSizeP.Test task"]
    fn elevated_task_can_be_verified_normally_after_run_level_change() {
        assert!(
            crate::security::process_elevated(unsafe {
                windows_sys::Win32::System::Threading::GetCurrentProcess()
            })
            .unwrap(),
            "Run this test from an elevated process"
        );
        assert!(crate::security::elevated());
        println!("split token (can lower): {}", crate::security::can_lower());
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = sync_task(temporary_name(), None);
            }
        }
        let _cleanup = Cleanup;
        sync_task(temporary_name(), Some(temporary_definition(true))).unwrap();
        let deletion = wait_probe("deletion");
        println!("normal deletion of administrator-created task: {deletion}");
        assert!(
            deletion.contains("80070005"),
            "Expected AccessDenied, got {deletion}"
        );
        sync_task(temporary_name(), Some(temporary_definition(false))).unwrap();
        let verification = wait_probe("verification");
        println!("normal verification after administrator changed run level: {verification}");
        assert_eq!(verification, "Ok(())");
    }
    #[test]
    fn task_definition_triggers_on_any_logon_and_preserves_owner_and_run_level() {
        for (elevated, level) in [(false, "LeastPrivilege"), (true, "HighestAvailable")] {
            let xml = super::definition("DOMAIN\\User & Name", elevated).unwrap();
            assert!(xml.contains(&format!("<RunLevel>{level}</RunLevel>")));
            assert!(xml.contains("DOMAIN\\User &amp; Name"));
            assert!(xml.contains("<Triggers><LogonTrigger></LogonTrigger></Triggers>"));
            assert!(xml.contains("<Arguments>--resident</Arguments>"));
        }
    }
}
