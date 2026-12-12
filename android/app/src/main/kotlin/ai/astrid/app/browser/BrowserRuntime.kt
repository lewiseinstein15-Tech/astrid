package ai.astrid.app.browser

import android.content.Context
import android.os.Handler
import android.os.Looper
import uniffi.astrid_ffi.Bridge
import uniffi.astrid_ffi.BrowserAct
import uniffi.astrid_ffi.BrowserCapabilities
import uniffi.astrid_ffi.BrowserEval
import uniffi.astrid_ffi.BrowserFfiException
import uniffi.astrid_ffi.BrowserFrame
import uniffi.astrid_ffi.BrowserHostCallback
import uniffi.astrid_ffi.BrowserPage
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * The Android implementation of `astrid_core::browser::BrowserHost`.
 *
 * One WebView, one private display, one CDP session. Attaching is explicit and
 * idempotent; until it succeeds every browser call answers
 * `browser_unavailable` with the measured reason, which is what the TUI and a
 * locked-down device get.
 *
 * The callbacks below run on a Rust tool worker thread and block. The WebView
 * itself is created on the main thread, because that is the only thread it
 * accepts.
 */
object BrowserRuntime : BrowserHostCallback {
    @Volatile
    private var engine: BrowserEngine? = null

    @Volatile
    private var host: WebViewHost? = null

    /** Why the runtime is not available, measured rather than guessed. */
    @Volatile
    var lastError: String = ""
        private set

    /** The app context, kept for the lazy engine. Null until [attach]. */
    @Volatile
    private var appContext: Context? = null

    /**
     * Hand the bridge a host without starting a WebView. Boot must stay cheap:
     * the engine is created by [ensure] on the first call that needs it, and a
     * device that never browses never pays for one. An engine that fails to
     * start is recorded in [lastError] and answered per call.
     */
    fun attach(bridge: Bridge, context: Context): Boolean = try {
        appContext = context.applicationContext
        bridge.attachBrowserHost(this)
        true
    } catch (e: Throwable) {
        // A failed attach must cost the browser group, never the app: chat
        // runs on the 28 builtins and the row in Settings says why.
        lastError = "attach failed: ${e.javaClass.simpleName}: ${e.message}"
        false
    }

    fun ensure(context: Context): Boolean {
        engine?.let { return true }
        synchronized(this) {
            engine?.let { return true }
            var created: WebViewHost? = null
            var failure: String? = null
            onMain {
                try {
                    val h = WebViewHost(context)
                    h.start()
                    created = h
                } catch (e: Throwable) {
                    failure = "${e.javaClass.simpleName}: ${e.message}"
                }
            }
            val view = created
            if (view == null) {
                lastError = failure ?: "the WebView host could not start"
                return false
            }
            val fresh = BrowserEngine(LocalSocketTransport(), LocalSocketTransport.endpointFor())
            val caps = runCatching { fresh.probe() }.getOrElse {
                lastError = "devtools probe failed: ${it.message}"
                onMain { view.close() }
                return false
            }
            if (!caps.cdp) {
                lastError = caps.notes.firstOrNull() ?: "the devtools endpoint did not answer"
                onMain { view.close() }
                return false
            }
            host = view
            engine = fresh
            lastError = ""
            return true
        }
    }

    fun shutdown() {
        synchronized(this) {
            runCatching { engine?.close() }
            engine = null
            val view = host
            host = null
            if (view != null) onMain { view.close() }
        }
    }

    override fun open(session: String, url: String, waitMs: ULong): BrowserPage {
        val e = require()
        return guard("open") {
            val page = e.open(url, waitMs.toLong())
            BrowserPage(
                url = page.url,
                title = page.title,
                text = page.text,
                elements = page.elements.coerceAtLeast(0).toUInt(),
                framePng = null,
                controlPlane = "cdp",
                settled = page.settled,
                elapsedMs = page.elapsedMs.coerceAtLeast(0).toULong(),
            )
        }
    }

    override fun observe(session: String): BrowserPage {
        val e = require()
        return guard("observe") {
            val page = e.observe()
            BrowserPage(
                url = page.url,
                title = page.title,
                text = page.text,
                elements = page.elements.coerceAtLeast(0).toUInt(),
                framePng = null,
                controlPlane = "cdp",
                settled = page.settled,
                elapsedMs = page.elapsedMs.coerceAtLeast(0).toULong(),
            )
        }
    }

    override fun close(session: String) {
        val e = require()
        guard("close") {
            e.close()
            val view = host
            if (view != null) onMain { view.clear() }
        }
    }

    override fun evaluate(session: String, script: String): BrowserEval {
        val e = require()
        return guard("evaluate") {
            val started = System.currentTimeMillis()
            val value = e.evaluate(script)
            BrowserEval(value = value, elapsedMs = (System.currentTimeMillis() - started).toULong())
        }
    }

    override fun click(session: String, x: Double, y: Double): BrowserAct {
        val e = require()
        return guard("click") {
            val act = e.click(x, y)
            BrowserAct(effect = act.effect, url = act.url, title = act.title)
        }
    }

    override fun screenshot(session: String): BrowserFrame {
        val e = require()
        return guard("screenshot") {
            val shot = e.screenshot()
            BrowserFrame(png = shot.png, width = shot.width.toUInt(), height = shot.height.toUInt())
        }
    }

    override fun probe(): BrowserCapabilities {
        val e = require()
        return guard("probe") {
            val caps = e.probe()
            BrowserCapabilities(
                cdp = caps.cdp,
                controlPlane = "cdp",
                webviewVersion = caps.version,
                domains = caps.domains,
                notes = caps.notes,
            )
        }
    }

    /** The engine, starting it on first use. */
    private fun require(): BrowserEngine {
        val ctx = appContext
            ?: throw BrowserFfiException.Unavailable("no browser runtime is attached")
        if (!ensure(ctx)) {
            throw BrowserFfiException.Unavailable(
                lastError.ifEmpty { "no browser runtime is attached" }
            )
        }
        return engine ?: throw BrowserFfiException.Unavailable(
            lastError.ifEmpty { "no browser runtime is attached" }
        )
    }

    private inline fun <T> guard(op: String, block: () -> T): T = try {
        block()
    } catch (e: BrowserFfiException) {
        throw e
    } catch (e: CdpTimeoutException) {
        throw BrowserFfiException.Timeout(op, e.ms.toULong())
    } catch (e: CdpException) {
        throw BrowserFfiException.Protocol("${e.message}")
    } catch (e: java.io.IOException) {
        throw BrowserFfiException.Navigation("${e.message}")
    } catch (e: Throwable) {
        throw BrowserFfiException.Protocol("$op: ${e.javaClass.simpleName}: ${e.message}")
    }

    /** Run on the main thread and wait; the WebView only exists there. */
    private fun onMain(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            block()
            return
        }
        val done = CountDownLatch(1)
        Handler(Looper.getMainLooper()).post {
            try {
                block()
            } finally {
                done.countDown()
            }
        }
        done.await(20, TimeUnit.SECONDS)
    }
}
