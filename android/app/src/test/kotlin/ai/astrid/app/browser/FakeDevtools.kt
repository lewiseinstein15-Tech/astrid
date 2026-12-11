package ai.astrid.app.browser

import org.json.JSONObject
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/**
 * A DevTools endpoint on loopback, for the JVM tests: HTTP discovery, the
 * WebSocket handshake, and JSON-RPC replies produced by [handler]. It speaks
 * the same bytes a real WebView does (unmasked server frames, masked client
 * frames), so the client is exercised end to end rather than mocked.
 */
class FakeDevtools(
    private val handler: (String, JSONObject) -> JSONObject = { _, _ -> JSONObject() },
    private val emptyListHandler: Boolean = false,
) : AutoCloseable {
    private val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
    private val running = AtomicBoolean(true)
    val calls = CopyOnWriteArrayList<String>()

    /** Extra events to push before the reply to a method, keyed by method. */
    val eventsBefore = HashMap<String, MutableList<JSONObject>>()

    /** Methods whose reply is delayed, to exercise the deadline. */
    val delayMs = HashMap<String, Long>()

    val port: Int get() = server.localPort

    private val acceptor = thread(name = "fake-devtools", isDaemon = true) {
        while (running.get()) {
            val socket = try {
                server.accept()
            } catch (e: Exception) {
                break
            }
            thread(isDaemon = true) { serve(socket) }
        }
    }

    private fun serve(socket: Socket) {
        socket.use { s ->
            try {
                val input = s.getInputStream().buffered()
                val output = s.getOutputStream()
                val head = WebSocketClient.readHttpHead(input)
                val requestLine = head.lineSequence().firstOrNull().orEmpty()
                if (requestLine.contains("/json/")) {
                    respondDiscovery(requestLine, output)
                    return
                }
                if (!requestLine.startsWith("GET ")) return
                handshake(head, output)
                pump(input, output)
            } catch (_: Exception) {
                // A test closed the connection; that is how cancellation looks.
            }
        }
    }

    private fun respondDiscovery(requestLine: String, output: OutputStream) {
        val body = if (emptyListHandler && !requestLine.contains("/json/version")) {
            "[]"
        } else if (requestLine.contains("/json/version")) {
            """{"Browser":"Chrome/140.0.0.0","Protocol-Version":"1.3"}"""
        } else {
            """[{"id":"A","type":"page","url":"about:blank","title":"",""" +
                """"webSocketDebuggerUrl":"ws://localhost:$port/devtools/page/A"}]"""
        }
        val bytes = body.toByteArray(Charsets.UTF_8)
        output.write(
            ("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n" +
                "Content-Length: ${bytes.size}\r\nConnection: close\r\n\r\n").toByteArray(Charsets.US_ASCII)
        )
        output.write(bytes)
        output.flush()
    }

    private fun handshake(head: String, output: OutputStream) {
        val key = head.lineSequence()
            .firstOrNull { it.lowercase().startsWith("sec-websocket-key:") }
            ?.substringAfter(':')?.trim().orEmpty()
        val accept = Base64.getEncoder().encodeToString(
            MessageDigest.getInstance("SHA-1")
                .digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray(Charsets.US_ASCII))
        )
        output.write(
            ("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
                "Connection: Upgrade\r\nSec-WebSocket-Accept: $accept\r\n\r\n")
                .toByteArray(Charsets.US_ASCII)
        )
        output.flush()
    }

    private fun pump(input: InputStream, output: OutputStream) {
        while (running.get()) {
            val frame = WsCodec.decode(input) ?: return
            if (frame.opcode == WsFrame.CLOSE) return
            if (frame.opcode != WsFrame.TEXT) continue
            val request = JSONObject(frame.payload.toString(Charsets.UTF_8))
            val id = request.optInt("id")
            val method = request.optString("method")
            val params = request.optJSONObject("params") ?: JSONObject()
            calls.add(method)
            delayMs[method]?.let { Thread.sleep(it) }
            eventsBefore[method]?.forEach { event -> send(output, event) }
            val reply = JSONObject().put("id", id)
            val result = runCatching { handler(method, params) }
            reply.put("result", result.getOrElse { JSONObject().put("__error", it.message) })
            if (result.isFailure) {
                reply.remove("result")
                reply.put("error", JSONObject().put("code", -32000).put("message", result.exceptionOrNull()?.message))
            }
            send(output, reply)
        }
    }

    private fun send(output: OutputStream, message: JSONObject) {
        val bytes = message.toString().toByteArray(Charsets.UTF_8)
        output.write(WsCodec.encodeServer(WsFrame.TEXT, bytes))
        output.flush()
    }

    /** The transport the client uses: every connection is a fresh socket. */
    val transport = CdpTransport {
        val socket = Socket("127.0.0.1", port)
        object : CdpStream {
            override val input = socket.getInputStream().buffered()
            override val output = socket.getOutputStream()
            override fun setReadTimeout(ms: Int) {
                socket.soTimeout = ms
            }
            override fun close() {
                runCatching { socket.shutdownInput() }
                runCatching { socket.shutdownOutput() }
                runCatching { socket.close() }
            }
        }
    }

    val endpoint = "fake"

    override fun close() {
        running.set(false)
        runCatching { server.close() }
    }
}
