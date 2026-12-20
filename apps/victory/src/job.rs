//! Keep XSEmu attached to the original launcher and all of its children.
//! Assign the process while suspended, before it can launch a game/preload.
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    mem::{size_of, size_of_val, zeroed},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE,
        STILL_ACTIVE,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        IO::{CreateIoCompletionPort, GetQueuedCompletionStatus},
        JobObjects::*,
        SystemServices::{JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO, JOB_OBJECT_MSG_NEW_PROCESS},
        Threading::*,
    },
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn checked(value: i32, what: &str) -> Result<()> {
    if value == 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| what.to_owned());
    }
    Ok(())
}

fn inherit_std(kind: u32) -> Result<Handle> {
    unsafe {
        let source = GetStdHandle(kind);
        if source.is_null() || source == INVALID_HANDLE_VALUE {
            return Ok(Handle(null_mut()));
        }
        let mut copy = null_mut();
        checked(
            DuplicateHandle(
                GetCurrentProcess(),
                source,
                GetCurrentProcess(),
                &mut copy,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            ),
            "cannot inherit Tequila's standard stream",
        )?;
        Ok(Handle(copy))
    }
}

// Windows CreateProcessW receives a command line, not an argv array. Quote
// every argument using the C-runtime backslash/quote rules; never use a shell.
fn append_arg(line: &mut Vec<u16>, value: &[u16]) {
    line.push(b'"' as u16);
    let mut slashes = 0;
    for &ch in value {
        if ch == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if ch == b'"' as u16 {
            line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            line.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        line.push(ch);
    }
    line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    line.push(b'"' as u16);
}

pub fn run(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    overrides: &[(OsString, OsString)],
) -> Result<u32> {
    let mut variables = BTreeMap::new();
    for (key, value) in std::env::vars_os().chain(overrides.iter().cloned()) {
        anyhow::ensure!(
            !key.encode_wide().any(|v| v == 0) && !value.encode_wide().any(|v| v == 0),
            "NUL in child environment"
        );
        variables.insert(key.to_string_lossy().to_uppercase(), (key, value));
    }
    let mut environment = Vec::new();
    for (key, value) in variables.values() {
        environment.extend(key.encode_wide());
        environment.push(b'=' as u16);
        environment.extend(value.encode_wide());
        environment.push(0);
    }
    environment.push(0);
    let application: Vec<_> = program.as_os_str().encode_wide().chain(Some(0)).collect();
    let directory: Vec<_> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = Vec::new();
    append_arg(&mut line, &application[..application.len() - 1]);
    for arg in args {
        line.push(b' ' as u16);
        append_arg(&mut line, &arg.encode_wide().collect::<Vec<_>>());
    }
    line.push(0);
    unsafe {
        let job = Handle(CreateJobObjectW(null(), null()));
        anyhow::ensure!(
            !job.0.is_null(),
            "cannot create Tequila process job: {}",
            std::io::Error::last_os_error()
        );
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        checked(
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ),
            "cannot configure Tequila process job",
        )?;
        let port = Handle(CreateIoCompletionPort(
            INVALID_HANDLE_VALUE,
            null_mut(),
            0,
            1,
        ));
        anyhow::ensure!(
            !port.0.is_null(),
            "cannot create Tequila completion port: {}",
            std::io::Error::last_os_error()
        );
        let association = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: 1usize as *mut _,
            CompletionPort: port.0,
        };
        checked(
            SetInformationJobObject(
                job.0,
                JobObjectAssociateCompletionPortInformation,
                (&association as *const JOBOBJECT_ASSOCIATE_COMPLETION_PORT).cast(),
                size_of_val(&association) as u32,
            ),
            "cannot attach Tequila process monitor",
        )?;
        let mut startup: STARTUPINFOW = zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.dwFlags = STARTF_USESTDHANDLES;
        let stdin = inherit_std(STD_INPUT_HANDLE)?;
        let stdout = inherit_std(STD_OUTPUT_HANDLE)?;
        let stderr = inherit_std(STD_ERROR_HANDLE)?;
        startup.hStdInput = stdin.0;
        startup.hStdOutput = stdout.0;
        startup.hStdError = stderr.0;
        let mut process: PROCESS_INFORMATION = zeroed();
        checked(
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup,
                &mut process,
            ),
            "cannot launch the original Tequila executable",
        )?;
        drop((stdin, stdout, stderr));
        let main = Handle(process.hProcess);
        let thread = Handle(process.hThread);
        if AssignProcessToJobObject(job.0, main.0) == 0 {
            let error = std::io::Error::last_os_error();
            TerminateProcess(main.0, 2);
            return Err(error).context("cannot attach Tequila to XSEmu's process lifetime");
        }
        if ResumeThread(thread.0) == u32::MAX {
            return Err(std::io::Error::last_os_error()).context("cannot resume Tequila");
        }
        drop(thread);
        let mut processes = BTreeMap::new();
        processes.insert(process.dwProcessId, main);
        loop {
            let mut message = 0;
            let mut key = 0;
            let mut pid = null_mut();
            checked(
                GetQueuedCompletionStatus(port.0, &mut message, &mut key, &mut pid, INFINITE),
                "cannot monitor Tequila process completion",
            )?;
            if message == JOB_OBJECT_MSG_NEW_PROCESS {
                let id = pid as usize as u32;
                processes.entry(id).or_insert_with(|| {
                    Handle(OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                        0,
                        id,
                    ))
                });
            }
            if message == JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO {
                break;
            }
        }
        let mut exit_code = 0;
        for handle in processes.values() {
            if handle.0.is_null() {
                continue;
            }
            let mut code = 0;
            if GetExitCodeProcess(handle.0, &mut code) != 0
                && code != 0
                && code != STILL_ACTIVE as u32
            {
                exit_code = code;
            }
        }
        Ok(exit_code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_round_trips_spaces_unicode_quotes_and_trailing_slashes() {
        use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
        let args = [
            "Tequila.exe",
            "",
            "game folder é",
            "a\"b",
            r"C:\game folder\",
            r"ends with \\",
        ];
        let mut line = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            if index != 0 {
                line.push(b' ' as u16);
            }
            append_arg(&mut line, &arg.encode_utf16().collect::<Vec<_>>());
        }
        line.push(0);
        unsafe {
            let mut count = 0;
            let parsed = CommandLineToArgvW(line.as_ptr(), &mut count);
            assert!(!parsed.is_null());
            let mut actual = Vec::new();
            for i in 0..count as usize {
                let value = *parsed.add(i);
                let mut len = 0;
                while *value.add(len) != 0 {
                    len += 1;
                }
                actual.push(String::from_utf16(std::slice::from_raw_parts(value, len)).unwrap());
            }
            LocalFree(parsed.cast());
            assert_eq!(actual, args);
        }
    }

    #[test]
    fn follows_game_after_launcher_exits_and_propagates_failure() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "teqxsemu process é {} {unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("test launcher.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let args = [
            "--ignored",
            "--exact",
            "job::tests::launcher_fixture",
            "--nocapture",
        ]
        .map(OsString::from);
        let started = std::time::Instant::now();
        let code = run(
            &program,
            &args,
            &dir,
            &[("TEQXSEMU_PROCESS_TEST".into(), "environment é".into())],
        )
        .unwrap();
        assert!(
            started.elapsed() >= std::time::Duration::from_millis(350),
            "returned when the launcher closed while its game was still running"
        );
        assert_eq!(code, 7);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "child-process fixture, launched explicitly by process-lifetime test"]
    fn launcher_fixture() {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "job::tests::game_fixture",
                "--nocapture",
            ])
            .spawn()
            .unwrap();
    }

    #[test]
    #[ignore = "child-process fixture, launched explicitly by launcher fixture"]
    fn game_fixture() {
        assert_eq!(
            std::env::var("TEQXSEMU_PROCESS_TEST").unwrap(),
            "environment é"
        );
        std::thread::sleep(std::time::Duration::from_millis(400));
        std::process::exit(7);
    }
}
