//! Installing, repairing and uninstalling the engine from Settings.
//!
//! The work is done by `suzu-setup.exe`, which Windows starts as administrator
//! after asking the user.

use std::time::SystemTime;

use suzu_setup::{install, system};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Install,
    Repair,
    Uninstall,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The user said no to Windows' question.
    Refused,
    Failed(String),
}

impl Job {
    pub fn name(self) -> &'static str {
        match self {
            Self::Install => "Install",
            Self::Repair => "Repair",
            Self::Uninstall => "Uninstall",
        }
    }

    fn arguments(self, output: &str) -> std::io::Result<String> {
        if self == Self::Uninstall {
            return Ok("uninstall --apply".into());
        }
        // Goes into a command line, so nothing but an ID may pass.
        let guid = install::output_key(output)?;
        let start = output.trim_end_matches(guid);
        if !start
            .chars()
            .all(|c| c.is_ascii_hexdigit() || "{}.".contains(c))
        {
            return Err(std::io::Error::other("this is not an output's ID"));
        }
        Ok(format!("repair {output} --apply"))
    }
}

/// Runs the job and waits for it. Changes the PC.
pub fn run(job: Job, output: &str) -> Outcome {
    let start = SystemTime::now();
    let result = (|| {
        let program = std::env::current_exe()?.with_file_name("suzu-setup.exe");
        if !program.is_file() {
            let missing = format!("{} is missing", program.display());
            return Err(std::io::Error::other(missing));
        }
        system::run_elevated(&program, &job.arguments(output)?)
    })();
    match result {
        Ok(Some(0)) => Outcome::Done,
        Ok(None) => Outcome::Refused,
        Ok(Some(code)) => Outcome::Failed(
            system::read_log(start)
                .unwrap_or_else(|| format!("The installer ended with the code {code}.")),
        ),
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::DAC;

    #[test]
    fn only_an_id_reaches_the_command_line() {
        let repair = Job::Repair.arguments(DAC).unwrap();
        assert_eq!(repair, format!("repair {DAC} --apply"));
        assert_eq!(Job::Install.arguments(DAC).unwrap(), repair);
        assert_eq!(Job::Uninstall.arguments("").unwrap(), "uninstall --apply");
        let guid = &DAC[17..];
        for bad in [
            "",
            "dac",
            &format!("x --apply .{guid}"),
            &format!("\" & .{guid}"),
        ] {
            assert!(Job::Repair.arguments(bad).is_err(), "{bad}");
        }
    }
}
