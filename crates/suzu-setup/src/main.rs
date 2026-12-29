//! Puts Suzu's engine into Windows and takes it out again.
//!
//! Without `--apply` it only prints what it would do.
#![forbid(unsafe_code)]

use std::io;
use std::path::Path;
use std::process::ExitCode;

use suzu_setup::install::{Installer, Machine, Step};
use suzu_setup::registry::Key;
use suzu_setup::system;

const HELP: &str = "\
suzu-setup devices                      list the outputs
suzu-setup install <output> [--apply]   copy and register the engine; no output uses it yet
suzu-setup connect <output> [--apply]   make an output use the engine
suzu-setup repair <output> [--apply]    install and connect, or mend what is broken of that
suzu-setup disconnect [--apply]         take the engine out of every output
suzu-setup uninstall [--apply]          take everything out, except the backups
suzu-setup compare                      compare the registry with the backups
suzu-setup status                       show which processes have loaded the engine

<output> is an output's ID or part of its name.
Without --apply nothing is changed.";

fn main() -> ExitCode {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let before = arguments.len();
    arguments.retain(|argument| argument != "--apply");
    let apply = arguments.len() != before;
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match run(&arguments, apply) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Stopped: {error}");
            if apply && system::is_elevated() {
                // For the app, which cannot see the output of an elevated process.
                let _ = system::write_log(&error.to_string());
            }
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &[&str], apply: bool) -> io::Result<ExitCode> {
    let hive = Key::local_machine();
    let installer = Installer {
        hive: &hive,
        folder: system::program_files()?.join("Suzu"),
    };
    let steps = match arguments {
        ["devices"] => {
            for device in suzu_setup::output_devices()? {
                println!("{}  {}", device.id, device.full_name);
            }
            return Ok(ExitCode::SUCCESS);
        }
        ["status"] => {
            println!("{}", system::engine_processes()?);
            return Ok(ExitCode::SUCCESS);
        }
        ["compare"] => {
            let differences = installer.compare()?;
            for difference in &differences {
                println!("{difference}");
            }
            println!("{} differences from the backups", differences.len());
            return Ok(if differences.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(3)
            });
        }
        ["install", output] => {
            let setup = std::env::current_exe()?;
            installer.plan_install(
                &find_output(output)?,
                &setup.with_file_name("suzu_apo.dll"),
                &setup,
            )?
        }
        ["connect", output] if apply => installer.plan_connect(&find_output(output)?)?,
        ["connect", output] => {
            println!("Only works after install.");
            installer.preview_connect(&find_output(output)?)?
        }
        ["repair", output] => {
            let setup = std::env::current_exe()?;
            installer.plan_repair(
                &find_output(output)?,
                &setup.with_file_name("suzu_apo.dll"),
                &setup,
            )?
        }
        ["disconnect"] => installer.plan_disconnect()?,
        ["uninstall"] => {
            let mut steps = installer.plan_uninstall()?;
            let me = std::env::current_exe()?;
            // A program that runs cannot be deleted, and it is harmless.
            steps.retain(|step| !matches!(step, Step::DeleteFile(path) if same_file(path, &me)));
            steps
        }
        _ => {
            println!("{HELP}");
            return Ok(ExitCode::from(2));
        }
    };
    if steps.is_empty() {
        println!("There is nothing to change.");
        return Ok(ExitCode::SUCCESS);
    }
    if !apply {
        println!("DRY RUN. Nothing is changed. With --apply it would:");
        for (number, step) in steps.iter().enumerate() {
            println!("{:3}. {step}", number + 1);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !system::is_elevated() {
        return Err(io::Error::other(
            "this needs an administrator. Nothing was changed",
        ));
    }
    apply_steps(&installer, arguments[0], &steps)?;
    println!("Done.");
    Ok(ExitCode::SUCCESS)
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// If installing or connecting fails half way, it is undone at once.
fn apply_steps(installer: &Installer, job: &str, steps: &[Step]) -> io::Result<()> {
    let mut machine = ThisPc;
    let Err(error) = installer.run(steps, &mut machine) else {
        return Ok(());
    };
    let undo = match job {
        "install" | "repair" => installer.plan_uninstall(),
        "connect" => installer.plan_disconnect(),
        _ => return Err(error),
    };
    println!("That failed, so it is undone:");
    match undo.and_then(|steps| installer.run(&steps, &mut machine)) {
        Ok(()) => Err(io::Error::other(format!("{error}\nIt was undone."))),
        Err(second) => Err(io::Error::other(format!(
            "{error}\nUndoing it failed too: {second}\nRun recover.ps1."
        ))),
    }
}

struct ThisPc;

impl Machine for ThisPc {
    fn create_restore_point(&mut self) -> io::Result<()> {
        system::create_restore_point()
    }

    fn restart_audio(&mut self) -> io::Result<()> {
        system::restart_audio(&mut system::Windows::connect()?)
    }
}

/// Exactly one output, by its ID or part of its name.
fn find_output(wanted: &str) -> io::Result<String> {
    let devices = suzu_setup::output_devices()?;
    let name = wanted.to_lowercase();
    let mut found = devices.into_iter().filter(|d| {
        d.id.eq_ignore_ascii_case(wanted) || d.full_name.to_lowercase().contains(&name)
    });
    match (found.next(), found.next()) {
        (Some(device), None) => {
            println!("Output: {} {}", device.full_name, device.id);
            Ok(device.id)
        }
        (Some(_), Some(_)) => Err(io::Error::other(format!(
            "more than one output fits {wanted:?}"
        ))),
        (None, _) => Err(io::Error::other(format!("no output fits {wanted:?}"))),
    }
}
