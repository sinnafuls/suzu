<p align="center">
  <img src="assets/suzu.ico" alt="" width="96">
</p>

<h1 align="center">Suzu</h1>

<p align="center">
  <strong>Tuned in tin.</strong><br>
  A small system-wide parametric EQ for Windows 11, made for IEMs on a USB DAC.
</p>

<p align="center">
  <a href="https://github.com/sinnafuls/suzu/actions/workflows/ci.yml"><img src="https://github.com/sinnafuls/suzu/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-11-c8c8cc?style=flat&colorA=222222" alt="Windows 11">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-DEA584?style=flat&colorA=222222&logo=rust&logoColor=white" alt="Rust"></a>
  <a href="#licence"><img src="https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-3FB950?style=flat&colorA=222222" alt="Licence: MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#what-this-changes-on-your-system">What it changes</a> ·
  <a href="#if-there-is-no-sound">No sound?</a> ·
  <a href="#build">Build</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

Suzu changes the sound of everything that plays on one output. It has its own audio engine, so it needs no other EQ
software. The engine runs inside Windows Audio and keeps working with the window and the tray icon closed.

> [!NOTE]
> Suzu is new, and has only been used on one PC, with one DAC. It has not been tested on a fresh Windows 11.

## Download

Get the setup from [Releases](https://github.com/sinnafuls/suzu/releases). It needs Windows 11 (x64). The programs have
no code-signing certificate, so Windows may warn about an unknown publisher.

It puts the app in `C:\Program Files\Suzu\App` and a shortcut in the Start menu. It changes nothing about your sound:
that starts with **Install** in Suzu's Settings. Removing Suzu in Windows' settings takes the audio engine out first.
Your profiles stay.

## At a glance

| | |
|---|---|
| **Bands** | Up to 20: peak, low shelf and high shelf. Drag them on the graph or type in the table. |
| **Automatic preamp** | Lowers the volume just enough that boosts cannot clip. |
| **Profiles** | Grouped by IEM. Each output remembers its last one. |
| **Find an EQ** | Ctrl+K searches [AutoEq](https://github.com/jaakkopasanen/AutoEq)'s measurements. Hear one, then add it. |
| **Compare** | Your changes against the saved profile, at the same loudness. |
| **Import and export** | AutoEq and Equalizer APO text files. |
| **Tray icon** | Switches profiles without opening the window. |

## What this changes on your system

Nothing changes until you press **Install** in Settings and answer Windows' question about administrator rights. Then:

1. **A Windows protection is turned off for the whole PC.** Windows only loads signed audio effects, and Suzu has no such signature. So it sets `DisableProtectedAudioDG` to 1. Any audio effect that an administrator installs could then load, not only Suzu's, and some apps may refuse to play protected music or video.
2. **The engine runs inside Windows Audio.** If it crashed, all sound would stop until Windows starts it again.
3. A restore point named `Before Suzu engine` is made. This needs System Restore to be on.
4. Files go to `C:\Program Files\Suzu`, with a backup of the audio settings in `backup`.
5. The engine is registered in two keys under `HKEY_LOCAL_MACHINE\SOFTWARE\Classes`, and set as the effect of the output you chose. Suzu refuses outputs that already have an effect.
6. Windows Audio restarts, so all sound stops for a few seconds.

**Repair** does whatever part of this a Windows or driver update has undone. It also turns audio enhancements for that output on again.

**Uninstall** puts all of it back, for every output, and turns the protection on again if Suzu turned it off. It leaves the backup, the restore point and your profiles. Without the EQ, music can be louder.

"Start tray with Windows" is off. Turning it on adds one value to your own `Run` key.

The exact keys, all under `HKEY_LOCAL_MACHINE\SOFTWARE`:

| Key | What Suzu writes |
|---|---|
| `Classes\CLSID\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}` | The engine's COM class, a new key |
| `Classes\AudioEngine\AudioProcessingObjects\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}` | The engine in Windows' list of audio effects, a new key |
| `Microsoft\Windows\CurrentVersion\Audio` | `DisableProtectedAudioDG` = 1 |
| `Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\<output>\FxProperties` | `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6` = the engine's ID |

`suzu-setup.exe repair <output>` prints every change without making it, unless you add `--apply`.

### If there is no sound

Open PowerShell as administrator and run:

```powershell
powershell -ExecutionPolicy Bypass -File "C:\Program Files\Suzu\recover.ps1"
```

It takes the engine out without needing Suzu itself.

## Good to know

- **Windows cannot see which IEMs you wear,** only the DAC. You choose the profile.
- **Exclusive mode skips the EQ.** This includes ASIO, and players set to WASAPI exclusive.
- **AutoEq's presets are a starting point.** They aim for its default target. For another one, use [autoeq.app](https://autoeq.app) and import the result.
- **Suzu goes online only for "Find an EQ",** and only to `raw.githubusercontent.com`.

| What | Where |
|---|---|
| Profiles | `%APPDATA%\Suzu` |
| The EQ that plays now | `%ProgramData%\Suzu` |
| Downloaded presets, safe to delete | `%LOCALAPPDATA%\Suzu` |

## Build

You need Windows 11 (x64), [Rust](https://rustup.rs) 1.95 or later, and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/sinnafuls/suzu.git
cd suzu
cargo build --release --workspace
.\target\release\suzu.exe
```

`suzu.exe`, `suzu-setup.exe` and `suzu_apo.dll` in `target\release` must stay together. `packaging\package.ps1` builds the
installer with [Inno Setup](https://jrsoftware.org/isinfo.php) 6.7.

## Contributing

Bug reports and pull requests are welcome in [issues](https://github.com/sinnafuls/suzu/issues) and
[pull requests](https://github.com/sinnafuls/suzu/pulls). The tests never touch the real registry or audio service.
Before you open a pull request, run:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

After changing a dependency, run `packaging\licences.ps1` too.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as you prefer. The licences of what is built in are in
[THIRD-PARTY.txt](THIRD-PARTY.txt). Thanks to [Jaakko Pasanen](https://github.com/jaakkopasanen) for AutoEq.
