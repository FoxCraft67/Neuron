package dev.neuron.apkinstaller

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log
import android.widget.Toast

/** Status of the install session committed by [ApkInstallerPlugin]. */
class InstallStatusReceiver : BroadcastReceiver() {
  companion object {
    const val ACTION = "dev.neuron.apkinstaller.INSTALL_STATUS"
    private const val TAG = "apk-installer"
  }

  override fun onReceive(context: Context, intent: Intent) {
    val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
    when (status) {
      // Android wants the user to confirm: show its "Update this app?" dialog (the app is in the foreground).
      PackageInstaller.STATUS_PENDING_USER_ACTION -> {
        val confirm: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
          intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        } else {
          @Suppress("DEPRECATION")
          intent.getParcelableExtra(Intent.EXTRA_INTENT)
        }
        if (confirm == null) {
          Log.w(TAG, "pending user action without a confirmation intent")
          return
        }
        confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
          context.startActivity(confirm)
        } catch (e: Exception) {
          Log.w(TAG, "could not show the install confirmation", e)
          Toast.makeText(context, R.string.neuron_update_confirm_failed, Toast.LENGTH_LONG).show()
        }
      }
      PackageInstaller.STATUS_SUCCESS -> Log.i(TAG, "update installed")
      // The user said no: nothing to report.
      PackageInstaller.STATUS_FAILURE_ABORTED -> Log.i(TAG, "update cancelled")
      else -> {
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        Log.w(TAG, "update failed: status $status, $message")
        val text = context.getString(R.string.neuron_update_failed) + (message?.let { "\n$it" } ?: "")
        Toast.makeText(context, text, Toast.LENGTH_LONG).show()
      }
    }
  }
}
