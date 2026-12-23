package io.github.laughingparrot.fortinetautologin

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager

/** Runs first in both processes: the one with the screens and the watcher's. */
class App : Application() {
    override fun onCreate() {
        super.onCreate()
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(Native.ONGOING, "Automatic login is on", NotificationManager.IMPORTANCE_LOW)
                .apply { description = "Android requires this while the app keeps you logged in." }
        )
        manager.createNotificationChannel(
            NotificationChannel(Native.ALERTS, "Logins and problems", NotificationManager.IMPORTANCE_DEFAULT)
        )
        Native.app = this
        Native.start(this, filesDir.path, !getProcessName().endsWith(":watcher"))
        Networks(this).watch()
    }
}
