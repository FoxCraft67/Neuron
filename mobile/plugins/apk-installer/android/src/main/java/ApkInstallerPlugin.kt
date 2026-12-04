package dev.neuron.apkinstaller

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import app.tauri.Logger
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class InstallArgs {
  lateinit var path: String
}

/**
 * Self-update of the phone app: installs an APK the app downloaded itself through a PackageInstaller session.
 * Android 12+ skips the confirmation when it can (USER_ACTION_NOT_REQUIRED); otherwise the system shows its
 * "Update this app?" dialog (see [InstallStatusReceiver]).
 */
@TauriPlugin
class ApkInstallerPlugin(private val activity: Activity) : Plugin(activity) {

  /** Whether "Install unknown apps" is allowed for Neuron. */
  @Command
  fun canInstall(invoke: Invoke) {
    val ret = JSObject()
    ret.put("value", activity.packageManager.canRequestPackageInstalls())
    invoke.resolve(ret)
  }

  /** Opens the "Install unknown apps" switch of Neuron in the system settings. */
  @Command
  fun openSettings(invoke: Invoke) {
    try {
      val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.packageName))
      activity.startActivity(intent)
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }

  /** Copies the APK into an install session and commits it; resolves once the system took it over. */
  @Command
  fun install(invoke: Invoke) {
    val args = invoke.parseArgs(InstallArgs::class.java)
    // The copy of a ~50 MB file stays off the thread that runs plugin commands.
    Thread {
      try {
        commit(File(args.path))
        invoke.resolve()
      } catch (e: Exception) {
        Logger.error("apk-installer: install failed: $e")
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  private fun commit(apk: File) {
    if (!apk.isFile) throw IllegalArgumentException("APK not found: ${apk.path}")
    val installer = activity.packageManager.packageInstaller
    val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
    params.setAppPackageName(activity.packageName)
    params.setSize(apk.length())
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
    }
    val sessionId = installer.createSession(params)
    try {
      installer.openSession(sessionId).use { session ->
        apk.inputStream().use { input ->
          session.openWrite("neuron.apk", 0, apk.length()).use { output ->
            input.copyTo(output)
            session.fsync(output)
          }
        }
        val status = Intent(activity, InstallStatusReceiver::class.java).setAction(InstallStatusReceiver.ACTION)
        // MUTABLE: the system adds the session status to the intent (explicit intent, so allowed on Android 14).
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or
          (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
        val pending = PendingIntent.getBroadcast(activity, sessionId, status, flags)
        session.commit(pending.intentSender)
      }
    } catch (e: Exception) {
      installer.abandonSession(sessionId)
      throw e
    }
  }
}
