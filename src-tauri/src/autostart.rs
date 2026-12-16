use serde::Serialize;
use std::{ffi::OsString, path::Path};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    enabled: bool,
    current_executable: bool,
}

// --background is retained as a legacy autostart marker.
pub fn autostart_requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter().any(|arg| arg == "--autostart" || arg == "--background")
}

fn command(executable: &Path) -> Result<String, String> {
    let path = executable.to_str().ok_or("Couldn't read Copyloom's path.")?;
    if !executable.is_absolute() || path.contains(['"', '\0']) {
        return Err("Copyloom's path can't be used to start with Windows.".into());
    }
    let command = format!("\"{}\" --autostart", path);
    if command.encode_utf16().count() > 260 {
        return Err("The path is too long for starting with Windows. Move the app to a shorter path.".into());
    }
    Ok(command)
}

#[cfg(windows)]
mod registry {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS}, System::Registry::*};
    pub const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(Some(0)).collect() }
    struct Key(HKEY);
    impl Drop for Key { fn drop(&mut self) { unsafe { RegCloseKey(self.0); } } }

    fn read_value(root: HKEY, subkey: &str, name: &str) -> Result<Option<String>, String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let mut bytes = 0;
        let result = unsafe { RegGetValueW(root, subkey.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut bytes) };
        if result == ERROR_FILE_NOT_FOUND { return Ok(None); }
        if result != ERROR_SUCCESS || bytes > 16_384 || bytes % 2 != 0 { return Err("Couldn't read Windows' startup entries.".into()); }
        let mut data = vec![0u16; (bytes as usize / 2).max(1)];
        let result = unsafe { RegGetValueW(root, subkey.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), data.as_mut_ptr().cast(), &mut bytes) };
        if result != ERROR_SUCCESS { return Err("Couldn't read Windows' startup entries.".into()); }
        let end = data.iter().position(|value| *value == 0).unwrap_or(data.len());
        String::from_utf16(&data[..end]).map(Some).map_err(|_| "Windows' startup entry contains an invalid path.".into())
    }

    pub fn read(subkey: &str) -> Result<Option<String>, String> { read_value(HKEY_CURRENT_USER, subkey, "Copyloom") }

    /// Task Manager's Startup apps switch for the Run entry.
    pub const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
    /// True when Task Manager has the Run entry switched off: an odd first byte (2 = on, 3 = off).
    pub fn switched_off(subkey: &str) -> Result<bool, String> {
        let (subkey, name) = (wide(subkey), wide("Copyloom"));
        let mut data = [0u8; 12]; let mut bytes = data.len() as u32;
        let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, subkey.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, null_mut(), data.as_mut_ptr().cast(), &mut bytes) };
        if result == ERROR_FILE_NOT_FOUND { return Ok(false); }
        if result != ERROR_SUCCESS || bytes == 0 { return Err("Couldn't read Windows' startup entries.".into()); }
        Ok(data[0] & 1 == 1)
    }

    pub fn is_installed(executable: &std::path::Path) -> Result<bool, String> {
        let actual = std::fs::canonicalize(executable).map_err(|_| "Couldn't read the app's path.")?;
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            if let Some(location) = read_value(root, "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Copyloom", "InstallLocation")? {
                let installed = std::path::Path::new(location.trim_matches('"')).join("copyloom.exe");
                if let Ok(installed) = std::fs::canonicalize(installed) {
                    if installed.to_string_lossy().to_lowercase() == actual.to_string_lossy().to_lowercase() { return Ok(true); }
                }
            }
        }
        Ok(false)
    }

    pub fn reconcile(subkey: &str, expected: &str, installed: bool) -> Result<super::Status, String> {
        let mut saved = read(subkey)?;
        let enabled = saved.as_ref().is_some_and(|value| !value.is_empty());
        if installed && enabled && saved.as_deref() != Some(expected) {
            write(subkey, expected, true)?; saved = Some(expected.into());
        }
        Ok(super::Status { enabled, current_executable: saved.as_deref() == Some(expected) })
    }

    pub fn write(subkey: &str, command: &str, enabled: bool) -> Result<(), String> {
        let subkey_wide = wide(subkey);
        let name = wide("Copyloom");
        let mut handle = null_mut();
        let result = unsafe {
            if enabled { RegCreateKeyExW(HKEY_CURRENT_USER, subkey_wide.as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, null(), &mut handle, null_mut()) }
            else { RegOpenKeyExW(HKEY_CURRENT_USER, subkey_wide.as_ptr(), 0, KEY_SET_VALUE, &mut handle) }
        };
        if !enabled && result == ERROR_FILE_NOT_FOUND { return Ok(()); }
        if result != ERROR_SUCCESS { return Err("Windows did not allow the startup setting to change.".into()); }
        let key = Key(handle);
        let result = unsafe {
            if enabled {
                let data = wide(command);
                RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
            } else { RegDeleteValueW(key.0, name.as_ptr()) }
        };
        if result != ERROR_SUCCESS && (enabled || result != ERROR_FILE_NOT_FOUND) { return Err("Couldn't save the startup setting in Windows.".into()); }
        let saved = read(subkey)?;
        if (enabled && saved.as_deref() != Some(command)) || (!enabled && saved.is_some()) { return Err("Windows couldn't confirm the startup setting. Try again.".into()); }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        struct Cleanup(String);
        impl Drop for Cleanup { fn drop(&mut self) { unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()); } } }
        #[test]
        fn registration_survives_readback_and_disable_preserves_other_values() {
            // Never touch the real Windows Run key in tests.
            let cleanup = Cleanup(format!("Software\\CopyloomTests\\{}", uuid::Uuid::new_v4()));
            let path = &cleanup.0;
            assert!(read(path).unwrap().is_none());
            let command = super::super::command(Path::new("C:\\Program Files\\Copyloom\\copyloom.exe")).unwrap();
            write(path, &command, true).unwrap();
            assert_eq!(read(path).unwrap().as_deref(), Some(command.as_str()));
            let mut raw = null_mut();
            assert_eq!(unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, KEY_SET_VALUE, &mut raw) }, ERROR_SUCCESS);
            let key = Key(raw);
            let data = wide("keep");
            assert_eq!(unsafe { RegSetValueExW(key.0, wide("Unrelated").as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) }, ERROR_SUCCESS);
            drop(key);
            write(path, &command, false).unwrap();
            assert!(read(path).unwrap().is_none());
            write(path, &command, false).unwrap();
            let mut bytes = 0;
            assert_eq!(unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(path).as_ptr(), wide("Unrelated").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut bytes) }, ERROR_SUCCESS);
            write(path, &command.replace("copyloom.exe", "copyloom-new.exe"), true).unwrap();
            assert!(read(path).unwrap().unwrap().contains("copyloom-new.exe"));
        }
        #[test]
        fn repairs_enabled_registration_but_preserves_disabled_and_development_runs() {
            let cleanup = Cleanup(format!("Software\\CopyloomTests\\{}", uuid::Uuid::new_v4())); let path = &cleanup.0;
            let old = "\"C:\\old\\copyloom.exe\" --background";
            let current = "\"C:\\Program Files\\Copyloom\\copyloom.exe\" --autostart";
            assert!(!reconcile(path, current, true).unwrap().enabled); assert!(read(path).unwrap().is_none());
            write(path, old, true).unwrap();
            assert!(!reconcile(path, current, false).unwrap().current_executable); assert_eq!(read(path).unwrap().as_deref(), Some(old));
            assert!(reconcile(path, current, true).unwrap().current_executable); assert_eq!(read(path).unwrap().as_deref(), Some(current));
            assert!(reconcile(path, current, true).unwrap().enabled);
            write(path, current, false).unwrap(); assert!(!reconcile(path, current, true).unwrap().enabled); assert!(read(path).unwrap().is_none());
        }
        use std::path::Path;
    }
}

/// A per-user Task Scheduler logon task. Windows runs it as soon as the user signs in; Run-key entries
/// wait until Explorer gets to them, which took minutes on a busy machine. Falls back to the Run key
/// where policy blocks Task Scheduler.
#[cfg(windows)]
mod task {
    use windows::{core::{Interface, BSTR}, Win32::System::{Com::*, TaskScheduler::*, Variant::VARIANT}};
    const FAILED: &str = "Windows did not allow the startup setting to change.";

    fn folder() -> Result<ITaskFolder, String> {
        // Keep the process's multithreaded apartment alive for good, as windows-rs does for WinRT. A
        // CoInitializeEx/CoUninitialize pair here could end that apartment while OCR uses it on
        // another thread (it crashed the OCR tests). Threads that already have an apartment keep it.
        static MTA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        unsafe {
            if !*MTA.get_or_init(|| CoIncrementMTAUsage().is_ok()) { return Err(FAILED.into()); }
            let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).map_err(|_| FAILED)?;
            let none = VARIANT::default();
            service.Connect(&none, &none, &none, &none).map_err(|_| FAILED)?;
            service.GetFolder(&BSTR::from("\\")).map_err(|_| FAILED.into())
        }
    }

    /// One task per Windows account; the SID keeps names unique on shared machines.
    pub fn name(prefix: &str) -> Result<String, String> { Ok(format!("{prefix} {}", user_sid()?)) }

    fn user_sid() -> Result<String, String> {
        use windows_sys::Win32::{Foundation::{CloseHandle, LocalFree}, Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
        const NO_USER: &str = "Couldn't read your Windows account.";
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return Err(NO_USER.into()); }
            let mut buffer = vec![0u64; 64]; let mut length = 0;
            let read = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut length);
            CloseHandle(token);
            if read == 0 { return Err(NO_USER.into()); }
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 { return Err(NO_USER.into()); }
            let length = (0..).take_while(|&index| *text.add(index) != 0).count();
            let sid = String::from_utf16(std::slice::from_raw_parts(text, length)).map_err(|_| NO_USER);
            LocalFree(text.cast());
            Ok(sid?)
        }
    }

    fn escape(value: &str) -> String {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
    }

    pub fn xml(executable: &std::path::Path, sid: &str) -> String {
        let command = escape(&executable.to_string_lossy());
        let directory = escape(&executable.parent().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default());
        let sid = escape(sid);
        // Priority 4 is a normal process; the default 7 runs below normal. No time limit: the default
        // 72 hours would end Copyloom in a long session. Batteries must not stop or skip it.
        format!(r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Author>Copyloom</Author><Description>Starts Copyloom when you sign in. Change it in Copyloom: Settings, General, Start with Windows.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{command}</Command><Arguments>--autostart</Arguments><WorkingDirectory>{directory}</WorkingDirectory></Exec></Actions>
</Task>"#)
    }

    /// The registered program, or None without an enabled task.
    pub fn read(name: &str) -> Result<Option<String>, String> {
        let folder = folder()?;
        unsafe {
            let Ok(task) = folder.GetTask(&BSTR::from(name)) else { return Ok(None) };
            if !task.Enabled().map_err(|_| FAILED)?.as_bool() { return Ok(None); }
            let action = task.Definition().and_then(|definition| definition.Actions()).and_then(|actions| actions.get_Item(1)).map_err(|_| FAILED)?;
            let Ok(exec) = action.cast::<IExecAction>() else { return Ok(None) };
            let mut path = BSTR::new(); exec.Path(&mut path).map_err(|_| FAILED)?;
            let mut arguments = BSTR::new(); exec.Arguments(&mut arguments).map_err(|_| FAILED)?;
            Ok(Some(format!("\"{}\" {}", path, arguments)))
        }
    }

    pub fn register(name: &str, executable: &std::path::Path) -> Result<(), String> {
        let xml = xml(executable, &user_sid()?);
        let folder = folder()?;
        let none = VARIANT::default();
        unsafe { folder.RegisterTask(&BSTR::from(name), &BSTR::from(xml), TASK_CREATE_OR_UPDATE.0, &none, &none, TASK_LOGON_INTERACTIVE_TOKEN, &none).map_err(|_| FAILED)?; }
        Ok(())
    }

    pub fn remove(name: &str) -> Result<(), String> {
        let folder = folder()?;
        unsafe {
            if folder.GetTask(&BSTR::from(name)).is_err() { return Ok(()); }
            folder.DeleteTask(&BSTR::from(name), 0).map_err(|_| FAILED.into())
        }
    }
}

/// Where the startup setting lives; tests use their own key and task.
#[cfg(windows)]
struct Places { run: String, approved: String, task: String }

#[cfg(windows)]
impl Places {
    fn windows() -> Result<Self, String> {
        Ok(Self { run: registry::RUN.into(), approved: registry::APPROVED.into(), task: task::name("Copyloom Autostart")? })
    }

    fn register(&self, executable: &Path, expected: &str) -> Result<(), String> {
        task::register(&self.task, executable)?;
        if task::read(&self.task)?.as_deref() == Some(expected) { return Ok(()); }
        let _ = task::remove(&self.task);
        Err("Windows couldn't confirm the startup setting. Try again.".into())
    }

    fn reconcile(&self, executable: &Path, installed: bool) -> Result<Status, String> {
        let expected = command(executable)?;
        // An enabled Run entry for this copy moves to the logon task. It stays where Windows refuses
        // the task, and when it was switched off in Task Manager, which only knows the Run entry.
        if let Some(saved) = registry::read(&self.run)?.filter(|value| !value.is_empty()) {
            if (saved == expected || installed) && !registry::switched_off(&self.approved)? && self.register(executable, &expected).is_ok() {
                registry::write(&self.run, &expected, false)?;
            }
        }
        match task::read(&self.task) {
            Ok(Some(saved)) => {
                let current = saved == expected || (installed && self.register(executable, &expected).is_ok());
                Ok(Status { enabled: true, current_executable: current })
            }
            _ => registry::reconcile(&self.run, &expected, installed),
        }
    }

    fn apply(&self, executable: &Path, enabled: bool) -> Result<(), String> {
        let expected = command(executable)?;
        if !enabled { task::remove(&self.task)?; return registry::write(&self.run, &expected, false); }
        match self.register(executable, &expected) {
            Ok(()) => registry::write(&self.run, &expected, false),
            // Policy can block Task Scheduler; the Run entry still starts Copyloom, only later.
            Err(_) => registry::write(&self.run, &expected, true),
        }
    }
}

pub fn status() -> Result<Status, String> {
    #[cfg(windows)] {
        let executable = std::env::current_exe().map_err(|_| "Couldn't read the app's path.")?;
        Places::windows()?.reconcile(&executable, registry::is_installed(&executable)?)
    }
    #[cfg(not(windows))] { Err("Starting with Windows is only available in the Windows app.".into()) }
}

pub fn set(enabled: bool) -> Result<Status, String> {
    #[cfg(windows)] {
        Places::windows()?.apply(&std::env::current_exe().map_err(|_| "Couldn't read the app's path.")?, enabled)?;
        status()
    }
    #[cfg(not(windows))] { let _ = enabled; Err("Starting with Windows is only available in the Windows app.".into()) }
}

/// The uninstaller runs `copyloom.exe --remove-autostart` before it deletes the files.
pub const REMOVE_ARG: &str = "--remove-autostart";
pub fn remove() {
    #[cfg(windows)]
    if let (Ok(places), Ok(executable)) = (Places::windows(), std::env::current_exe()) { let _ = places.apply(&executable, false); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn autostart_flag_and_legacy_background_flag_are_exact() {
        assert!(autostart_requested([OsString::from("copyloom.exe"), OsString::from("--background")]));
        assert!(autostart_requested([OsString::from("--autostart")]));
        assert!(!autostart_requested([OsString::from("copyloom.exe"), OsString::from("--background-other")]));
    }
    /// Uses its own registry key and a test-named task, never Copyloom's real entries.
    #[cfg(windows)]
    #[test]
    fn run_entry_moves_to_logon_task_and_switches_off_completely() {
        use windows_sys::Win32::System::Registry::{RegDeleteTreeW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY};
        let id = uuid::Uuid::new_v4();
        let places = Places { run: format!("Software\\CopyloomTests\\{id}\\Run"), approved: format!("Software\\CopyloomTests\\{id}\\Approved"), task: format!("CopyloomTests {id}") };
        struct Cleanup(String, String);
        impl Drop for Cleanup { fn drop(&mut self) {
            let _ = task::remove(&self.1);
            let key: Vec<u16> = format!("Software\\CopyloomTests\\{}", self.0).encode_utf16().chain(Some(0)).collect();
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()); }
        } }
        let _cleanup = Cleanup(id.to_string(), places.task.clone());
        let executable = Path::new("C:\\Program Files\\Copyloom Test & Co\\copyloom.exe");
        let expected = command(executable).unwrap();
        let xml = task::xml(executable, "S-1-5-21-1");
        assert!(xml.contains("<Command>C:\\Program Files\\Copyloom Test &amp; Co\\copyloom.exe</Command>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>") && xml.contains("<Priority>4</Priority>"));

        // Switched off in Task Manager: left exactly as it is.
        registry::write(&places.run, &expected, true).unwrap();
        let off = [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let (approved, name) = (places.approved.encode_utf16().chain(Some(0)).collect::<Vec<u16>>(), "Copyloom".encode_utf16().chain(Some(0)).collect::<Vec<u16>>());
        assert_eq!(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr(), REG_BINARY, off.as_ptr().cast(), off.len() as u32) }, 0);
        places.reconcile(executable, false).unwrap();
        assert_eq!(registry::read(&places.run).unwrap().as_deref(), Some(expected.as_str()));
        assert_eq!(task::read(&places.task).unwrap(), None);

        // Switched on: the Run entry becomes a logon task.
        let on = [2u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr(), REG_BINARY, on.as_ptr().cast(), on.len() as u32) }, 0);
        let status = places.reconcile(executable, false).unwrap();
        assert!(status.enabled && status.current_executable);
        assert_eq!(task::read(&places.task).unwrap().as_deref(), Some(expected.as_str()));
        assert_eq!(registry::read(&places.run).unwrap(), None);

        // Another copy sees the setting but does not take it over unless it is the installed app.
        let other = Path::new("C:\\Elsewhere\\copyloom.exe");
        let status = places.reconcile(other, false).unwrap();
        assert!(status.enabled && !status.current_executable);
        assert!(places.reconcile(other, true).unwrap().current_executable);
        assert_eq!(task::read(&places.task).unwrap(), Some(command(other).unwrap()));

        places.apply(executable, false).unwrap();
        assert_eq!(task::read(&places.task).unwrap(), None);
        assert!(!places.reconcile(executable, false).unwrap().enabled);
        places.apply(executable, true).unwrap();
        assert!(places.reconcile(executable, false).unwrap().current_executable);
        assert_eq!(registry::read(&places.run).unwrap(), None);
    }
    #[cfg(windows)]
    #[test]
    fn command_quotes_unicode_paths_and_rejects_invalid_or_long_paths() {
        assert_eq!(command(Path::new("C:\\Mina program\\Åäö\\copyloom.exe")).unwrap(), "\"C:\\Mina program\\Åäö\\copyloom.exe\" --autostart");
        assert!(command(Path::new("relative.exe")).is_err());
        assert!(command(Path::new("C:\\bad\"name.exe")).is_err());
        assert!(command(Path::new(&format!("C:\\{}.exe", "a".repeat(260)))).is_err());
    }
}
