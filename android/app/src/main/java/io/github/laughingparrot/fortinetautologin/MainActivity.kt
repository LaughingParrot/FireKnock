package io.github.laughingparrot.fortinetautologin

import android.Manifest
import android.app.NativeActivity
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.view.View
import android.view.WindowInsetsController
import java.lang.ref.WeakReference

/** The window. Slint draws everything in it. */
class MainActivity : NativeActivity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        open = WeakReference(this)
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, results: IntArray) {
        super.onRequestPermissionsResult(code, permissions, results)
        if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) Native.showService()
    }

    companion object {
        private var open = WeakReference<MainActivity>(null)

        /** Asked when automatic login starts, once the user knows what it is for. */
        fun askForNotifications() {
            val activity = open.get() ?: return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
            ) {
                activity.runOnUiThread { activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0) }
            }
        }

        fun colorBars(dark: Boolean) {
            val activity = open.get() ?: return
            activity.runOnUiThread {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    val light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
                    activity.window.insetsController?.setSystemBarsAppearance(if (dark) 0 else light, light)
                } else {
                    @Suppress("DEPRECATION")
                    activity.window.decorView.systemUiVisibility =
                        if (dark) 0 else View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
                }
            }
        }
    }
}
