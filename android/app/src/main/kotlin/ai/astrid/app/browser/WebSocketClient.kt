package ai.astrid.app.browser

import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.security.MessageDigest
import java.util.Base64
import kotlin.random.Random

/**
 * A minimal WebSocket client, enough for the DevTools endpoint and nothing
 * more: one text frame at a time, no extensions, no compression, no
 * fragmentation of what we send. The DevTools server sends text frames that
 * fit one frame; a fragmented reply is reassembled anyway because a large
 * `Page.captureScreenshot` result can arrive split.
 */
class WsFrame(val opcode: Int, val payload: ByteArray, val fin: Boolean = true) {
    companion object {
        const val TEXT = 0x1
        const val BINARY = 0x2
        const val CLOSE = 0x8
        const val PING = 0x9
        const val PONG = 0xA
    }
}

/** Frame codec, pure functions so it can be tested without a socket. */
object WsCodec {
    /** Client→server frames must be masked (RFC 6455 §5.3). */
    fun encode(opcode: Int, payload: ByteArray, mask: ByteArray): ByteArray {
        require(mask.size == 4) { "mask is 4 bytes" }
        val len = payload.size
        val header = ArrayList<Byte>(14)
        header.add((0x80 or opcode).toByte())
        when {
            len < 126 -> header.add((0x80 or len).toByte())
            len <= 0xFFFF -> {
                header.add((0x80 or 126).toByte())
                header.add((len shr 8 and 0xFF).toByte())
                header.add((len and 0xFF).toByte())
            }
            else -> {
                header.add((0x80 or 127).toByte())
                for (shift in 56 downTo 0 step 8) header.add((len.toLong() shr shift and 0xFF).toByte())
            }
        }
        header.addAll(mask.toList())
        val out = ByteArray(header.size + len)
        for (i in header.indices) out[i] = header[i]
        for (i in 0 until len) out[header.size + i] = (payload[i].toInt() xor mask[i % 4].toInt()).toByte()
        return out
    }

    /** Server→client frames are never masked (RFC 6455 §5.1). */
    fun encodeServer(opcode: Int, payload: ByteArray): ByteArray {
        val len = payload.size
        val header = ArrayList<Byte>(10)
        header.add((0x80 or opcode).toByte())
        when {
            len < 126 -> header.add(len.toByte())
            len <= 0xFFFF -> {
                header.add(126.toByte())
                header.add((len shr 8 and 0xFF).toByte())
                header.add((len and 0xFF).toByte())
            }
            else -> {
                header.add(127.toByte())
                for (shift in 56 downTo 0 step 8) header.add((len.toLong() shr shift and 0xFF).toByte())
            }
        }
        val out = ByteArray(header.size + len)
        for (i in header.indices) out[i] = header[i]
        System.arraycopy(payload, 0, out, header.size, len)
        return out
    }

    /**
     * Reads one frame. Returns null on a clean EOF before a header, which is
     * how the server closes an idle connection.
     */
    fun decode(input: InputStream): WsFrame? {
        val b0 = input.read()
        if (b0 < 0) return null
        val b1 = input.read()
        if (b1 < 0) throw EOFException("truncated frame header")
        val fin = (b0 and 0x80) != 0
        val opcode = b0 and 0x0F
        val masked = (b1 and 0x80) != 0
        var len = (b1 and 0x7F).toLong()
        if (len == 126L) {
            len = ((input.read() shl 8) or input.read()).toLong()
        } else if (len == 127L) {
            var v = 0L
            repeat(8) { v = (v shl 8) or input.read().toLong() }
            len = v
        }
        if (len < 0 || len > MAX_FRAME) throw IOException("frame too large: $len")
        val mask = if (masked) {
            val m = ByteArray(4)
            readFully(input, m)
            m
        } else null
        val payload = ByteArray(len.toInt())
        readFully(input, payload)
        if (mask != null) {
            for (i in payload.indices) payload[i] = (payload[i].toInt() xor mask[i % 4].toInt()).toByte()
        }
        return WsFrame(opcode, payload, fin)
    }

    private fun readFully(input: InputStream, buf: ByteArray) {
        var off = 0
        while (off < buf.size) {
            val n = input.read(buf, off, buf.size - off)
            if (n < 0) throw EOFException("truncated frame payload")
            off += n
        }
    }

    private const val MAX_FRAME = 32 * 1024 * 1024
}

/**
 * The client handshake plus a text-message API. Not thread-safe: the session
 * above it serialises calls.
 */
class WebSocketClient(private val stream: CdpStream, private val path: String) {
    private val rng = Random.Default

    fun handshake(host: String = "localhost") {
        val keyBytes = ByteArray(16).also { rng.nextBytes(it) }
        val key = Base64.getEncoder().encodeToString(keyBytes)
        val request = buildString {
            append("GET $path HTTP/1.1\r\n")
            append("Host: $host\r\n")
            append("Upgrade: websocket\r\n")
            append("Connection: Upgrade\r\n")
            append("Sec-WebSocket-Key: $key\r\n")
            append("Sec-WebSocket-Version: 13\r\n")
            append("\r\n")
        }
        stream.output.write(request.toByteArray(Charsets.US_ASCII))
        stream.output.flush()
        val response = readHttpHead(stream.input)
        if (!response.startsWith("HTTP/1.1 101") && !response.startsWith("HTTP/1.0 101")) {
            throw IOException("websocket handshake refused: ${response.lineSequence().firstOrNull()}")
        }
        val accept = response.lineSequence()
            .firstOrNull { it.lowercase().startsWith("sec-websocket-accept:") }
            ?.substringAfter(':')?.trim()
        if (accept != null && accept != expectedAccept(key)) {
            throw IOException("websocket handshake: bad accept key")
        }
    }

    fun sendText(text: String) {
        val mask = ByteArray(4).also { rng.nextBytes(it) }
        stream.output.write(WsCodec.encode(WsFrame.TEXT, text.toByteArray(Charsets.UTF_8), mask))
        stream.output.flush()
    }

    /** Next complete text message, answering pings and joining fragments. */
    fun readText(): String {
        val payload = java.io.ByteArrayOutputStream()
        while (true) {
            val frame = WsCodec.decode(stream.input) ?: throw EOFException("connection closed")
            when (frame.opcode) {
                WsFrame.PING -> {
                    sendControl(WsFrame.PONG, frame.payload)
                    continue
                }
                WsFrame.PONG -> continue
                WsFrame.CLOSE -> throw EOFException("server closed the websocket")
                WsFrame.TEXT, WsFrame.BINARY, 0x0 -> payload.write(frame.payload)
                else -> continue
            }
            if (frame.fin) return payload.toString("UTF-8")
        }
    }

    private fun sendControl(opcode: Int, payload: ByteArray) {
        val mask = ByteArray(4).also { rng.nextBytes(it) }
        stream.output.write(WsCodec.encode(opcode, payload, mask))
        stream.output.flush()
    }

    private fun expectedAccept(key: String): String {
        val digest = MessageDigest.getInstance("SHA-1")
            .digest((key + WS_GUID).toByteArray(Charsets.US_ASCII))
        return Base64.getEncoder().encodeToString(digest)
    }

    companion object {
        private const val WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

        /** Reads the HTTP head (up to and including the blank line). */
        fun readHttpHead(input: InputStream): String {
            val sb = StringBuilder()
            while (true) {
                val line = readLine(input) ?: break
                sb.append(line).append("\r\n")
                if (line.isEmpty()) break
                if (sb.length > 32_768) throw IOException("http head too long")
            }
            return sb.toString()
        }

        fun readLine(input: InputStream): String? {
            val sb = StringBuilder()
            while (true) {
                val b = input.read()
                if (b < 0) return if (sb.isEmpty()) null else sb.toString()
                if (b == '\n'.code) break
                if (b != '\r'.code) sb.append(b.toChar())
            }
            return sb.toString()
        }
    }
}
