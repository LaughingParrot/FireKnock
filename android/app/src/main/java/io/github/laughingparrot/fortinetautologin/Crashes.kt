package io.github.laughingparrot.fortinetautologin

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import java.io.File
import kotlin.system.exitProcess

/** Passes on crashes that the Rust code can't see: in Java, and in system code. */
object Crashes {
    private const val MOST = 6000

    private fun program(process: String) = if (process.endsWith(":watcher")) "watcher" else "window"

    fun watch(process: String) {
        val usual = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, e ->
            try {
                val place = e.stackTrace.firstOrNull()?.toString() ?: ""
                Native.crash("panic", program(process), System.currentTimeMillis() / 1000, e.toString(), place, e.stackTraceToString().take(MOST))
            } catch (_: Throwable) {
                // The first crash matters more.
            }
            usual?.uncaughtException(thread, e) ?: exitProcess(1)
        }
    }

    /** Android remembers why each process ended. Looks at those since the last start. */
    fun collect(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val seen = File(context.filesDir, "exits-seen")
        val last = runCatching { seen.readText().toLong() }.getOrDefault(0)
        val ends = context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 10)
        for (end in ends.filter { it.timestamp > last }.sortedBy { it.timestamp }) {
            val program = program(end.processName)
            val about = end.description ?: ""
            when (end.reason) {
                ApplicationExitInfo.REASON_CRASH_NATIVE ->
                    Native.crash("fault", program, end.timestamp / 1000, "stopped by Android: $about (signal ${end.status})", "signal ${end.status}", "")
                ApplicationExitInfo.REASON_ANR -> {
                    val trace = runCatching { end.traceInputStream?.bufferedReader()?.use { r -> r.readText().take(MOST) } }.getOrNull() ?: ""
                    Native.crash("freeze", program, end.timestamp / 1000, about, "not responding", trace)
                }
                ApplicationExitInfo.REASON_LOW_MEMORY -> Native.note("Android closed the $program to free memory")
                ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> Native.note("Android closed the $program for using too much: $about")
                ApplicationExitInfo.REASON_USER_REQUESTED, ApplicationExitInfo.REASON_USER_STOPPED -> Native.note("the $program was closed from Android's settings or an update")
            }
        }
        ends.maxOfOrNull { it.timestamp }?.let { seen.writeText(it.toString()) }
    }
}
