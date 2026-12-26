fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.parent()
        && root.join("qa-forge-portable").is_file()
    {
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            eprintln!("Windows local application data is unavailable.");
            return std::process::ExitCode::FAILURE;
        };
        let data = std::path::PathBuf::from(local).join("com.qaforge.studio");
        if let Err(error) = ui_automation::runtime::set_host_data_root(&data).and_then(|_| {
            ui_automation::agent::skills::set_builtin_skills_dir(&root.join("skills"))
        }) {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    }
    ui_automation::cli::main()
}
