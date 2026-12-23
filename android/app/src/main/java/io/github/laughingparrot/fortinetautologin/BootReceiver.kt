package io.github.laughingparrot.fortinetautologin

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import java.io.File

/** Starts the watcher with the phone, and after an update, if the user chose that. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (File(context.filesDir, "autostart").exists()) Native.startService(null, null)
    }
}
