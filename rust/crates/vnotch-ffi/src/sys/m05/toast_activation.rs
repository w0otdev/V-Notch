//! Route a badge click through the original toast's source and default action.

use std::mem::size_of_val;
use std::path::{Component, Path, Prefix};
use std::ptr;

use vnotch_core::media::platform::is_browser_app;
use windows::ApplicationModel::AppInfo;
use windows::Data::Xml::Dom::{XmlDocument, XmlLoadSettings};
use windows::Foundation::Uri;
use windows::Storage::Streams::DataWriter;
use windows::System::{Launcher, LauncherOptions};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoAllowSetForegroundWindow, CoCreateInstance, CoTaskMemFree,
};
use windows::Win32::System::Variant::{VT_UI1, VT_VECTOR};
use windows::Win32::UI::Notifications::INotificationActivationCallback;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromIDList, SHCreateItemFromParsingName};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows_sys::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};

use super::display_settings::ComApartment;
use super::notifications::winrt_datetime_to_unix_ms;
use super::toast_history::toast_payload;
use super::{from_wide_z, to_wide_null};
use crate::sys::m09::shell_launcher::{build_app_catalog, shell_execute_open};

const APP_MODEL: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3);
static APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: APP_MODEL,
    pid: 5,
};
static TOAST_ACTIVATOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: APP_MODEL,
    pid: 26,
};

enum DefaultAction {
    Foreground(String),
    Protocol {
        uri: HSTRING,
        target_family: HSTRING,
    },
}

fn load_xml(payload: &[u8]) -> Option<XmlDocument> {
    let xml = XmlDocument::new().ok()?;
    let settings = XmlLoadSettings::new().ok()?;
    settings.SetProhibitDtd(true).ok()?;
    settings.SetResolveExternals(false).ok()?;
    let writer = DataWriter::new().ok()?;
    writer.WriteBytes(payload).ok()?;
    xml.LoadXmlFromBufferWithSettings(&writer.DetachBuffer().ok()?, &settings)
        .ok()?;
    Some(xml)
}

fn default_action(payload: &[u8]) -> Option<DefaultAction> {
    let toast = load_xml(payload)?.DocumentElement().ok()?;
    if toast.NodeName().ok()? != "toast" {
        return None;
    }
    let launch = toast.GetAttribute(&"launch".into()).ok()?;
    match toast
        .GetAttribute(&"activationType".into())
        .ok()?
        .to_string_lossy()
        .as_str()
    {
        "" | "foreground" => Some(DefaultAction::Foreground(launch.to_string_lossy())),
        "protocol" if !launch.is_empty() => Some(DefaultAction::Protocol {
            uri: launch,
            target_family: toast
                .GetAttribute(&"protocolActivationTargetApplicationPfn".into())
                .ok()?,
        }),
        _ => None,
    }
}

fn registered_activator(app_id: &str) -> Option<GUID> {
    let subkey = to_wide_null(&format!(r"AppUserModelId\{app_id}"));
    let mut buf = [0u16; 40];
    let mut bytes = u32::try_from(size_of_val(&buf)).ok()?;
    // SAFETY: HKCR merges the user's and machine's class registrations. All buffers are bounded.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            subkey.as_ptr(),
            windows_sys::core::w!("CustomActivator"),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &raw mut bytes,
        )
    };
    if rc != 0 {
        return None;
    }
    GUID::try_from(from_wide_z(&buf).trim_matches(['{', '}'])).ok()
}

fn shortcut_activator(shortcut: &IShellItem2, app_id: &str) -> Option<GUID> {
    // SAFETY: The shell item and keys remain valid for the synchronous calls.
    unsafe {
        let id = shortcut.GetString(&raw const APP_ID).ok()?;
        let matches = id.to_string().is_ok_and(|s| s == app_id);
        CoTaskMemFree(Some(id.0.cast()));
        if !matches {
            return None;
        }
        shortcut.GetCLSID(&raw const TOAST_ACTIVATOR).ok()
    }
}

fn complete_shortcut_pidl(mut bytes: &[u8]) -> bool {
    let mut has_item = false;
    while let Some((size, remaining)) = bytes.split_first_chunk::<2>() {
        match usize::from(u16::from_le_bytes(*size)) {
            0 => return has_item && remaining.is_empty(),
            size if (2..=bytes.len()).contains(&size) => bytes = &bytes[size..],
            _ => return false,
        }
        has_item = true;
    }
    false
}

fn preferred_shortcut(app_id: &str) -> Option<IShellItem2> {
    let path = HSTRING::from(format!(r"shell:AppsFolder\{app_id}"));
    let mut key = PROPERTYKEY::default();
    // SAFETY: The Shell supplies the byte vector. Check its variant tag, bounds and PIDL
    // terminator before passing it back to the Shell while its owning PROPVARIANT is alive.
    unsafe {
        let app: IShellItem2 = SHCreateItemFromParsingName(&path, None).ok()?;
        PSGetPropertyKeyFromName(
            windows::core::w!("System.AppUserModel.BestShortcut"),
            &raw mut key,
        )
        .ok()?;
        let value = app.GetProperty(&raw const key).ok()?;
        if value.vt() != (VT_VECTOR | VT_UI1) {
            return None;
        }
        let bytes = value.Anonymous.Anonymous.Anonymous.caub;
        if bytes.pElems.is_null() || bytes.cElems > u32::from(u16::MAX) {
            return None;
        }
        let pidl = std::slice::from_raw_parts(bytes.pElems, bytes.cElems as usize);
        if !complete_shortcut_pidl(pidl) {
            return None;
        }
        SHCreateItemFromIDList(pidl.as_ptr().cast()).ok()
    }
}

fn packaged_activator(app: &AppInfo, app_id: &str) -> Option<GUID> {
    let (_, entry) = app_id.split_once('!')?;
    if !entry
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }
    let location = app.Package().ok()?.InstalledPath().ok()?.to_os_string();
    let manifest = Path::new(&location).join("AppxManifest.xml");
    let xml = load_xml(&std::fs::read(manifest).ok()?)?;
    let query = format!(
        "/*[local-name()='Package']/*[local-name()='Applications']/*[local-name()='Application' and @Id='{entry}']/*[local-name()='Extensions']/*[local-name()='Extension' and @Category='windows.toastNotificationActivation']/*[local-name()='ToastNotificationActivation']/@ToastActivatorCLSID"
    );
    let clsid = xml.SelectSingleNode(&query.into()).ok()?.InnerText().ok()?;
    GUID::try_from(clsid.to_string_lossy().trim_matches(['{', '}'])).ok()
}

fn find_activator(app: &AppInfo, app_id: &str) -> Option<GUID> {
    if app_id.contains('!') {
        return packaged_activator(app, app_id).or_else(|| registered_activator(app_id));
    }
    registered_activator(app_id)
        .or_else(|| preferred_shortcut(app_id).and_then(|item| shortcut_activator(&item, app_id)))
        .or_else(|| {
            let catalog = build_app_catalog();
            let mut candidates = catalog
                .into_iter()
                .filter(|item| {
                    Path::new(&item.target)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                })
                .filter_map(|item| {
                    let path = HSTRING::from(item.target.as_str());
                    // SAFETY: The catalog supplies a shortcut path and COM is initialized.
                    let shortcut = unsafe { SHCreateItemFromParsingName(&path, None) }.ok()?;
                    shortcut_activator(&shortcut, app_id)
                });
            let first = candidates.next()?;
            candidates
                .all(|candidate| candidate == first)
                .then_some(first)
        })
}

fn invoke_callback(clsid: &GUID, app_id: &str, launch: &str) -> bool {
    let app_id = HSTRING::from(app_id);
    let launch = HSTRING::from(launch);
    // SAFETY: Request only the registered out-of-process notification callback. Windows owns
    // marshalling. No inline-reply input or action-button arguments belong to a body click.
    unsafe {
        let Ok(callback): Result<INotificationActivationCallback, _> =
            CoCreateInstance(clsid, None, CLSCTX_LOCAL_SERVER)
        else {
            return false;
        };
        let _ = CoAllowSetForegroundWindow(&callback, None);
        callback
            .Activate(PCWSTR(app_id.as_ptr()), PCWSTR(launch.as_ptr()), &[])
            .is_ok()
    }
}

const BLOCKED_PROTOCOL_SCHEMES: &[&str] = &[
    "file",
    "javascript",
    "vbscript",
    "data",
    "ms-msdt",
    "search-ms",
    "ms-officecmd",
    "ms-appinstaller",
    "hta",
    "wscript",
];

fn is_safe_toast_protocol_uri(raw: &str, scheme: &str) -> bool {
    let trimmed_scheme = scheme.trim();
    if raw.trim().is_empty()
        || trimmed_scheme.is_empty()
        || raw.chars().any(char::is_control)
        || trimmed_scheme.chars().any(char::is_control)
        || raw.starts_with(r"\\")
        || raw.starts_with("//")
        || raw.contains(r"\\")
    {
        return false;
    }
    !BLOCKED_PROTOCOL_SCHEMES
        .iter()
        .any(|blocked| trimmed_scheme.eq_ignore_ascii_case(blocked))
}

fn launch_protocol(uri: &HSTRING, target_family: &HSTRING) -> bool {
    let raw = uri.to_string_lossy();
    let Ok(parsed) = Uri::CreateUri(uri) else {
        return false;
    };
    let Ok(scheme) = parsed.SchemeName() else {
        return false;
    };
    if !is_safe_toast_protocol_uri(&raw, &scheme.to_string_lossy()) {
        return false;
    }
    let Ok(options) = LauncherOptions::new() else {
        return false;
    };
    if !target_family.is_empty()
        && options
            .SetTargetApplicationPackageFamilyName(target_family)
            .is_err()
    {
        return false;
    }
    Launcher::LaunchUriWithOptionsAsync(&parsed, &options)
        .and_then(|op| op.join())
        .unwrap_or(false)
}

fn live_source(id: u32, creation_ms: i64, app_id: &str) -> Option<(AppInfo, i64)> {
    if app_id.trim().is_empty()
        || app_id == "."
        || app_id == ".."
        || app_id.chars().any(char::is_control)
    {
        return None;
    }
    let listener = UserNotificationListener::Current().ok()?;
    if listener.GetAccessStatus() != Ok(UserNotificationListenerAccessStatus::Allowed) {
        return None;
    }
    let live = listener.GetNotification(id).ok()?;
    let created = live.CreationTime().ok()?.UniversalTime;
    let app = live.AppInfo().ok()?;
    (winrt_datetime_to_unix_ms(created) == creation_ms && app.AppUserModelId().ok()? == app_id)
        .then_some((app, created))
}

fn is_local_executable(app_id: &str) -> bool {
    let path = Path::new(app_id);
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && path.is_absolute()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && path.is_file()
}

/// Checks the live listener entry before routing the click. A recycled ID or withdrawn
/// notification must never borrow the launch arguments of its replacement.
#[must_use]
pub fn activate_notification(id: u32, creation_ms: i64, app_id: &str) -> bool {
    let Ok(_com) = ComApartment::new() else {
        return false;
    };
    let Some((app, created)) = live_source(id, creation_ms, app_id) else {
        return false;
    };
    let browser = is_browser_app(app_id)
        || app
            .DisplayInfo()
            .and_then(|info| info.DisplayName())
            .is_ok_and(|name| is_browser_app(&name.to_string_lossy()));
    if app_id.contains(['\\', '/', ':']) {
        return !browser && is_local_executable(app_id) && shell_execute_open(app_id).is_ok();
    }
    match toast_payload(id, app_id, created)
        .as_deref()
        .and_then(default_action)
    {
        Some(DefaultAction::Protocol { uri, target_family }) if !browser => {
            return launch_protocol(&uri, &target_family);
        }
        Some(DefaultAction::Foreground(launch)) if !browser || !launch.is_empty() => {
            if let Some(clsid) = find_activator(&app, app_id) {
                return invoke_callback(&clsid, app_id, &launch);
            }
        }
        _ => {}
    }
    !browser && shell_execute_open(&format!(r"shell:AppsFolder\{app_id}")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_pidl_requires_complete_items_and_a_final_terminator() {
        assert!(complete_shortcut_pidl(&[4, 0, 1, 2, 3, 0, 7, 0, 0]));
        for invalid in [
            &[][..],
            &[0, 0],
            &[1, 0, 0],
            &[4, 0, 1],
            &[2, 0],
            &[2, 0, 0, 0, 1],
        ] {
            assert!(!complete_shortcut_pidl(invalid));
        }
    }

    #[test]
    fn identical_visuals_keep_their_own_default_launch_arguments() {
        let _com = ComApartment::new().unwrap();
        for arg in ["profile-A|tab-1", "profile-B|tab-2"] {
            let payload = format!(
                r#"<toast launch="{arg}&amp;x"><visual><binding template="ToastGeneric"><text>Message</text></binding></visual><actions><action content="Ignore" arguments="dismiss"/></actions></toast>"#
            );
            assert!(
                matches!(default_action(payload.as_bytes()), Some(DefaultAction::Foreground(actual)) if actual == format!("{arg}&x"))
            );
        }
        assert!(default_action(br#"<toast activationType="background" launch="sync"/>"#).is_none());
    }

    #[test]
    fn protocol_uri_filter_blocks_unsafe_schemes_unc_and_control_chars() {
        for (raw, scheme) in [
            ("file:///C:/Windows/win.ini", "file"),
            ("javascript:alert(1)", "javascript"),
            ("vbscript:msgbox(1)", "vbscript"),
            ("data:text/html,hi", "data"),
            ("ms-msdt:/id PCWDiagnostic", "ms-msdt"),
            ("search-ms:query=secret", "search-ms"),
            ("ms-officecmd:run", "ms-officecmd"),
            (
                "ms-appinstaller:?source=https://evil.test/a.msix",
                "ms-appinstaller",
            ),
            ("hta:evil", "hta"),
            ("wscript:evil", "wscript"),
            (r"\\attacker\share\file", "file"),
            ("https://example.com/\npath", "https"),
            ("custom://host/\\\\share", "custom"),
        ] {
            assert!(
                !is_safe_toast_protocol_uri(raw, scheme),
                "should block {raw}"
            );
        }
        assert!(is_safe_toast_protocol_uri(
            "https://github.com/w0otdev/V-Notch",
            "https"
        ));
        assert!(is_safe_toast_protocol_uri("slack://open?team=T1", "slack"));
    }
}
