package ai.astrid.app

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * 0.1.6.1 diagnostics — SEE CRASHES WITHOUT ADB.
 *
 * The 0.1.6.0 rejection arrived with "it hangs, stops responding, and
 * crashes" and no logcat (the user has no adb). From now on the app records
 * its own failures:
 *
 *  - [install]      uncaught exceptions → `diagnostics/crash-<ts>.txt`
 *  - [startWatchdog] UI thread blocked > 3 s → `diagnostics/watchdog-<ts>.txt`
 *                    with EVERY thread's stack (the ANR evidence)
 *  - [exitInfo]      ApplicationExitInfo: why the PREVIOUS process died
 *                    (crash / ANR / native crash / low memory)
 *  - [lastProblem]   newest record, shown in Settings > About
 *  - [copyReport]    one-tap copy of the whole report for pasting into chat
 *
 * Everything here is plain Kotlin — no FFI, no permissions, app-private
 * storage only.
 */
object Diagnostics {

    private const val DIR = "diagnostics"
    private const val WATCHDOG_THRESHOLD_BEATS = 3 // 3 × 1 s beats = 3 s block
    private const val WATCHDOG_MIN_INTERVAL_MS = 30_000L

    private val stamp = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US)

    fun dir(context: Context): File =
        context.filesDir.resolve(DIR).apply { mkdirs() }

    // ------------------------------------------------------------------
    // Crash handler
    // ------------------------------------------------------------------

    /**
     * Wrap the default uncaught-exception handler: the trace lands in a
     * file BEFORE the system's own handling (so the process still dies the
     * normal way and ApplicationExitInfo records the crash).
     */
    fun install(context: Context) {
        val appContext = context.applicationContext
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            runCatching { writeCrashFile(appContext, thread, throwable) }
            previous?.uncaughtException(thread, throwable)
        }
    }

    fun writeCrashFile(context: Context, thread: Thread, throwable: Throwable): File {
        val body = StringBuilder()
        body.append("CRASH ").append(stamp.format(Date())).append('\n')
        body.append("version: ").append(version(context)).append('\n')
        body.append("thread: ").append(thread.name).append('\n')
        body.append("trace:\n").append(stackOf(throwable))
        return writeRecord(context, "crash", body.toString())
    }

    // ------------------------------------------------------------------
    // Main-thread watchdog
    // ------------------------------------------------------------------

    /**
     * A daemon thread "beats" the main thread once a second by posting a
     * marker; if 3 consecutive beats go unanswered the UI thread has been
     * blocked for ~3 s and every thread's stack is dumped to a file. Dumps
     * are rate-limited so one long hang produces a few files, not thousands.
     */
    fun startWatchdog(context: Context) {
        val appContext = context.applicationContext
        val main = Handler(Looper.getMainLooper())
        val missed = intArrayOf(0)
        val lastDump = longArrayOf(0L)
        val beat = Runnable { missed[0] = 0 }
        Thread {
            while (true) {
                try {
                    main.post(beat)
                    Thread.sleep(1_000)
                    if (Looper.getMainLooper().thread.state == Thread.State.TERMINATED) return@Thread
                    if (missed[0] >= WATCHDOG_THRESHOLD_BEATS) {
                        missed[0] = 0
                        val now = System.currentTimeMillis()
                        if (now - lastDump[0] >= WATCHDOG_MIN_INTERVAL_MS) {
                            lastDump[0] = now
                            runCatching { writeWatchdogFile(appContext) }
                        }
                    } else {
                        missed[0]++
                    }
                } catch (_: InterruptedException) {
                    return@Thread
                } catch (_: Throwable) {
                    // The watchdog must never be the crash.
                }
            }
        }.apply {
            name = "astrid-watchdog"
            isDaemon = true
            start()
        }
    }

    fun writeWatchdogFile(context: Context): File {
        val body = StringBuilder()
        body.append("WATCHDOG ").append(stamp.format(Date())).append('\n')
        body.append("version: ").append(version(context)).append('\n')
        body.append("main thread state: ")
            .append(Looper.getMainLooper().thread.state).append('\n')
        body.append("all thread stacks:\n")
        Thread.getAllStackTraces().forEach { (thread, frames) ->
            body.append("\n--- ").append(thread.name)
                .append(" [").append(thread.state).append("]\n")
            frames.forEach { body.append("    at ").append(it).append('\n') }
        }
        return writeRecord(context, "watchdog", body.toString())
    }

    // ------------------------------------------------------------------
    // ApplicationExitInfo — why did the LAST process die?
    // ------------------------------------------------------------------

    /** One line per recorded exit, newest first (API 30+; empty below it). */
    fun exitInfo(context: Context): List<String> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return listOf("exit info: needs Android 11+, this device is API ${Build.VERSION.SDK_INT}")
        }
        return runCatching {
            val am = context.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager
            val exits = am.getHistoricalProcessExitReasons(context.packageName, 0, 5)
            if (exits.isEmpty()) {
                listOf("exit info: no previous exit recorded yet")
            } else {
                exits.map { e ->
                    val when0 = stamp.format(Date(e.timestamp))
                    val desc = e.description ?: ""
                    val extra = if (desc.isEmpty()) "" else " — $desc"
                    "exit: ${reasonName(e.reason)} at $when0$extra"
                }
            }
        }.getOrElse { listOf("exit info: unavailable (${it.message})") }
    }

    private fun reasonName(reason: Int): String = when (reason) {
        ApplicationExitInfo.REASON_CRASH -> "CRASH (uncaught exception)"
        ApplicationExitInfo.REASON_CRASH_NATIVE -> "NATIVE CRASH"
        ApplicationExitInfo.REASON_ANR -> "ANR (app not responding)"
        ApplicationExitInfo.REASON_LOW_MEMORY -> "LOW MEMORY"
        ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "EXCESSIVE RESOURCE USAGE"
        ApplicationExitInfo.REASON_USER_REQUESTED -> "USER REQUESTED"
        ApplicationExitInfo.REASON_SIGNALED -> "SIGNALED"
        ApplicationExitInfo.REASON_PACKAGE_UPDATED -> "PACKAGE UPDATED (the installer replaced this build)"
        ApplicationExitInfo.REASON_OTHER -> "OTHER"
        else -> "REASON_$reason"
    }

    // ------------------------------------------------------------------
    // The report: last problem + exit info, one string for the About screen
    // ------------------------------------------------------------------

    /** Newest diagnostics record (crash or watchdog), or null. Sorted by
     *  NAME — the names carry epoch-millis, which is deterministic and
     *  immune to coarse lastModified timestamps on some filesystems. */
    fun lastProblemFile(context: Context): File? =
        dir(context).listFiles()
            ?.filter { it.name.startsWith("crash-") || it.name.startsWith("watchdog-") }
            ?.maxByOrNull { it.name }

    /** The LAST PROBLEM summary: headline, the exception line, and the
     *  first stack frames. */
    fun lastProblem(context: Context): String {
        val file = lastProblemFile(context)
        if (file != null) {
            val lines = file.readLines()
            val head = lines.take(2).joinToString(" · ")
            val traceIdx = lines.indexOfFirst { it.trimEnd() == "trace:" }
            val exceptionLine = if (traceIdx in lines.indices && traceIdx + 1 < lines.size) {
                listOf(lines[traceIdx + 1])
            } else {
                emptyList()
            }
            val frames = lines.filter { it.trimStart().startsWith("at ") }.take(6)
            val parts = exceptionLine + frames
            return head + (if (parts.isNotEmpty()) "\n" + parts.joinToString("\n") else "")
        }
        return exitInfo(context).firstOrNull() ?: "no problem recorded"
    }

    /** The full report: header + exit info + the newest record in full. */
    fun fullReport(context: Context): String {
        val body = StringBuilder()
        body.append("Astrid problem report ").append(stamp.format(Date())).append('\n')
        body.append("version: ").append(version(context)).append('\n')
        exitInfo(context).forEach { body.append(it).append('\n') }
        lastProblemFile(context)?.let {
            body.append("\n--- newest record: ").append(it.name).append(" ---\n")
            body.append(it.readText())
        } ?: body.append("\nno crash or watchdog record yet\n")
        return body.toString()
    }

    /** Copy the full report to the clipboard. Returns the report copied. */
    fun copyReport(context: Context): String {
        val report = fullReport(context)
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("Astrid problem report", report))
        return report
    }

    // ------------------------------------------------------------------
    // internals
    // ------------------------------------------------------------------

    private fun writeRecord(context: Context, kind: String, body: String): File {
        val file = dir(context).resolve("$kind-${System.currentTimeMillis()}.txt")
        file.writeText(body)
        return file
    }

    private fun version(context: Context): String = runCatching {
        context.packageManager
            .getPackageInfo(context.packageName, 0).let {
                "${it.versionName} (${it.longVersionCode})"
            }
    }.getOrDefault("unknown")

    private fun stackOf(t: Throwable): String {
        val sw = StringWriter()
        t.printStackTrace(PrintWriter(sw))
        return sw.toString()
    }
}
