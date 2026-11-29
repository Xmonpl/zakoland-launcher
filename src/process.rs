use std::ffi::OsStr;
use std::process::Command;

/// Build a child process command that never opens a console window on Windows.
/// The launcher is a GUI-subsystem app, so console children (java.exe,
/// powershell, cmd) would otherwise each pop up their own terminal.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
