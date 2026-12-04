//! Self-update of the phone app on Android: installs an APK the app downloaded through a `PackageInstaller` session
//! (Kotlin side in `android/`). The webview has no access: the phone app's own commands call [`ApkInstaller`].
//! Other platforms: [`ApkInstaller::can_install`] is false and the other calls fail with [`Error::Unsupported`].

use std::path::Path;

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[derive(Debug)]
pub enum Error {
    /// Not on Android.
    Unsupported,
    /// Error raised by the Kotlin plugin (message from Android).
    Plugin(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported => f.write_str("in-app install is only available on Android"),
            Error::Plugin(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(target_os = "android")]
pub struct ApkInstaller<R: Runtime>(tauri::plugin::PluginHandle<R>);

#[cfg(not(target_os = "android"))]
pub struct ApkInstaller<R: Runtime>(std::marker::PhantomData<fn() -> R>);

#[cfg(target_os = "android")]
#[derive(serde::Deserialize)]
struct BoolValue {
    value: bool,
}

#[cfg(target_os = "android")]
#[derive(serde::Serialize)]
struct InstallArgs<'a> {
    path: &'a str,
}

#[cfg(target_os = "android")]
fn plugin_error(err: tauri::plugin::mobile::PluginInvokeError) -> Error {
    Error::Plugin(err.to_string())
}

impl<R: Runtime> ApkInstaller<R> {
    /// Whether Android lets this app install packages ("Install unknown apps" switch). Blocking: call it off the
    /// async runtime.
    pub fn can_install(&self) -> Result<bool> {
        #[cfg(target_os = "android")]
        {
            self.0
                .run_mobile_plugin::<BoolValue>("canInstall", ())
                .map(|v| v.value)
                .map_err(plugin_error)
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(false)
        }
    }

    /// Opens the system screen where the user allows this app to install packages.
    pub fn open_settings(&self) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            self.0
                .run_mobile_plugin::<serde::de::IgnoredAny>("openSettings", ())
                .map(|_| ())
                .map_err(plugin_error)
        }
        #[cfg(not(target_os = "android"))]
        {
            Err(Error::Unsupported)
        }
    }

    /// Hands the APK to Android. Returns once the session is committed: the app may be closed by the update right
    /// after (silent install), or Android shows its confirmation dialog. Blocking (copies the file).
    pub fn install(&self, apk: &Path) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            let path = apk
                .to_str()
                .ok_or_else(|| Error::Plugin("non UTF-8 path".into()))?;
            self.0
                .run_mobile_plugin::<serde::de::IgnoredAny>("install", InstallArgs { path })
                .map(|_| ())
                .map_err(plugin_error)
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = apk;
            Err(Error::Unsupported)
        }
    }
}

/// Access to [`ApkInstaller`] from an `AppHandle`, `App` or `Window`.
pub trait ApkInstallerExt<R: Runtime> {
    fn apk_installer(&self) -> &ApkInstaller<R>;
}

impl<R: Runtime, T: Manager<R>> ApkInstallerExt<R> for T {
    fn apk_installer(&self) -> &ApkInstaller<R> {
        self.state::<ApkInstaller<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("apk-installer")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let installer = ApkInstaller(
                api.register_android_plugin("dev.neuron.apkinstaller", "ApkInstallerPlugin")?,
            );
            #[cfg(not(target_os = "android"))]
            let installer = {
                let _ = api;
                ApkInstaller::<R>(std::marker::PhantomData)
            };
            app.manage(installer);
            Ok(())
        })
        .build()
}
