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
        val screens = !getProcessName().endsWith(":watcher")
        Native.start(this, filesDir.path, screens)
        Crashes.watch(getProcessName())
        // One process is enough, or both would report the same crash.
        if (screens) runCatching { Crashes.collect(this) }
        Networks(this).watch()
    }
}
