package io.github.laughingparrot.fortinetautologin

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri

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
    /** Writes a crash file. `time` is in Unix seconds. */
    @JvmStatic external fun crash(kind: String, program: String, time: Long, message: String, place: String, trace: String)
    @JvmStatic external fun note(text: String)
    @JvmStatic external fun network(wifi: Long, captive: Boolean, place: String?, vpn: String?)

    /** Returns null, or what went wrong. */
    private fun attempt(action: () -> Unit): String? =
        try { action(); null } catch (e: Exception) { e.message ?: e.javaClass.simpleName }

    @JvmStatic fun startService(a: String?, b: String?): String? = showService() ?: attempt { MainActivity.askForNotifications() }

    /** Starts the service, or shows its notification again if it's running. */
    fun showService(): String? = attempt { app.startForegroundService(Intent(app, WatchService::class.java)) }

    /** Only web pages, so nothing can start another kind of app through this. */
    @JvmStatic fun openLink(link: String?, b: String?): String? = attempt {
        val page = Uri.parse(link)
        require(page.scheme == "https") { "not a web page" }
        app.startActivity(Intent(Intent.ACTION_VIEW, page).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    /** Dark bars need light icons. */
    @JvmStatic fun colorBars(dark: String?, b: String?): String? = attempt { MainActivity.colorBars(dark == "true") }

    @JvmStatic fun loadSecret(key: String?, b: String?): String? =
        try { Secrets.load(app, key!!)?.let { "=$it" } } catch (e: Exception) { "!" + (e.message ?: e.javaClass.simpleName) }

    @JvmStatic fun saveSecret(key: String?, password: String?): String? = attempt { Secrets.save(app, key!!, password!!) }

    @JvmStatic fun deleteSecret(key: String?, b: String?): String? = attempt { Secrets.delete(app, key!!) }

    @JvmStatic fun alert(title: String?, text: String?): String? = attempt {
        app.getSystemService(NotificationManager::class.java).notify(ALERT_ID, notification(ALERTS, title!!, text!!).setAutoCancel(true).build())
    }

    @JvmStatic fun status(text: String?, status: String?): String? = attempt {
        said = text!!
        showOngoing()
        onStatus(status!!)
    }

    @Volatile private var said = "Starting"

    fun showOngoing() = app.getSystemService(NotificationManager::class.java).notify(ONGOING_ID, ongoing())

    fun ongoing(): Notification = notification(ONGOING, "Automatic login", said).setOngoing(true).build()

    private fun notification(channel: String, title: String, text: String): Notification.Builder {
        val open = PendingIntent.getActivity(app, 0, Intent(app, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(app, channel)
            .setSmallIcon(R.drawable.ic_wifi)
            .setColor(0xFFF04E23.toInt())
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setOnlyAlertOnce(channel == ONGOING)
    }
}
