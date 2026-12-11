package ai.astrid.app.browser

import org.json.JSONArray
import org.json.JSONObject
import java.io.Closeable
import java.io.IOException
import java.net.SocketTimeoutException

/** The endpoint answered with a protocol-level error object. */
class CdpException(val code: Int, val detail: String, val method: String) :
    IOException("$method failed ($code): $detail")

/** The deadline passed; the connection is closed, so the call is cancelled. */
class CdpTimeoutException(val method: String, val ms: Long) :
    IOException("$method timed out after $ms ms")

/**
 * One DevTools WebSocket carrying JSON-RPC.
 *
 * Requests are serialised (one in flight at a time) because the P0 engine is
 * a single-threaded loop; events are ignored. That is enough for navigate /
 * evaluate / screenshot, and it keeps the deadline story simple: every call
 * sets a socket read timeout, and a timeout closes the stream, which cancels
 * the request on the browser side too.
 */
class CdpSession(
    private val transport: CdpTransport,
    private val endpoint: String,
) : Closeable {
    private var stream: CdpStream? = null
    private var ws: WebSocketClient? = null
    private var nextId = 1
    private val lock = Any()

    fun connect(timeoutMs: Long) {
        val wsPath = discover(transport, endpoint, timeoutMs)
        val s = transport.open(endpoint)
        s.setReadTimeout(timeoutMs.toInt())
        val client = WebSocketClient(s, wsPath)
        try {
            client.handshake()
        } catch (e: Exception) {
            runCatching { s.close() }
            throw e
        }
        synchronized(lock) {
            stream = s
            ws = client
        }
    }

    fun call(method: String, params: JSONObject = JSONObject(), timeoutMs: Long = 8_000): JSONObject =
        synchronized(lock) {
            val socket = stream ?: throw IOException("cdp session is not connected")
            val client = ws ?: throw IOException("cdp session is not connected")
            val id = nextId++
            val request = JSONObject()
                .put("id", id)
                .put("method", method)
                .put("params", params)
            socket.setReadTimeout(timeoutMs.toInt())
            try {
                client.sendText(request.toString())
                while (true) {
                    val text = client.readText()
                    val message = runCatching { JSONObject(text) }.getOrNull() ?: continue
                    if (message.optInt("id", -1) != id) continue // an event, or a reply to an earlier call
                    if (message.has("error")) {
                        val err = message.optJSONObject("error") ?: JSONObject()
                        throw CdpException(
                            err.optInt("code", -1),
                            err.optString("message", "no message") +
                                err.optString("data", "").let { if (it.isEmpty()) "" else " — $it" },
                            method,
                        )
                    }
                    return@synchronized message.optJSONObject("result") ?: JSONObject()
                }
                @Suppress("UNREACHABLE_CODE")
                JSONObject()
            } catch (e: SocketTimeoutException) {
                runCatching { close() }
                throw CdpTimeoutException(method, timeoutMs)
            }
        }

    override fun close() {
        synchronized(lock) {
            runCatching { stream?.close() }
            stream = null
            ws = null
        }
    }

    companion object {
        /**
         * Reads `/json/list` and returns the path of the first page's
         * WebSocket (`/devtools/page/<id>`). A single WebView has exactly one
         * page target.
         */
        fun discover(transport: CdpTransport, endpoint: String, timeoutMs: Long): String {
            val body = httpGet(transport, endpoint, "/json/list", timeoutMs)
            val list = JSONArray(body)
            for (i in 0 until list.length()) {
                val target = list.optJSONObject(i) ?: continue
                if (target.optString("type") != "page") continue
                val wsUrl = target.optString("webSocketDebuggerUrl")
                if (wsUrl.isNotEmpty()) return pathOf(wsUrl)
            }
            throw IOException("no page target with a devtools websocket (${list.length()} targets)")
        }

        /** `ws://localhost/devtools/page/AB` → `/devtools/page/AB`. */
        fun pathOf(webSocketUrl: String): String {
            val rest = webSocketUrl.substringAfter("://", webSocketUrl)
            val slash = rest.indexOf('/')
            return if (slash < 0) "/" else rest.substring(slash)
        }

        fun httpGet(transport: CdpTransport, endpoint: String, path: String, timeoutMs: Long): String {
            val stream = transport.open(endpoint)
            try {
                stream.setReadTimeout(timeoutMs.toInt())
                stream.output.write(
                    ("GET $path HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                        .toByteArray(Charsets.US_ASCII)
                )
                stream.output.flush()
                val head = WebSocketClient.readHttpHead(stream.input)
                val status = head.lineSequence().firstOrNull().orEmpty()
                if (!status.contains(" 200")) throw IOException("$path answered: $status")
                val length = head.lineSequence()
                    .firstOrNull { it.lowercase().startsWith("content-length:") }
                    ?.substringAfter(':')?.trim()?.toIntOrNull()
                return if (length != null) {
                    val buf = ByteArray(length)
                    var off = 0
                    while (off < length) {
                        val n = stream.input.read(buf, off, length - off)
                        if (n < 0) break
                        off += n
                    }
                    String(buf, 0, off, Charsets.UTF_8)
                } else {
                    stream.input.readBytes().toString(Charsets.UTF_8)
                }
            } finally {
                runCatching { stream.close() }
            }
        }
    }
}
