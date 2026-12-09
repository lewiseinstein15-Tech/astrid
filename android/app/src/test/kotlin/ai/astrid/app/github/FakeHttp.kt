package ai.astrid.app.github

import java.io.Closeable
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.concurrent.thread

/**
 * A real HTTP server on a loopback port, because the unit tests cannot reach
 * github.com and a mocked client would test nothing. Same shape as the fake
 * provider in TurnStreamTest.
 */
class FakeHttp(private val handler: (String, String) -> Reply) : Closeable {

    /** Every request seen, so a test can assert what was actually sent. */
    val requests = java.util.Collections.synchronizedList(mutableListOf<Pair<String, String>>())

    data class Reply(val code: Int, val body: String, val headers: Map<String, String> = emptyMap())

    private val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    val base: String = "http://127.0.0.1:${server.localPort}"

    private val worker = thread(isDaemon = true, name = "fake-http") {
        while (!server.isClosed) {
            val socket = try {
                server.accept()
            } catch (_: Exception) {
                break
            }
            socket.use { s ->
                val input = s.getInputStream()
                val head = StringBuilder()
                while (true) {
                    val b = input.read()
                    if (b == -1) return@use
                    head.append(b.toChar())
                    if (head.endsWith("\r\n\r\n")) break
                }
                val lines = head.toString().split("\r\n")
                val path = lines.firstOrNull()?.split(" ")?.getOrNull(1) ?: "/"
                val length = lines.firstOrNull { it.lowercase().startsWith("content-length:") }
                    ?.substringAfter(":")?.trim()?.toIntOrNull() ?: 0
                val bodyBytes = ByteArray(length)
                var read = 0
                while (read < length) {
                    val n = input.read(bodyBytes, read, length - read)
                    if (n < 0) break
                    read += n
                }
                val requestBody = String(bodyBytes, 0, read, Charsets.UTF_8)
                requests.add(path to requestBody)

                val reply = handler(path, requestBody)
                val body = reply.body.toByteArray()
                val headers = buildString {
                    append("HTTP/1.1 ${reply.code} X\r\n")
                    append("Content-Type: application/json\r\n")
                    append("Content-Length: ${body.size}\r\n")
                    append("Connection: close\r\n")
                    reply.headers.forEach { (k, v) -> append("$k: $v\r\n") }
                    append("\r\n")
                }
                val out = s.getOutputStream()
                out.write(headers.toByteArray())
                out.write(body)
                out.flush()
            }
        }
    }

    override fun close() {
        runCatching { server.close() }
        worker.join(2_000)
    }
}
