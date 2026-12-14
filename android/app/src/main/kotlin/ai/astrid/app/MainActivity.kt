package ai.astrid.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import ai.astrid.app.ui.AstridApp
import ai.astrid.app.ui.AstridBoot
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.astrid_ffi.Bridge

/**
 * Process-wide bridge. The UI, the scheduler worker, and the tests all use
 * this one instance; the core (session turn loop + SQLite store) lives in
 * app-private storage behind it.
 */
object AstridBridge {
    @Volatile
    private var instance: Bridge? = null

    /** The process-wide bridge; null before the first [init]. */
    val bridge: Bridge
        get() = requireNotNull(instance) { "AstridBridge.init has not run yet" }

    fun isReady() = instance != null

    /** Test hook: forget the process-wide bridge so the next [init]
     *  rebuilds against the current files (the cold-start matrix needs
     *  this: each variant must go through a REAL attach, not a cached
     *  Bridge from a previous test). */
    fun resetForTests() {
        instance = null
    }

    /**
     * Attach the core. This opens SQLite, scans plugins and may handshake
     * with MCP servers, so callers must run it OFF the main thread
     * (MainActivity does it on Dispatchers.IO; TaskWorker already runs on a
     * worker thread). `instance` is published only after a successful
     * attach, so a failed attempt can be retried.
     */
    @Synchronized
    fun init(filesDir: java.io.File, context: android.content.Context? = null) {
        if (instance != null) return
        val bridge = Bridge.withCoreTimeout(
            dbPath = filesDir.resolve("astrid.db").absolutePath,
            dataDir = filesDir.resolve("core").absolutePath,
            firstTokenTimeoutSecs = 30uL,
        )
        instance = bridge
        // Hand the core a browser host before the first turn builds its tool
        // registry. The attach is lazy (no WebView until a browser_* call) and
        // never fatal: a device where the callback cannot be registered keeps
        // its 28 builtins and loses only the browser group. The tools
        // themselves stay off until Settings proves the engine on this device.
        if (context != null) {
            runCatching { ai.astrid.app.browser.BrowserRuntime.attach(bridge, context) }
        }
    }
}

class MainActivity : ComponentActivity() {
    override fun onStart() {
        super.onStart()
        ai.astrid.app.AppVisibility.visible = true
        ai.astrid.app.TurnNotifier.cancel(this)
    }

    override fun onStop() {
        ai.astrid.app.AppVisibility.visible = false
        super.onStop()
        // Issue #11: the field report's process outlived the user's swipe
        // by five minutes with the on-device model still resident, and lmkd
        // took it for memory. onTrimMemory is a courtesy the killer does not
        // always pay a cached process; onStop is the one signal we can rely
        // on. Nothing in the background needs the weights — TaskWorker only
        // writes audit rows — and the engine's own mutex makes a live turn
        // finish first. The next local turn pays the reload (~10 s); the
        // phone keeps its RAM.
        if (LocalModelMemoryPolicy.unloadOnUiHidden()) {
            releaseLocalModel("ui hidden")
        }
    }

    /**
     * Give the on-device weights back before the system decides to take
     * them. A phone model is 270 MB–1.1 GB resident; when another app needs
     * memory the low-memory killer ends this process, and the user sees a
     * dead phone rather than a slow reply. Unloading on our own terms
     * costs the next load (~10 s) and keeps the app alive.
     */
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (LocalModelMemoryPolicy.unloadOnTrim(level)) {
            releaseLocalModel(trimMemoryLevelName(level))
        }
    }

    /**
     * Hand the weights back from a daemon thread: the engine mutex is held
     * for a whole turn, so a turn in flight finishes first, then the weights
     * drop, and the next local turn reloads them. The drop is written to
     * Live trace — the next field report gets evidence, not archaeology.
     */
    private fun releaseLocalModel(reason: String) {
        Thread {
            runCatching {
                if (!AstridBridge.isReady()) return@runCatching
                if (AstridBridge.bridge.unloadLocalModel()) {
                    runCatching {
                        AstridBridge.bridge.appendEvent(
                            LocalModelMemoryPolicy.UNLOAD_EVENT,
                            reason,
                        )
                    }
                }
            }
        }.apply { isDaemon = true }.start()
    }

    /** The human-readable trim level for the Live-trace event. */
    private fun trimMemoryLevelName(level: Int): String = when (level) {
        android.content.ComponentCallbacks2.TRIM_MEMORY_COMPLETE -> "memory complete"
        android.content.ComponentCallbacks2.TRIM_MEMORY_MODERATE -> "memory moderate"
        android.content.ComponentCallbacks2.TRIM_MEMORY_BACKGROUND -> "memory background"
        android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN -> "ui hidden"
        android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL -> "running critical"
        android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> "running low"
        android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE -> "running moderate"
        else -> "memory level $level"
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // 0.1.6.1: record our own failures — the 0.1.6.0 rejection came back
        // with "hangs / ANR / crash" and no logcat to look at. Install the
        // handlers BEFORE the bridge so even an init failure is captured.
        Diagnostics.install(this)
        Diagnostics.startWatchdog(this)
        val filesDir = filesDir
        setContent {
            var bridge by remember { mutableStateOf<Bridge?>(null) }
            var error by remember { mutableStateOf<String?>(null) }
            var attempt by remember { mutableIntStateOf(0) }
            LaunchedEffect(attempt) {
                error = null
                bridge = null
                try {
                    withContext(Dispatchers.IO) { AstridBridge.init(filesDir, applicationContext) }
                    bridge = AstridBridge.bridge
                    // The connector's token lives sealed in the Keystore; the
                    // tools hold it in memory, so hand it over on every start.
                    withContext(Dispatchers.IO) { ai.astrid.app.github.GithubSession.inject(this@MainActivity) }
                } catch (t: Throwable) {
                    runCatching {
                        Diagnostics.writeCrashFile(
                            applicationContext,
                            Thread.currentThread(),
                            t,
                        )
                    }
                    error = t.message ?: t.javaClass.simpleName
                }
            }
            val ready = bridge
            if (ready != null) {
                AstridApp(bridge = ready)
            } else {
                AstridBoot(error = error, onRetry = { attempt++ })
            }
        }
    }

    override fun onPause() {
        super.onPause()
        // Background: a waiting approval must stay answerable — the
        // notification carries the same Deny/Approve buttons as the popup.
        // The lookup touches the bridge, so keep it off the main thread: a
        // long turn must not block here.
        Thread(
            { runCatching { ApprovalNotifier.maybeNotify(applicationContext) } },
            "astrid-approval-notify",
        ).start()
    }

    override fun onResume() {
        super.onResume()
        runCatching { ApprovalNotifier.cancel(this) }
    }
}
