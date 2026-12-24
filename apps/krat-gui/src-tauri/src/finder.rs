#[cfg(target_os = "macos")]
use std::fs;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

use std::path::Path;

use serde::Serialize;

#[cfg(target_os = "macos")]
pub const WORKFLOW_ZIP: &str = "Compress with Krat (.zip)";
#[cfg(target_os = "macos")]
pub const WORKFLOW_ZPAQ: &str = "Compress with Krat (.zpaq)";
#[cfg(target_os = "macos")]
const MARKER: &str = "krat-quick-action-v1";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinderActionsResult {
    pub installed: bool,
    pub paths: Vec<String>,
    pub message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinderStatus {
    pub supported: bool,
    pub installed: bool,
    pub detail: Option<String>,
}

#[cfg(target_os = "macos")]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn info_plist(service_name: &str, bundle_id: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>English</string>
  <key>CFBundleExecutable</key>
  <string>Automator Application Stub</string>
  <key>CFBundleIdentifier</key>
  <string>{bundle_id}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>{name}</string>
  <key>CFBundlePackageType</key>
  <string>AUTM</string>
  <key>CFBundleShortVersionString</key>
  <string>1.0</string>
  <key>CFBundleSignature</key>
  <string>????</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>NSServices</key>
  <array>
    <dict>
      <key>NSMenuItem</key>
      <dict>
        <key>default</key>
        <string>{name}</string>
      </dict>
      <key>NSMessage</key>
      <string>runWorkflowAsService</string>
      <key>NSSendFileTypes</key>
      <array>
        <string>public.item</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
"#,
        bundle_id = xml_escape(bundle_id),
        name = xml_escape(service_name)
    )
}

#[cfg(target_os = "macos")]
fn document_wflow(script: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>AMApplicationBuild</key>
  <string>521</string>
  <key>AMApplicationVersion</key>
  <string>2.10</string>
  <key>AMDocumentVersion</key>
  <string>2</string>
  <key>actions</key>
  <array>
    <dict>
      <key>action</key>
      <dict>
        <key>AMAccepts</key>
        <dict>
          <key>Container</key>
          <string>List</string>
          <key>Optional</key>
          <false/>
          <key>Types</key>
          <array>
            <string>com.apple.cocoa.path</string>
          </array>
        </dict>
        <key>AMActionVersion</key>
        <string>2.0.3</string>
        <key>AMApplication</key>
        <array>
          <string>Automator</string>
        </array>
        <key>AMParameterProperties</key>
        <dict>
          <key>COMMAND_STRING</key>
          <dict/>
          <key>CheckedForUserDefaultShell</key>
          <dict/>
          <key>inputMethod</key>
          <dict/>
          <key>shell</key>
          <dict/>
          <key>source</key>
          <dict/>
        </dict>
        <key>AMProvides</key>
        <dict>
          <key>Container</key>
          <string>List</string>
          <key>Types</key>
          <array>
            <string>com.apple.cocoa.string</string>
          </array>
        </dict>
        <key>ActionBundlePath</key>
        <string>/System/Library/Automator/Run Shell Script.action</string>
        <key>ActionName</key>
        <string>Run Shell Script</string>
        <key>ActionParameters</key>
        <dict>
          <key>COMMAND_STRING</key>
          <string>{script}</string>
          <key>CheckedForUserDefaultShell</key>
          <true/>
          <key>inputMethod</key>
          <integer>1</integer>
          <key>shell</key>
          <string>/bin/zsh</string>
          <key>source</key>
          <string></string>
        </dict>
        <key>BundleIdentifier</key>
        <string>com.apple.RunShellScript</string>
        <key>CFBundleVersion</key>
        <string>2.0.3</string>
        <key>CanShowSelectedItemsWhenRun</key>
        <false/>
        <key>CanShowWhenRun</key>
        <true/>
        <key>Category</key>
        <array>
          <string>AMCategoryUtilities</string>
        </array>
        <key>Class Name</key>
        <string>RunShellScriptAction</string>
        <key>InputUUID</key>
        <string>11111111-1111-1111-1111-111111111111</string>
        <key>Keywords</key>
        <array>
          <string>Shell</string>
          <string>Script</string>
          <string>Command</string>
          <string>Run</string>
          <string>Krat</string>
        </array>
        <key>OutputUUID</key>
        <string>22222222-2222-2222-2222-222222222222</string>
        <key>UUID</key>
        <string>33333333-3333-3333-3333-333333333333</string>
        <key>UnlocalizedApplications</key>
        <array>
          <string>Automator</string>
        </array>
        <key>arguments</key>
        <dict>
          <key>0</key>
          <dict>
            <key>default value</key>
            <integer>0</integer>
            <key>name</key>
            <string>inputMethod</string>
            <key>required</key>
            <string>0</string>
            <key>type</key>
            <string>0</string>
            <key>uuid</key>
            <string>0</string>
          </dict>
          <key>1</key>
          <dict>
            <key>default value</key>
            <string></string>
            <key>name</key>
            <string>source</string>
            <key>required</key>
            <string>0</string>
            <key>type</key>
            <string>0</string>
            <key>uuid</key>
            <string>1</string>
          </dict>
          <key>2</key>
          <dict>
            <key>default value</key>
            <false/>
            <key>name</key>
            <string>CheckedForUserDefaultShell</string>
            <key>required</key>
            <string>0</string>
            <key>type</key>
            <string>0</string>
            <key>uuid</key>
            <string>2</string>
          </dict>
          <key>3</key>
          <dict>
            <key>default value</key>
            <string>/bin/zsh</string>
            <key>name</key>
            <string>shell</string>
            <key>required</key>
            <string>0</string>
            <key>type</key>
            <string>0</string>
            <key>uuid</key>
            <string>3</string>
          </dict>
          <key>4</key>
          <dict>
            <key>default value</key>
            <string></string>
            <key>name</key>
            <string>COMMAND_STRING</string>
            <key>required</key>
            <string>0</string>
            <key>type</key>
            <string>0</string>
            <key>uuid</key>
            <string>4</string>
          </dict>
        </dict>
        <key>isViewVisible</key>
        <true/>
        <key>location</key>
        <string>309.000000:417.000000</string>
        <key>nibPath</key>
        <string>/System/Library/Automator/Run Shell Script.action/Contents/Resources/Base.lproj/main.nib</string>
      </dict>
      <key>isViewVisible</key>
      <true/>
    </dict>
  </array>
  <key>connectors</key>
  <dict/>
  <key>workflowMetaData</key>
  <dict>
    <key>applicationBundleIDsByPath</key>
    <dict>
      <key>/System/Library/CoreServices/Finder.app</key>
      <string>com.apple.finder</string>
    </dict>
    <key>applicationPaths</key>
    <array>
      <string>/System/Library/CoreServices/Finder.app</string>
    </array>
    <key>inputTypeIdentifier</key>
    <string>com.apple.Automator.fileSystemObject</string>
    <key>outputTypeIdentifier</key>
    <string>com.apple.Automator.nothing</string>
    <key>presentationMode</key>
    <integer>15</integer>
    <key>processesInput</key>
    <integer>0</integer>
    <key>serviceApplicationBundleID</key>
    <string>com.apple.finder</string>
    <key>serviceApplicationPath</key>
    <string>/System/Library/CoreServices/Finder.app</string>
    <key>serviceInputTypeIdentifier</key>
    <string>com.apple.Automator.fileSystemObject</string>
    <key>serviceOutputTypeIdentifier</key>
    <string>com.apple.Automator.nothing</string>
    <key>serviceProcessesInput</key>
    <integer>0</integer>
    <key>workflowTypeIdentifier</key>
    <string>com.apple.Automator.servicesMenu</string>
  </dict>
</dict>
</plist>
"#,
        script = xml_escape(script)
    )
}

#[cfg(target_os = "macos")]
fn launcher_script(format: &str, fallback_exe: &Path) -> String {
    let fallback = shell_single_quote(&fallback_exe.to_string_lossy());
    format!(
        r#"# {marker}
KRAT="/Applications/Krat.app/Contents/MacOS/krat-gui"
if [ ! -x "$KRAT" ]; then KRAT={fallback}; fi
if [ ! -x "$KRAT" ]; then
  osascript -e 'display alert "Krat" message "Open Krat from Applications once, then try this action again."'
  exit 1
fi
exec "$KRAT" --compress {format} "$@""#,
        marker = MARKER,
        fallback = fallback,
        format = format
    )
}

#[cfg(target_os = "macos")]
fn services_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "could not find your home folder".to_string())?;
    #[cfg(target_os = "macos")]
    {
        Ok(home.join("Library").join("Services"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(home.join(".krat").join("services"))
    }
}

#[cfg(target_os = "macos")]
fn write_workflow(
    dir: &Path,
    name: &str,
    bundle_id: &str,
    script: &str,
) -> Result<PathBuf, String> {
    let workflow = dir.join(format!("{name}.workflow"));
    let contents = workflow.join("Contents");
    fs::create_dir_all(&contents)
        .map_err(|e| format!("could not create {}: {e}", contents.display()))?;
    fs::write(contents.join("Info.plist"), info_plist(name, bundle_id))
        .map_err(|e| format!("could not write Info.plist: {e}"))?;
    fs::write(contents.join("document.wflow"), document_wflow(script))
        .map_err(|e| format!("could not write document.wflow: {e}"))?;
    Ok(workflow)
}

#[cfg(target_os = "macos")]
fn refresh_services() {
    #[cfg(target_os = "macos")]
    {
        for flag in ["-update", "-flush"] {
            let _ = std::process::Command::new("/System/Library/CoreServices/pbs")
                .arg(flag)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_registry_keys() -> [&'static str; 4] {
    [
        r"HKCU\Software\Classes\*\shell\KratZip",
        r"HKCU\Software\Classes\*\shell\KratZpaq",
        r"HKCU\Software\Classes\Directory\shell\KratZip",
        r"HKCU\Software\Classes\Directory\shell\KratZpaq",
    ]
}

#[cfg(any(target_os = "windows", test))]
fn windows_registry_add_commands(exe: &Path) -> Vec<Vec<String>> {
    let exe_text = exe.to_string_lossy();
    let icon = format!("\"{}\",0", exe_text);
    let entries = [
        ("*", "KratZip", "Compress with Krat (.zip)", "zip"),
        ("*", "KratZpaq", "Compress with Krat (.zpaq)", "zpaq"),
        ("Directory", "KratZip", "Compress with Krat (.zip)", "zip"),
        (
            "Directory",
            "KratZpaq",
            "Compress with Krat (.zpaq)",
            "zpaq",
        ),
    ];
    let mut commands = Vec::new();
    for (scope, verb, label, format) in entries {
        let key = format!(r"HKCU\Software\Classes\{scope}\shell\{verb}");
        let command = format!("\"{}\" --compress {} \"%1\"", exe_text, format);
        commands.push(vec![
            "add".into(),
            key.clone(),
            "/ve".into(),
            "/d".into(),
            label.into(),
            "/f".into(),
        ]);
        commands.push(vec![
            "add".into(),
            key.clone(),
            "/v".into(),
            "Icon".into(),
            "/d".into(),
            icon.clone(),
            "/f".into(),
        ]);
        commands.push(vec![
            "add".into(),
            format!("{key}\\command"),
            "/ve".into(),
            "/d".into(),
            command,
            "/f".into(),
        ]);
    }
    commands
}

#[cfg(any(target_os = "windows", test))]
fn windows_registry_delete_commands() -> Vec<Vec<String>> {
    windows_registry_keys()
        .iter()
        .map(|key| vec!["delete".into(), (*key).to_string(), "/f".into()])
        .collect()
}

#[cfg(target_os = "windows")]
fn run_reg(args: &[String]) -> Result<(), String> {
    let output = std::process::Command::new("reg")
        .args(args)
        .output()
        .map_err(|e| format!("could not run reg.exe: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "reg.exe {} failed: {}",
            args.first().map(String::as_str).unwrap_or("?"),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn windows_registry_count() -> usize {
    windows_registry_keys()
        .iter()
        .filter(|key| {
            std::process::Command::new("reg")
                .args(["query", key])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        })
        .count()
}

#[cfg_attr(target_os = "windows", allow(clippy::needless_return))]
pub fn install(exe_fallback: &Path) -> Result<FinderActionsResult, String> {
    #[cfg(target_os = "windows")]
    {
        let commands = windows_registry_add_commands(exe_fallback);
        for args in &commands {
            run_reg(args)?;
        }
        let keys = windows_registry_keys();
        return Ok(FinderActionsResult {
            installed: true,
            paths: keys.iter().map(|key| (*key).to_string()).collect(),
            message: "Registered Explorer context menu entries: right-click a file or folder to compress with Krat (.zip or .zpaq).".into(),
        });
    }
    #[cfg(target_os = "macos")]
    {
        let dir = services_dir()?;
        fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        let zip = write_workflow(
            &dir,
            WORKFLOW_ZIP,
            "dev.krat.archiver.quickaction.zip",
            &launcher_script("zip", exe_fallback),
        )?;
        let zpaq = write_workflow(
            &dir,
            WORKFLOW_ZPAQ,
            "dev.krat.archiver.quickaction.zpaq",
            &launcher_script("zpaq", exe_fallback),
        )?;
        refresh_services();
        Ok(FinderActionsResult {
            installed: true,
            paths: vec![
                zip.to_string_lossy().to_string(),
                zpaq.to_string_lossy().to_string(),
            ],
            message: "Installed Finder Quick Actions: right-click a file or folder and look under Quick Actions (or Services).".into(),
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = exe_fallback;
        Ok(FinderActionsResult {
            installed: false,
            paths: Vec::new(),
            message: "Finder Quick Actions and Explorer context menus are available on macOS and Windows only."
                .into(),
        })
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn ensure_installed(exe_fallback: &Path) {
    #[cfg(target_os = "windows")]
    {
        // Registration is idempotent and keeps the command path current if the app moved.
        let _ = install(exe_fallback);
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(dir) = services_dir() else {
            return;
        };
        let expected = [
            (
                WORKFLOW_ZIP,
                document_wflow(&launcher_script("zip", exe_fallback)),
            ),
            (
                WORKFLOW_ZPAQ,
                document_wflow(&launcher_script("zpaq", exe_fallback)),
            ),
        ];
        let up_to_date = expected.iter().all(|(name, wanted)| {
            let path = dir.join(format!("{name}.workflow/Contents/document.wflow"));
            fs::read_to_string(path)
                .map(|current| &current == wanted)
                .unwrap_or(false)
        });
        if !up_to_date {
            let _ = install(exe_fallback);
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = exe_fallback;
    }
}

#[cfg_attr(target_os = "windows", allow(clippy::needless_return))]
pub fn status() -> FinderStatus {
    #[cfg(target_os = "windows")]
    {
        let count = windows_registry_count();
        return FinderStatus {
            supported: true,
            installed: count == 4,
            detail: Some(format!(
                "{count}/4 Explorer context menu entries registered"
            )),
        };
    }
    #[cfg(target_os = "macos")]
    {
        let dir = match services_dir() {
            Ok(d) => d,
            Err(e) => {
                return FinderStatus {
                    supported: true,
                    installed: false,
                    detail: Some(e),
                }
            }
        };
        let zip = dir.join(format!("{}.workflow", WORKFLOW_ZIP));
        let zpaq = dir.join(format!("{}.workflow", WORKFLOW_ZPAQ));
        let mut count = 0;
        if zip.exists() {
            count += 1;
        }
        if zpaq.exists() {
            count += 1;
        }
        FinderStatus {
            supported: true,
            installed: count == 2,
            detail: Some(format!("{count}/2 quick actions installed")),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        FinderStatus {
            supported: false,
            installed: false,
            detail: Some(
                "Quick Actions and Explorer context menus are available on macOS and Windows only"
                    .into(),
            ),
        }
    }
}

#[cfg_attr(target_os = "windows", allow(clippy::needless_return))]
pub fn uninstall() -> Result<FinderActionsResult, String> {
    #[cfg(target_os = "windows")]
    {
        let commands = windows_registry_delete_commands();
        let mut last_error = None;
        for args in &commands {
            if let Err(err) = run_reg(args) {
                last_error = Some(err);
            }
        }
        let status = status();
        if status.installed {
            return Err(last_error
                .unwrap_or_else(|| "could not remove Explorer context menu entries".into()));
        }
        return Ok(FinderActionsResult {
            installed: false,
            paths: windows_registry_keys()
                .iter()
                .map(|key| (*key).to_string())
                .collect(),
            message: "Removed Explorer context menu entries.".into(),
        });
    }
    #[cfg(target_os = "macos")]
    {
        let dir = services_dir()?;
        let mut removed = Vec::new();
        for name in [WORKFLOW_ZIP, WORKFLOW_ZPAQ] {
            let path = dir.join(format!("{name}.workflow"));
            if path.exists() {
                let _ = fs::remove_dir_all(&path);
                removed.push(path.to_string_lossy().to_string());
            }
        }
        refresh_services();
        Ok(FinderActionsResult {
            installed: false,
            paths: removed,
            message: "Removed Finder Quick Actions.".into(),
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(FinderActionsResult {
            installed: false,
            paths: Vec::new(),
            message: "Finder Quick Actions and Explorer context menus are available on macOS and Windows only."
                .into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn workflow_templates_are_complete_and_escaped() {
        let plist = info_plist(WORKFLOW_ZIP, "dev.krat.archiver.quickaction.zip");
        assert!(plist.contains("<string>Compress with Krat (.zip)</string>"));
        assert!(plist.contains("<string>runWorkflowAsService</string>"));
        assert!(plist.contains("<string>public.item</string>"));

        let script = launcher_script(
            "zip",
            Path::new("/Applications/Krat.app/Contents/MacOS/krat-gui"),
        );
        let wflow = document_wflow(&script);
        assert!(wflow.contains("krat-quick-action-v1"));
        assert!(wflow.contains("--compress zip"));
        assert!(wflow.contains("com.apple.Automator.servicesMenu"));
        assert!(wflow.contains("<integer>15</integer>"));

        let zpaq = document_wflow(&launcher_script("zpaq", Path::new("/tmp/a&b/krat-gui")));
        assert!(zpaq.contains("--compress zpaq"));
        assert!(zpaq.contains("&amp;"));
    }

    #[test]
    fn windows_registry_commands_cover_files_and_folders() {
        let exe = Path::new(r"C:\Program Files\Krat\krat-gui.exe");
        let commands = windows_registry_add_commands(exe);
        assert_eq!(commands.len(), 12);
        assert_eq!(windows_registry_keys().len(), 4);
        assert_eq!(windows_registry_delete_commands().len(), 4);
        let joined: Vec<String> = commands.iter().map(|args| args.join(" ")).collect();
        assert!(joined
            .iter()
            .any(|line| line.contains(r"Software\Classes\*\shell\KratZip")
                && line.contains("Compress with Krat (.zip)")));
        assert!(joined
            .iter()
            .any(|line| line.contains(r"KratZpaq\command")
                && line.contains("--compress zpaq \"%1\"")));
        assert!(joined
            .iter()
            .any(|line| line.contains(r"Software\Classes\Directory\shell\KratZip")));
        assert!(joined
            .iter()
            .any(|line| line.contains(r#""C:\Program Files\Krat\krat-gui.exe",0"#)));
        let deletes = windows_registry_delete_commands();
        assert!(deletes
            .iter()
            .all(|args| args[0] == "delete" && args[2] == "/f"));
    }
}
