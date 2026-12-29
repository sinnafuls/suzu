//! On a private registry. The real one is never touched.

use std::path::Path;

use suzu_setup::autostart::{is_on, set};
use suzu_setup::registry::{Key, Value};

const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const ALLOWED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

#[test]
fn the_tray_starts_with_windows_only_when_asked() {
    let folder = std::env::temp_dir().join(format!("suzu-autostart-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    {
        let hive = Key::private(&folder.join("hive")).unwrap();
        let suzu = Path::new(r"C:\Program Files\Suzu\App\suzu.exe");
        assert!(!is_on(&hive, suzu).unwrap());
        set(&hive, suzu, false).unwrap();
        assert!(!hive.exists(RUN).unwrap(), "off leaves nothing behind");

        set(&hive, suzu, true).unwrap();
        assert!(is_on(&hive, suzu).unwrap());
        let quoted = r#""C:\Program Files\Suzu\App\suzu.exe" --tray"#;
        assert_eq!(hive.get(RUN, "Suzu").unwrap(), Some(Value::string(quoted)));
        let moved = Path::new(r"D:\suzu.exe");
        assert!(!is_on(&hive, moved).unwrap(), "that starts another copy");

        // Turned off in Windows' own list, then on again here.
        hive.create(ALLOWED).unwrap();
        let off = Value {
            kind: 3,
            data: vec![3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8],
        };
        hive.set(ALLOWED, "Suzu", &off).unwrap();
        assert!(!is_on(&hive, suzu).unwrap());
        set(&hive, suzu, true).unwrap();
        assert!(is_on(&hive, suzu).unwrap());

        let other = Value::string("other.exe");
        hive.set(RUN, "Other", &other).unwrap();
        set(&hive, suzu, false).unwrap();
        assert!(!is_on(&hive, suzu).unwrap());
        assert_eq!(hive.get(RUN, "Suzu").unwrap(), None);
        assert_eq!(hive.get(RUN, "Other").unwrap(), Some(other));
    }
    std::fs::remove_dir_all(folder).unwrap();
}
