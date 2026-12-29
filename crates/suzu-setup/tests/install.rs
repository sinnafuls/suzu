//! Installs and uninstalls on a private registry in a file, in a temporary
//! folder. This PC's registry, services and Program Files are not involved.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use suzu_setup::backup;
use suzu_setup::install::{CLSID, Installer, Link, Machine, RECOVER_SCRIPT, Step, link_in};
use suzu_setup::registry::{Key, Value};

const DAC: &str = "{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";
const DAC_ID: &str = "{0.0.0.00000000}.{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";
const OTHER: &str = "{1625ebd0-8d21-4d12-bd9f-83ee1dc04640}";
const OUTPUTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
const MODE_EFFECT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6";
const EFFECTS_OFF: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
const UNSIGNED: &str = "DisableProtectedAudioDG";

struct Pc {
    root: PathBuf,
    hive: Option<Key>,
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.hive = None;
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Counts what would touch the PC, and can fail.
#[derive(Default)]
struct Fake {
    restarts: u32,
    restore_points: u32,
    broken: bool,
}

impl Machine for Fake {
    fn create_restore_point(&mut self) -> io::Result<()> {
        self.restore_points += 1;
        if self.broken {
            Err(io::Error::other("off"))
        } else {
            Ok(())
        }
    }
    fn restart_audio(&mut self) -> io::Result<()> {
        self.restarts += 1;
        if self.broken {
            Err(io::Error::other("stuck"))
        } else {
            Ok(())
        }
    }
}

fn effects(guid: &str) -> String {
    format!(r"{OUTPUTS}\{guid}\FxProperties")
}

impl Pc {
    /// Laid out like the real Dawn Pro, next to an output with effects.
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("suzu-setup-{}-{n}", std::process::id()));
        fs::create_dir_all(root.join("new")).unwrap();
        for name in ["suzu_apo.dll", "suzu-setup.exe"] {
            fs::write(root.join("new").join(name), name).unwrap();
        }
        let hive = Key::private(&root.join("hive")).unwrap();
        let text = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}"
            .encode_utf16()
            .chain([0, 0]);
        let modes = Value {
            kind: 7,
            data: text.flat_map(u16::to_le_bytes).collect(),
        };
        for guid in [DAC, OTHER] {
            hive.create(&effects(guid)).unwrap();
            hive.create(&format!(r"{OUTPUTS}\{guid}\Properties"))
                .unwrap();
            hive.set(&effects(guid), MODES, &modes).unwrap();
        }
        hive.set(
            &effects(DAC),
            "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},0",
            &Value::string("{00000000-0000-0000-0000-000000000000}"),
        )
        .unwrap();
        hive.set(
            &effects(OTHER),
            MODE_EFFECT,
            &Value::string("{13AB3EBD-137E-4903-9D89-60BE8277FD17}"),
        )
        .unwrap();
        hive.create(AUDIO).unwrap();
        hive.set(AUDIO, "VolumeAccelThreshold", &Value::dword(6))
            .unwrap();
        hive.create(r"SOFTWARE\Classes\CLSID\{another}").unwrap();
        hive.create(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{another}")
            .unwrap();
        Self {
            root,
            hive: Some(hive),
        }
    }

    fn hive(&self) -> &Key {
        self.hive.as_ref().unwrap()
    }

    fn installer(&self) -> Installer<'_> {
        Installer {
            hive: self.hive(),
            folder: self.root.join("Suzu"),
        }
    }

    fn plan_install(&self) -> io::Result<Vec<Step>> {
        let new = self.root.join("new");
        self.installer().plan_install(
            DAC_ID,
            &new.join("suzu_apo.dll"),
            &new.join("suzu-setup.exe"),
        )
    }

    fn plan_repair(&self) -> io::Result<Vec<Step>> {
        let new = self.root.join("new");
        self.installer().plan_repair(
            DAC_ID,
            &new.join("suzu_apo.dll"),
            &new.join("suzu-setup.exe"),
        )
    }

    /// Returns how often Windows Audio was restarted.
    fn repair(&self) -> u32 {
        let mut fake = Fake::default();
        let steps = self.plan_repair().unwrap();
        self.installer().run(&steps, &mut fake).unwrap();
        fake.restarts
    }

    fn everything(&self) -> String {
        backup::export(self.hive(), "SOFTWARE").unwrap()
    }

    fn install_and_connect(&self) {
        let installer = self.installer();
        installer
            .run(&self.plan_install().unwrap(), &mut Fake::default())
            .unwrap();
        installer
            .run(
                &installer.plan_connect(DAC_ID).unwrap(),
                &mut Fake::default(),
            )
            .unwrap();
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.root.join("Suzu"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Runs the real script on the private registry, without a restart.
    fn recover(&mut self) -> (i32, String) {
        self.hive = None;
        let wrapper = self.root.join("wrapper.ps1");
        fs::write(&wrapper, WRAPPER).unwrap();
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&wrapper)
            .arg(self.root.join("hive"))
            .arg(self.root.join(r"Suzu\recover.ps1"))
            .output()
            .unwrap();
        self.hive = Some(Key::private(&self.root.join("hive")).unwrap());
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        (
            output.status.code().unwrap(),
            text + &String::from_utf8_lossy(&output.stderr),
        )
    }
}

const WRAPPER: &str = r#"
param([string]$File, [string]$Script)
$ErrorActionPreference = 'Stop'
Add-Type -Namespace Test -Name Native -MemberDefinition '[DllImport("advapi32.dll", CharSet = CharSet.Unicode)] public static extern int RegLoadAppKeyW(string file, out System.IntPtr key, int rights, int options, int reserved);'
$raw = [IntPtr]::Zero
$result = [Test.Native]::RegLoadAppKeyW($File, [ref]$raw, 0xF003F, 0, 0)
if ($result -ne 0) { throw "RegLoadAppKey: $result" }
$handle = New-Object Microsoft.Win32.SafeHandles.SafeRegistryHandle $raw, $true
$hive = [Microsoft.Win32.RegistryKey]::FromHandle($handle)
& $Script -Hive $hive -NoRestart
exit $LASTEXITCODE
"#;

#[test]
fn a_round_trip_leaves_the_registry_as_it_was() {
    let pc = Pc::new();
    let installer = pc.installer();
    let before = pc.everything();
    let mut fake = Fake::default();

    let steps = pc.plan_install().unwrap();
    assert_eq!(pc.everything(), before, "planning changes nothing");
    assert!(!pc.root.join("Suzu").exists());
    assert_eq!(steps[0], Step::RestorePoint);
    let position = |wanted: fn(&Step) -> bool| steps.iter().position(wanted).unwrap();
    assert!(
        position(|s| matches!(s, Step::WriteFile { to, .. } if to.ends_with("Audio.reg")))
            < position(|s| matches!(s, Step::CreateKey(_) | Step::SetValue { .. })),
        "backups come before any change to the registry"
    );
    installer.run(&steps, &mut fake).unwrap();
    assert_eq!((fake.restore_points, fake.restarts), (1, 0));
    assert_eq!(
        pc.files(),
        ["backup", "recover.ps1", "suzu-setup.exe", "suzu_apo.dll"]
    );
    assert_eq!(
        pc.hive().get(&effects(DAC), MODE_EFFECT).unwrap(),
        None,
        "no output uses it yet"
    );
    assert_eq!(pc.hive().get(AUDIO, UNSIGNED).unwrap(), None);

    let steps = installer.plan_connect(DAC_ID).unwrap();
    assert_eq!(steps.len(), 3, "two values and a restart");
    installer.run(&steps, &mut fake).unwrap();
    assert_eq!(fake.restarts, 1);
    assert_eq!(
        pc.hive().get(&effects(DAC), MODE_EFFECT).unwrap(),
        Some(Value::string(CLSID))
    );
    assert_eq!(
        pc.hive().get(AUDIO, UNSIGNED).unwrap(),
        Some(Value::dword(1))
    );
    assert_eq!(
        installer.plan_connect(DAC_ID).unwrap(),
        [],
        "a second time changes nothing"
    );
    let differences = installer.compare().unwrap();
    assert_eq!(differences.len(), 4, "{differences:#?}");

    installer
        .run(&installer.plan_uninstall().unwrap(), &mut fake)
        .unwrap();
    assert_eq!(fake.restarts, 2);
    assert_eq!(pc.everything(), before);
    assert_eq!(installer.compare().unwrap(), Vec::<String>::new());
    assert_eq!(pc.files(), ["backup"]);
    assert_eq!(installer.plan_uninstall().unwrap(), []);

    // Again, on top of the old backups.
    let old = fs::read(pc.root.join(r"Suzu\backup\Audio.reg")).unwrap();
    pc.install_and_connect();
    assert_eq!(
        fs::read(pc.root.join(r"Suzu\backup\Audio.reg")).unwrap(),
        old
    );
}

#[test]
fn the_registration_is_the_one_the_engine_gives() {
    let pc = Pc::new();
    pc.install_and_connect();
    let ours = suzu_apo_registration();
    let key = format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID}");
    let found: Vec<_> = pc.hive().open(&key).unwrap().unwrap().values().unwrap();
    assert_eq!(found.len(), ours.len());
    for (name, value) in ours {
        assert_eq!(pc.hive().get(&key, name).unwrap(), Some(value), "{name}");
    }
}

fn suzu_apo_registration() -> Vec<(&'static str, Value)> {
    let ours = suzu_apo::registration();
    let text = |units: &[u16]| {
        let text = String::from_utf16_lossy(units);
        Value::string(text.trim_end_matches('\0'))
    };
    assert_eq!(format!("{{{:?}}}", ours.clsid), CLSID);
    vec![
        ("FriendlyName", text(&ours.szFriendlyName)),
        ("Copyright", text(&ours.szCopyrightInfo)),
        ("MajorVersion", Value::dword(ours.u32MajorVersion)),
        ("MinorVersion", Value::dword(ours.u32MinorVersion)),
        ("Flags", Value::dword(ours.Flags.0 as u32)),
        (
            "MinInputConnections",
            Value::dword(ours.u32MinInputConnections),
        ),
        (
            "MaxInputConnections",
            Value::dword(ours.u32MaxInputConnections),
        ),
        (
            "MinOutputConnections",
            Value::dword(ours.u32MinOutputConnections),
        ),
        (
            "MaxOutputConnections",
            Value::dword(ours.u32MaxOutputConnections),
        ),
        ("MaxInstances", Value::dword(ours.u32MaxInstances)),
        ("NumAPOInterfaces", Value::dword(ours.u32NumAPOInterfaces)),
        (
            "APOInterface0",
            Value::string(&format!("{{{:?}}}", ours.iidAPOInterfaceList[0])),
        ),
    ]
}

#[test]
fn values_that_were_there_come_back() {
    for original in [0, 1] {
        let mut pc = Pc::new();
        pc.hive()
            .set(AUDIO, UNSIGNED, &Value::dword(original))
            .unwrap();
        let before = pc.everything();
        for script in [false, true] {
            pc.install_and_connect();
            // As Windows does after ten failed loads.
            pc.hive()
                .set(&effects(DAC), EFFECTS_OFF, &Value::dword(1))
                .unwrap();
            if script {
                let (code, text) = pc.recover();
                assert_eq!(code, 0, "{text}");
            } else {
                let installer = pc.installer();
                installer
                    .run(&installer.plan_uninstall().unwrap(), &mut Fake::default())
                    .unwrap();
            }
            assert_eq!(pc.everything(), before, "script: {script}");
        }
    }
}

#[test]
fn the_recovery_script_undoes_everything_by_itself() {
    let mut pc = Pc::new();
    let before = pc.everything();
    pc.install_and_connect();
    assert_ne!(pc.everything(), before);
    assert_eq!(
        fs::read_to_string(pc.root.join(r"Suzu\recover.ps1")).unwrap(),
        RECOVER_SCRIPT
    );
    let (code, text) = pc.recover();
    assert_eq!(code, 0, "{text}");
    assert_eq!(pc.everything(), before, "{text}");
    let (code, text) = pc.recover();
    assert_eq!(
        (code, text.trim()),
        (0, "Done."),
        "a second run finds nothing"
    );
    assert_eq!(pc.files().len(), 4, "files stay");
}

#[test]
fn recovery_works_without_backups_too() {
    let mut pc = Pc::new();
    pc.install_and_connect();
    fs::remove_dir_all(pc.root.join(r"Suzu\backup")).unwrap();
    let (code, text) = pc.recover();
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        pc.hive().get(&effects(DAC), MODE_EFFECT).unwrap(),
        None,
        "sound first"
    );
    assert_eq!(
        pc.hive().get(AUDIO, UNSIGNED).unwrap(),
        Some(Value::dword(1))
    );
    assert!(text.contains("there is no backup"), "{text}");
}

#[test]
fn equalizer_apo_keeps_the_setting_it_needs() {
    let mut pc = Pc::new();
    pc.install_and_connect();
    pc.hive().create(r"SOFTWARE\EqualizerAPO").unwrap();
    let steps = pc.installer().plan_uninstall().unwrap();
    assert!(
        !steps
            .iter()
            .any(|s| matches!(s, Step::DeleteValue { name, .. } if name == UNSIGNED))
    );
    let (code, text) = pc.recover();
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        pc.hive().get(AUDIO, UNSIGNED).unwrap(),
        Some(Value::dword(1))
    );
    assert!(
        pc.plan_install()
            .unwrap_err()
            .to_string()
            .contains("Equalizer APO")
    );
}

#[test]
fn unexpected_outputs_are_refused() {
    let refused = |change: fn(&Pc), why: &str| {
        let pc = Pc::new();
        change(&pc);
        let before = pc.everything();
        let error = pc.plan_install().unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert_eq!(pc.everything(), before);
        assert!(!pc.root.join("Suzu").exists());
    };
    for slot in [1, 2, 6, 14] {
        let pc = Pc::new();
        let name = format!("{{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}},{slot}");
        pc.hive()
            .set(
                &effects(DAC),
                &name,
                &Value::string("{13AB3EBD-137E-4903-9D89-60BE8277FD17}"),
            )
            .unwrap();
        assert!(
            pc.plan_install()
                .unwrap_err()
                .to_string()
                .contains("already has an effect")
        );
    }
    refused(
        |pc| pc.hive().delete_value(&effects(DAC), MODES).unwrap(),
        "does not allow",
    );
    refused(
        |pc| {
            pc.hive()
                .set(&effects(DAC), EFFECTS_OFF, &Value::dword(1))
                .unwrap()
        },
        "turned off",
    );
    refused(
        |pc| pc.hive().delete_key(&effects(DAC)).unwrap(),
        "has no key",
    );
    refused(
        |pc| fs::remove_file(pc.root.join(r"new\suzu_apo.dll")).unwrap(),
        "missing",
    );

    let pc = Pc::new();
    let installer = pc.installer();
    for id in [
        "",
        "x",
        r"{0}.{..\..\..\..\Run-0000-0000-000000000000}",
        "{0.0.0.00000000}.",
    ] {
        assert!(installer.plan_connect(id).is_err(), "{id}");
    }
    let error = installer.plan_connect(DAC_ID).unwrap_err().to_string();
    assert!(
        error.contains("no backup"),
        "connecting needs installing first: {error}"
    );
}

#[test]
fn a_failure_can_be_undone() {
    let pc = Pc::new();
    let installer = pc.installer();
    let before = pc.everything();
    let mut broken = Fake {
        broken: true,
        ..Fake::default()
    };
    installer
        .run(&pc.plan_install().unwrap(), &mut broken)
        .unwrap_err();
    assert_eq!(pc.everything(), before, "no restore point, no changes");
    assert!(!pc.root.join("Suzu").exists());

    installer
        .run(&pc.plan_install().unwrap(), &mut Fake::default())
        .unwrap();
    let installed = pc.everything();
    installer
        .run(&installer.plan_connect(DAC_ID).unwrap(), &mut broken)
        .unwrap_err();
    installer
        .run(&installer.plan_disconnect().unwrap(), &mut Fake::default())
        .unwrap();
    assert_eq!(pc.everything(), installed);
}

#[test]
fn a_damaged_backup_stops_everything() {
    let pc = Pc::new();
    pc.install_and_connect();
    let before = pc.everything();
    fs::write(pc.root.join(r"Suzu\backup\Audio.reg"), "junk").unwrap();
    assert!(pc.installer().plan_uninstall().is_err());
    assert!(pc.installer().compare().is_err());
    assert_eq!(pc.everything(), before);
}

/// `regedit` cannot be asked without changing the registry, so this only checks
/// that exporting this PC's own keys works. It reads and never writes.
#[test]
fn exporting_real_keys() {
    let text = backup::export(&Key::local_machine(), AUDIO).unwrap();
    let again = backup::decode(&backup::encode(&text)).unwrap();
    assert_eq!(
        backup::compare(&text, &again).unwrap(),
        Vec::<String>::new()
    );
    assert!(text.lines().count() > 3 || !Path::new(r"C:\Windows\System32\audiodg.exe").exists());
}

#[test]
fn the_link_shows_what_keeps_the_engine_out() {
    let pc = Pc::new();
    let link = || link_in(pc.hive(), &pc.root.join("Suzu"), DAC_ID).unwrap();
    assert_eq!(link(), Link::Missing);
    pc.install_and_connect();
    assert_eq!(link(), Link::Connected);
    let other = format!("{{0.0.0.00000000}}.{OTHER}");
    assert_eq!(
        link_in(pc.hive(), &pc.root.join("Suzu"), &other).unwrap(),
        Link::Missing
    );

    let properties = format!(r"{OUTPUTS}\{DAC}\Properties");
    for key in [effects(DAC), properties] {
        pc.hive().set(&key, EFFECTS_OFF, &Value::dword(1)).unwrap();
        assert_eq!(link(), Link::EffectsOff);
        pc.hive().set(&key, EFFECTS_OFF, &Value::dword(0)).unwrap();
        assert_eq!(link(), Link::Connected);
    }
    pc.hive().delete_value(AUDIO, UNSIGNED).unwrap();
    assert_eq!(link(), Link::Protected);
    pc.hive().delete_value(&effects(DAC), MODE_EFFECT).unwrap();
    assert_eq!(link(), Link::Reset, "as after a driver update");
    let installer = pc.installer();
    let steps = installer.plan_uninstall().unwrap();
    installer.run(&steps, &mut Fake::default()).unwrap();
    assert_eq!(link(), Link::Missing, "the backup alone means nothing");
}

#[test]
fn repair_installs_everything_at_once() {
    let pc = Pc::new();
    let before = pc.everything();
    let steps = pc.plan_repair().unwrap();
    assert_eq!(pc.everything(), before, "planning changes nothing");
    assert_eq!(steps[0], Step::RestorePoint);
    assert_eq!(steps.last(), Some(&Step::RestartAudio));
    assert_eq!(pc.repair(), 1);
    let repaired = pc.everything();

    let other = Pc::new();
    other.install_and_connect();
    let same =
        |text: &str, pc: &Pc| text.replace(&pc.root.display().to_string().replace('\\', r"\\"), "");
    assert_eq!(same(&repaired, &pc), same(&other.everything(), &other));
    assert_eq!(pc.plan_repair().unwrap(), [], "nothing is broken now");

    let installer = pc.installer();
    let steps = installer.plan_uninstall().unwrap();
    installer.run(&steps, &mut Fake::default()).unwrap();
    assert_eq!(pc.everything(), before);
}

#[test]
fn repair_mends_what_was_reset_and_nothing_else() {
    let pc = Pc::new();
    pc.install_and_connect();
    let good = pc.everything();
    let backup = |pc: &Pc| fs::read(pc.root.join(format!(r"Suzu\backup\{DAC}.reg"))).unwrap();
    let first = backup(&pc);
    let breaks: [fn(&Pc); 6] = [
        |pc| pc.hive().delete_value(&effects(DAC), MODE_EFFECT).unwrap(),
        |pc| pc.hive().delete_value(AUDIO, UNSIGNED).unwrap(),
        |pc| pc.hive().set(AUDIO, UNSIGNED, &Value::dword(0)).unwrap(),
        |pc| {
            let class = format!(r"SOFTWARE\Classes\CLSID\{CLSID}");
            pc.hive().delete_key(&class).unwrap();
        },
        |pc| fs::remove_file(pc.root.join(r"Suzu\suzu_apo.dll")).unwrap(),
        |_| {},
    ];
    for (i, broken) in breaks.iter().enumerate() {
        broken(&pc);
        let steps = pc.plan_repair().unwrap();
        assert!(!steps.contains(&Step::RestorePoint));
        assert_eq!(pc.repair(), u32::from(i != 5), "case {i}");
        assert_eq!(pc.everything(), good, "case {i}");
        assert_eq!(backup(&pc), first, "the first backup is kept");
        assert_eq!(pc.plan_repair().unwrap(), []);
    }

    // Windows turns effects off after ten failures.
    let properties = format!(r"{OUTPUTS}\{DAC}\Properties");
    pc.hive()
        .set(&properties, EFFECTS_OFF, &Value::dword(1))
        .unwrap();
    assert!(pc.plan_install().is_err());
    assert_eq!(pc.repair(), 1);
    let off = pc.hive().get(&properties, EFFECTS_OFF).unwrap();
    assert_eq!(off, Some(Value::dword(0)));
}

#[test]
fn repair_replaces_a_dll_that_is_in_use() {
    let pc = Pc::new();
    pc.install_and_connect();
    let real = std::env::current_exe().unwrap();
    let dll = pc.root.join(r"Suzu\suzu_apo.dll");
    // Running it holds it the way Windows Audio does.
    fs::copy(&real, &dll).unwrap();
    let mut running = Command::new(&dll)
        .args(["--ignored", "--exact", "sleeps"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert!(fs::write(&dll, "new").is_err(), "it is in use");
    let mut steps = pc.plan_repair().unwrap();
    assert!(matches!(steps.last(), Some(Step::Tidy(_))));
    steps.pop();
    let result = pc.installer().run(&steps, &mut Fake::default());
    running.kill().unwrap();
    running.wait().unwrap();
    result.unwrap();
    assert_eq!(fs::read(&dll).unwrap(), b"suzu_apo.dll");
    // The old one goes now, or with the next repair.
    assert_eq!(pc.repair(), 0);
    assert_eq!(
        pc.files(),
        ["backup", "recover.ps1", "suzu-setup.exe", "suzu_apo.dll"]
    );
}

#[test]
#[ignore = "only for the test above"]
fn sleeps() {
    std::thread::sleep(std::time::Duration::from_secs(20));
}

#[test]
fn repair_leaves_other_effects_alone() {
    let pc = Pc::new();
    let new = pc.root.join("new");
    let other = format!("{{0.0.0.00000000}}.{OTHER}");
    let result = pc.installer().plan_repair(
        &other,
        &new.join("suzu_apo.dll"),
        &new.join("suzu-setup.exe"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("already has an effect")
    );
}

#[test]
fn repair_waits_for_a_file_that_is_briefly_open() {
    use std::os::windows::fs::OpenOptionsExt;
    let pc = Pc::new();
    pc.install_and_connect();
    let dll = pc.root.join(r"Suzu\suzu_apo.dll");
    fs::write(&dll, "older").unwrap();
    // Shared for reading only, so it cannot be renamed.
    let open = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&dll)
        .unwrap();
    assert_eq!(
        fs::rename(&dll, dll.with_extension("moved"))
            .unwrap_err()
            .raw_os_error(),
        Some(32)
    );
    let scanner = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        drop(open);
    });
    assert_eq!(pc.repair(), 1);
    scanner.join().unwrap();
    assert_eq!(fs::read(&dll).unwrap(), b"suzu_apo.dll");
}
