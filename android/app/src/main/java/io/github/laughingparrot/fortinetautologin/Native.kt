package io.github.laughingparrot.fortinetautologin

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent

/** The bridge to the Rust code. Rust calls the functions that take two texts. */
object Native {
    const val ONGOING = "ongoing"
    const val ALERTS = "alerts"
    const val ONGOING_ID = 1
    private const val ALERT_ID = 2

    lateinit var app: Context

    /** Called when the watcher's status changes. */
    var onStatus: (String) -> Unit = {}

    init {
        System.loadLibrary("fortinet_android")
    }

    @JvmStatic external fun start(context: Context, dir: String, screens: Boolean)
    @JvmStatic external fun run(): String?
    @JvmStatic external fun wake(check: Boolean)
    @JvmStatic external fun network(wifi: Long, captive: Boolean, place: String?, vpn: String?)

    /** Returns null, or what went wrong. */
    private fun attempt(action: () -> Unit): String? =
        try { action(); null } catch (e: Exception) { e.message ?: e.javaClass.simpleName }

    @JvmStatic fun startService(a: String?, b: String?): String? = attempt {
        app.startForegroundService(Intent(app, WatchService::class.java))
    }

    @JvmStatic fun loadSecret(key: String?, b: String?): String? =
        try { Secrets.load(app, key!!)?.let { "=$it" } } catch (e: Exception) { "!" + (e.message ?: e.javaClass.simpleName) }

    @JvmStatic fun saveSecret(key: String?, password: String?): String? = attempt { Secrets.save(app, key!!, password!!) }

    @JvmStatic fun deleteSecret(key: String?, b: String?): String? = attempt { Secrets.delete(app, key!!) }

    @JvmStatic fun alert(title: String?, text: String?): String? = attempt {
        app.getSystemService(NotificationManager::class.java).notify(ALERT_ID, notification(ALERTS, title!!, text!!).setAutoCancel(true).build())
    }

    @JvmStatic fun status(text: String?, status: String?): String? = attempt {
        app.getSystemService(NotificationManager::class.java).notify(ONGOING_ID, ongoing(text!!))
        onStatus(status!!)
    }

    fun ongoing(text: String): Notification = notification(ONGOING, "Automatic login", text).setOngoing(true).build()

    private fun notification(channel: String, title: String, text: String): Notification.Builder {
        val open = PendingIntent.getActivity(app, 0, Intent(app, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(app, channel)
            .setSmallIcon(R.drawable.ic_wifi)
            .setColor(0xFFFF8FA3.toInt())
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setOnlyAlertOnce(channel == ONGOING)
    }
}
