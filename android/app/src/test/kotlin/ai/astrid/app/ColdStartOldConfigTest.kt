package ai.astrid.app

import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The 0.1.6.1 cold-start matrix: the app must START with whatever a 0.1.5
 * install left behind in filesDir/core/config.toml — a 0.1.5-era file (no
 * [mcp] section), an EMPTY file, and a GARBAGE file. The rejected 0.1.6.0
 * made attach_core read this file for the first time; the upgrade crash the
 * user hit is hypothesized to live exactly here, so every variant is now a
 * pinned test. No crash record may be written by a cold start.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ColdStartOldConfigTest {

    private val context get() = ApplicationProvider.getApplicationContext<android.content.Context>()

    /** A plausible 0.1.5-era config.toml: no [mcp] section at all. */
    private val configFrom015 = """
        data_dir = "core"
        permissions = "auto"
        max_turn_steps = 8
        agent_name = "Astrid"

        [tui]
        theme = "midnight"
    """.trimIndent()

    private fun preseed(content: String?) {
        val coreDir = File(context.filesDir, "core").apply { mkdirs() }
        val config = File(coreDir, "config.toml")
        if (content == null) config.delete() else config.writeText(content)
        // Every variant is a COLD start: a database left open by the previous
        // variant's core (the singleton is reset, not shut down) made the next
        // attach wait on its lock until the 30 s timeout.
        listOf("astrid.db", "astrid.db-wal", "astrid.db-shm")
            .forEach { File(context.filesDir, it).delete() }
        Diagnostics.dir(context).listFiles()?.forEach { it.delete() }
        AstridBridge.resetForTests()
    }

    private fun launchAndAssert() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            // The attach runs in a LaunchedEffect on Dispatchers.IO: it is
            // fast, but not instant, and a loaded machine loses the race.
            // Idle the main looper until the bridge publishes itself.
            val deadline = System.currentTimeMillis() + 30_000
            while (!AstridBridge.isReady() && System.currentTimeMillis() < deadline) {
                scenario.onActivity { activity -> assertNotNull(activity) }
                Thread.sleep(20)
            }
            assertTrue("the bridge must be ready after a cold start", AstridBridge.isReady())
        }
        val crashes = Diagnostics.dir(context).listFiles()
            ?.filter { it.name.startsWith("crash-") } ?: emptyList()
        assertTrue(
            "a cold start must not produce a crash record, found: ${crashes.map { it.name }}",
            crashes.isEmpty(),
        )
    }

    @Test
    fun startsWithAConfigFileFrom015() {
        preseed(configFrom015)
        launchAndAssert()
    }

    @Test
    fun startsWithAnEmptyConfigFile() {
        preseed("")
        launchAndAssert()
    }

    @Test
    fun startsWithAGarbageConfigFile() {
        preseed("this is [ not toml ===")
        launchAndAssert()
    }

    @Test
    fun startsWithNoConfigFileAtAll() {
        preseed(null)
        launchAndAssert()
    }
}
