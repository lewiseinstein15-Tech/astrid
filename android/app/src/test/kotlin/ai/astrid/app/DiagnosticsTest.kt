package ai.astrid.app

import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * 0.1.6.1 diagnostics, unit-tested: the crash writer, the watchdog dump,
 * the exit-info reader, and the clipboard report. Everything must work on
 * a plain app context — no FFI involved.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class DiagnosticsTest {

    private val context get() = ApplicationProvider.getApplicationContext<android.content.Context>()

    @Before
    fun cleanDir() {
        Diagnostics.dir(context).listFiles()?.forEach { it.delete() }
    }

    @Test
    fun crashFileCarriesThreadNameAndTrace() {
        val boom = IllegalStateException("the composer froze")
        boom.stackTrace = arrayOf(StackTraceElement("ai.astrid.app.ui.ChatScreen", "Composer", "ChatScreen.kt", 88))
        val file = Diagnostics.writeCrashFile(context, Thread.currentThread(), boom)
        val text = file.readText()
        assertTrue(file.name.startsWith("crash-"))
        assertTrue(text.contains("CRASH "))
        val majorMinor = ai.astrid.app.BuildConfig.VERSION_NAME.split('.').take(2).joinToString(".")
        assertTrue("dump must name the running version $majorMinor", text.contains(majorMinor))
        assertTrue(text.contains("the composer froze"))
        assertTrue(text.contains("ChatScreen.kt:88"))
    }

    @Test
    fun watchdogDumpCarriesAllThreadStacks() {
        // A named thread to find in the dump (the real watchdog thread only
        // exists while MainActivity runs; this test drives the writer alone).
        val probe = Thread { Thread.sleep(10_000) }.apply {
            name = "astrid-watchdog"
            isDaemon = true
            start()
        }
        val file = Diagnostics.writeWatchdogFile(context)
        val text = file.readText()
        probe.interrupt()
        assertTrue(file.name.startsWith("watchdog-"))
        assertTrue(text.contains("WATCHDOG "))
        assertTrue(text.contains("main thread state:"))
        assertTrue(text.contains("--- astrid-watchdog ["))
        assertTrue(text.contains("    at "))
    }

    @Test
    fun lastProblemPrefersTheNewestRecord() {
        val empty = Diagnostics.lastProblem(context)
        assertTrue("expected an exit-info line, got: $empty", empty.startsWith("exit info:"))
        val crash = Diagnostics.writeCrashFile(context, Thread.currentThread(), RuntimeException("first"))
        Thread.sleep(5)
        val watch = Diagnostics.writeWatchdogFile(context)
        assertTrue(Diagnostics.lastProblemFile(context)!!.name == watch.name)
        assertTrue(Diagnostics.lastProblem(context).contains("WATCHDOG"))
        watch.delete()
        assertTrue(Diagnostics.lastProblem(context).contains("first"))
        crash.delete()
    }

    @Test
    fun exitInfoReportsSomethingHonest() {
        val lines = Diagnostics.exitInfo(context)
        assertTrue(lines.isNotEmpty())
        assertTrue(lines.first().startsWith("exit info:") || lines.first().startsWith("exit: "))
    }

    // ---- Phase 6: the 0.3.4 report must read as what it is ----------------

    @Test
    fun theExitReasonsInTheFieldReportAreExplainedAsNormal() {
        // Exactly what the 0.3.4 problem report showed.
        val reclaim = Diagnostics.explain(
            android.app.ApplicationExitInfo.REASON_OTHER,
            "[Process eclaim scene app launch] reclaim_process_start"
        )
        assertTrue(reclaim, reclaim.contains("reclaimed by the system"))
        assertTrue(reclaim, reclaim.contains("not a crash"))
        val swipe = Diagnostics.explain(
            android.app.ApplicationExitInfo.REASON_USER_REQUESTED, "[REMOVE TASK] remove task"
        )
        assertTrue(swipe, swipe.contains("swiped away"))
        val install = Diagnostics.explain(
            android.app.ApplicationExitInfo.REASON_PACKAGE_UPDATED,
            "stop ai.astrid.app due to installPackageLI"
        )
        assertTrue(install, install.contains("replaced by an install"))
        // A real fault still says so.
        val crash = Diagnostics.explain(android.app.ApplicationExitInfo.REASON_CRASH, "")
        assertTrue(crash, crash.contains("real problem"))
        assertTrue(Diagnostics.isFault(android.app.ApplicationExitInfo.REASON_CRASH))
        assertTrue(Diagnostics.isFault(android.app.ApplicationExitInfo.REASON_ANR))
        assertTrue(!Diagnostics.isFault(android.app.ApplicationExitInfo.REASON_USER_REQUESTED))
        assertTrue(!Diagnostics.isFault(android.app.ApplicationExitInfo.REASON_PACKAGE_UPDATED))
        assertTrue(!Diagnostics.isFault(android.app.ApplicationExitInfo.REASON_OTHER))
    }

    @Test
    fun verdictSaysNothingCrashedWhenNothingDid() {
        val line = Diagnostics.verdict(context)
        assertTrue("got: $line", line.startsWith("verdict: "))
        assertTrue("got: $line", !line.contains("were faults"))
    }

    // ---- the turn heartbeat ------------------------------------------------

    @Test
    fun aTurnThatDiesLeavesAMarkerTheReportNames() {
        Diagnostics.markTurnStart(context, "write the release notes")
        val marker = Diagnostics.interruptedTurn(context)
        assertTrue("marker missing", marker != null)
        assertTrue(marker!!.contains("write the release notes"))
        val report = Diagnostics.fullReport(context)
        assertTrue("got: $report", report.contains("turn in flight when the process died"))
        assertTrue("got: $report", report.contains("that turn did not finish"))
        // Reading the report must not consume the marker.
        assertTrue(Diagnostics.interruptedTurn(context) != null)
        // The chat consumes it, once.
        assertTrue(Diagnostics.takeInterruptedTurn(context) != null)
        assertTrue(Diagnostics.takeInterruptedTurn(context) == null)
        assertTrue(!report.contains("null"))
    }

    @Test
    fun theDeadTurnsRequestComesBackSoItCanBeRetried() {
        Diagnostics.markTurnStart(context, "summarise the build log")
        val marker = Diagnostics.interruptedTurn(context)!!
        assertTrue(Diagnostics.interruptedRequest(marker) == "summarise the build log")
        assertTrue(Diagnostics.interruptedRequest("version: 1") == null)
        Diagnostics.clearTurn(context)
    }

    @Test
    fun aTurnThatEndsLeavesNothingBehind() {
        Diagnostics.markTurnStart(context, "a turn that finishes")
        Diagnostics.clearTurn(context)
        assertTrue(Diagnostics.interruptedTurn(context) == null)
        assertTrue(!Diagnostics.fullReport(context).contains("turn in flight"))
    }

    @Test
    fun copyReportPutsTheFullReportOnTheClipboard() {
        Diagnostics.writeCrashFile(context, Thread.currentThread(), RuntimeException("boom"))
        val report = Diagnostics.copyReport(context)
        val cm = context.getSystemService(android.content.Context.CLIPBOARD_SERVICE)
                as android.content.ClipboardManager
        assertTrue(cm.primaryClip!!.getItemAt(0).text.toString() == report)
        assertTrue(report.contains("Astrid problem report"))
        assertTrue(report.contains("boom"))
    }
}
