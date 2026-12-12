package ai.astrid.app.browser

import org.json.JSONObject

/**
 * The P0 engine: navigate, read, click, capture, probe — over one CDP session.
 *
 * Deliberately small. It enables no domain (`Runtime.enable` is the deepest
 * automation tell and sites reload forever when they see it), so everything is
 * done with `Runtime.evaluate` and `Page.navigate` only. Settling is a poll of
 * `document.readyState` plus a quiet window on the body text, because the P0
 * session ignores events.
 */
class BrowserEngine(
    private val transport: CdpTransport,
    private val endpoint: String,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    data class Page(
        val url: String,
        val title: String,
        val text: String,
        val elements: Int,
        val settled: Boolean,
        val elapsedMs: Long,
    )

    data class Act(val effect: String, val url: String, val title: String)

    data class Shot(val png: ByteArray, val width: Int, val height: Int)

    data class Capabilities(
        val cdp: Boolean,
        val version: String,
        val domains: List<String>,
        val notes: List<String>,
    )

    private var session: CdpSession? = null

    private fun session(timeoutMs: Long): CdpSession {
        val existing = session
        if (existing != null) return existing
        val fresh = CdpSession(transport, endpoint)
        fresh.connect(timeoutMs)
        session = fresh
        return fresh
    }

    fun open(url: String, waitMs: Long): Page {
        val started = clock()
        val cdp = session(CONNECT_MS)
        val nav = cdp.call("Page.navigate", JSONObject().put("url", url), NAVIGATE_MS)
        val errorText = nav.optString("errorText")
        if (errorText.isNotEmpty()) {
            throw java.io.IOException("navigation failed: $errorText")
        }
        val settled = settle(cdp, waitMs)
        val state = readState(cdp)
        return Page(
            url = state.optString("url"),
            title = state.optString("title"),
            text = state.optString("text"),
            elements = state.optInt("elements"),
            settled = settled,
            elapsedMs = clock() - started,
        )
    }

    /**
     * Read the page that is already open, without navigating. A repeat
     * observe must not reload: a reload can resubmit a form.
     */
    fun observe(): Page {
        val started = clock()
        val cdp = session(CONNECT_MS)
        val state = readState(cdp)
        return Page(
            url = state.optString("url"),
            title = state.optString("title"),
            text = state.optString("text"),
            elements = state.optInt("elements"),
            settled = true,
            elapsedMs = clock() - started,
        )
    }

    fun evaluate(script: String, timeoutMs: Long = EVAL_MS): String {
        val cdp = session(CONNECT_MS)
        return evaluateRaw(cdp, script, timeoutMs)
    }

    fun click(x: Double, y: Double): Act {
        val cdp = session(CONNECT_MS)
        val before = readState(cdp)
        dispatchClick(cdp, x, y)
        // Give the page a moment to react, then read the difference. The
        // verdict is honest: an unchanged page is `no_effect`.
        Thread.sleep(CLICK_SETTLE_MS)
        val after = readState(cdp)
        val effect = when {
            after.optString("url") != before.optString("url") -> "navigated"
            after.optString("text") != before.optString("text") -> "changed"
            after.optString("title") != before.optString("title") -> "changed"
            else -> "no_effect"
        }
        return Act(effect, after.optString("url"), after.optString("title"))
    }

    fun screenshot(): Shot {
        val cdp = session(CONNECT_MS)
        val result = cdp.call(
            "Page.captureScreenshot",
            JSONObject().put("format", "png").put("fromSurface", true),
            SHOT_MS,
        )
        val data = result.optString("data")
        if (data.isEmpty()) throw java.io.IOException("screenshot returned no data")
        val png = android.util.Base64.decode(data, android.util.Base64.DEFAULT)
        val size = cdp.call(
            "Runtime.evaluate",
            JSONObject()
                .put("expression", "({w: innerWidth, h: innerHeight})")
                .put("returnByValue", true),
            EVAL_MS,
        ).optJSONObject("result")?.optJSONObject("value")
        return Shot(png, size?.optInt("w") ?: 0, size?.optInt("h") ?: 0)
    }

    /**
     * What this WebView can actually do. Each domain is tried with a harmless
     * command and the answer is recorded; nothing is assumed.
     */
    fun probe(): Capabilities {
        val notes = ArrayList<String>()
        val version = runCatching {
            CdpSession.httpGet(transport, endpoint, "/json/version", CONNECT_MS)
        }.mapCatching { JSONObject(it).optString("Browser") }
            .getOrElse {
                notes.add("devtools endpoint not reachable: ${it.message}")
                return Capabilities(false, "", emptyList(), notes)
            }
        val cdp = session(CONNECT_MS)
        val domains = ArrayList<String>()
        fun tryDomain(name: String, method: String, params: JSONObject = JSONObject()) {
            runCatching { cdp.call(method, params, 3_000) }
                .onSuccess { domains.add(name) }
                .onFailure { notes.add("$name: ${it.message}") }
        }
        tryDomain("Page", "Page.getNavigationHistory")
        tryDomain("Runtime", "Runtime.evaluate", JSONObject().put("expression", "1"))
        tryDomain(
            "Input",
            "Input.dispatchMouseEvent",
            JSONObject().put("type", "mouseMoved").put("x", 0).put("y", 0),
        )
        tryDomain(
            "Emulation",
            "Emulation.setDeviceMetricsOverride",
            JSONObject()
                .put("width", 412)
                .put("height", 915)
                .put("deviceScaleFactor", 2.625)
                .put("mobile", true),
        )
        runCatching { cdp.call("Emulation.clearDeviceMetricsOverride", JSONObject(), 3_000) }
            .onFailure { notes.add("Emulation could not be cleared: ${it.message}") }
        tryDomain("Screenshot", "Page.captureScreenshot", JSONObject().put("format", "png"))
        tryDomain("Accessibility", "Accessibility.getFullAXTree")
        // Fetch is the one domain I do not assume on WebView; enabling it and
        // disabling it immediately answers whether request interception exists.
        runCatching {
            cdp.call("Fetch.enable", JSONObject(), 3_000)
            cdp.call("Fetch.disable", JSONObject(), 3_000)
        }.onSuccess { domains.add("Fetch") }
            .onFailure { notes.add("Fetch: ${it.message}") }
        return Capabilities(true, version, domains, notes)
    }

    fun close() {
        runCatching { session?.close() }
        session = null
    }

    // ---- internals ------------------------------------------------------

    private fun readState(cdp: CdpSession): JSONObject {
        val script = """
            (() => {
              const body = document.body;
              const text = body ? body.innerText : '';
              return {
                url: location.href,
                title: document.title,
                text: text.slice(0, $TEXT_CAP),
                elements: document.querySelectorAll(
                  'a[href],button,input,select,textarea,[role=button],[role=link],[contenteditable=true]'
                ).length
              };
            })()
        """.trimIndent()
        val raw = evaluateRaw(cdp, script, EVAL_MS)
        return runCatching { JSONObject(raw) }.getOrElse {
            JSONObject().put("url", "").put("title", "").put("text", "").put("elements", 0)
        }
    }

    private fun evaluateRaw(cdp: CdpSession, script: String, timeoutMs: Long): String {
        val result = cdp.call(
            "Runtime.evaluate",
            JSONObject()
                .put("expression", script)
                .put("returnByValue", true)
                .put("awaitPromise", true),
            timeoutMs,
        )
        if (result.has("exceptionDetails")) {
            val ex = result.optJSONObject("exceptionDetails")
            throw java.io.IOException("script failed: ${ex?.optString("text") ?: "exception"}")
        }
        val value = result.optJSONObject("result")?.opt("value")
        return when (value) {
            null, JSONObject.NULL -> "null"
            is String -> value
            else -> value.toString()
        }
    }

    private fun dispatchClick(cdp: CdpSession, x: Double, y: Double) {
        val base = JSONObject()
            .put("x", x)
            .put("y", y)
            .put("button", "left")
            .put("buttons", 1)
            .put("clickCount", 1)
        cdp.call("Input.dispatchMouseEvent", JSONObject(base.toString()).put("type", "mouseMoved").put("buttons", 0), INPUT_MS)
        cdp.call("Input.dispatchMouseEvent", JSONObject(base.toString()).put("type", "mousePressed"), INPUT_MS)
        cdp.call("Input.dispatchMouseEvent", JSONObject(base.toString()).put("type", "mouseReleased").put("buttons", 0), INPUT_MS)
    }

    /**
     * Poll until the document is complete and the body text has stopped
     * changing, or the budget runs out. Returns whether it went quiet.
     */
    private fun settle(cdp: CdpSession, waitMs: Long): Boolean {
        val deadline = clock() + waitMs
        var lastLength = -1
        var stableSince = 0L
        while (clock() < deadline) {
            val state = runCatching {
                evaluateRaw(
                    cdp,
                    "({r: document.readyState, n: (document.body?document.body.innerText:'').length})",
                    EVAL_MS,
                )
            }.getOrNull()
            val ready = state != null && state.contains("\"complete\"")
            val length = state?.let { Regex("\"n\":(\\d+)").find(it)?.groupValues?.get(1)?.toIntOrNull() } ?: -1
            val now = clock()
            if (ready && length == lastLength) {
                if (stableSince == 0L) stableSince = now
                if (now - stableSince >= QUIET_MS) return true
            } else {
                stableSince = 0L
                lastLength = length
            }
            Thread.sleep(POLL_MS)
        }
        return false
    }

    companion object {
        const val CONNECT_MS = 6_000L
        const val NAVIGATE_MS = 15_000L
        const val EVAL_MS = 6_000L
        const val SHOT_MS = 12_000L
        const val INPUT_MS = 4_000L
        const val CLICK_SETTLE_MS = 450L
        const val QUIET_MS = 250L
        const val POLL_MS = 60L
        const val TEXT_CAP = 20_000
    }
}
