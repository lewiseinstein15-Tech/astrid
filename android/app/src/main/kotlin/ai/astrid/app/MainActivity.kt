package ai.astrid.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import ai.astrid.app.ui.AstridApp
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

    fun init(filesDir: java.io.File) {
        if (instance != null) return
        // The event log + chat store live in app-private storage; the paths
        // are handed to Rust, which owns the SQLite connection and the turn
        // loop. Every process start logs a core.boot event.
        instance = Bridge.withCoreTimeout(
            dbPath = filesDir.resolve("astrid.db").absolutePath,
            dataDir = filesDir.resolve("core").absolutePath,
            firstTokenTimeoutSecs = 30uL,
        )
    }
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // 0.1.6.1: record our own failures — the 0.1.6.0 rejection came back
        // with "hangs / ANR / crash" and no logcat to look at. Install the
        // handlers BEFORE the bridge so even an init failure is captured.
        Diagnostics.install(this)
        Diagnostics.startWatchdog(this)
        AstridBridge.init(filesDir)
        setContent {
            AstridApp(bridge = AstridBridge.bridge)
        }
    }

    override fun onPause() {
        super.onPause()
        // Background: a waiting approval must stay answerable — the
        // notification carries the same Deny/Approve buttons as the popup.
        runCatching { ApprovalNotifier.maybeNotify(this) }
    }

    override fun onResume() {
        super.onResume()
        runCatching { ApprovalNotifier.cancel(this) }
    }
}
