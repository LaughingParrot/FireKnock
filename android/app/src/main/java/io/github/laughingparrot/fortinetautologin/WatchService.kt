package io.github.laughingparrot.fortinetautologin

import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import kotlin.concurrent.thread

/** Keeps the watcher running, with the notification Android requires. */
class WatchService : Service() {
    private var watcher: Thread? = null

    /** The watcher's clock stops while the phone sleeps, so check when it wakes. */
    private val screenOn = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = Native.wake(true)
    }

    override fun onCreate() {
        super.onCreate()
        registerReceiver(screenOn, IntentFilter(Intent.ACTION_SCREEN_ON))
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (watcher?.isAlive == true) {
            Native.wake(false)
            // Android drops it if it was shown before the user allowed notifications.
            Native.showOngoing()
            return START_STICKY
        }
        val notification = Native.ongoing()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(Native.ONGOING_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(Native.ONGOING_ID, notification)
        }
        watcher = thread(name = "watcher") {
            Native.run()?.let { Native.alert("Automatic login stopped", it) }
            stopSelf()
        }
        return START_STICKY
    }

    override fun onDestroy() {
        unregisterReceiver(screenOn)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
