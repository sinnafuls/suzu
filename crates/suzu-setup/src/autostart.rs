//! Starting the tray icon when the user signs in: one value in their own part
//! of the registry.

use std::io;
use std::path::Path;

use crate::registry::{Key, Value};

const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows keeps what was turned off in its own list of startup apps.
const ALLOWED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "Suzu";

/// Whether Windows will start this copy of `program`. `hive` is the user's.
pub fn is_on(hive: &Key, program: &Path) -> io::Result<bool> {
    let ours = hive.get(RUN, NAME)? == Some(command(program));
    // An odd first byte means off.
    let blocked = hive
        .get(ALLOWED, NAME)?
        .is_some_and(|value| value.data.first().is_some_and(|first| first % 2 == 1));
    Ok(ours && !blocked)
}

pub fn set(hive: &Key, program: &Path, on: bool) -> io::Result<()> {
    if on {
        hive.create(RUN)?;
        hive.set(RUN, NAME, &command(program))?;
    } else {
        hive.delete_value(RUN, NAME)?;
    }
    // The user has just chosen here, so an older choice in Windows is over.
    hive.delete_value(ALLOWED, NAME)
}

fn command(program: &Path) -> Value {
    Value::string(&format!("\"{}\" --tray", program.display()))
}
