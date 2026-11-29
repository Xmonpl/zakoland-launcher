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
        // A child inherits the launcher's working directory (the install dir from the shortcut). One that
        // outlives the launcher (e.g. explorer.exe) would keep that dir locked and block the self-updater.
        // Callers that need a specific directory override this with their own current_dir().
        cmd.current_dir(std::env::temp_dir());
    }
    cmd
}
