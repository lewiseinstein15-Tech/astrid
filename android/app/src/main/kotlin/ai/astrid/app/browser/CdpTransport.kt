package ai.astrid.app.browser

import java.io.Closeable
import java.io.InputStream
import java.io.OutputStream

/**
 * One byte channel to a DevTools endpoint. The endpoint is opaque: the Android
 * implementation opens an abstract unix socket, the tests hand back a pipe.
 * Every [open] is a fresh connection; callers block on an IO thread.
 */
fun interface CdpTransport {
    fun open(endpoint: String): CdpStream
}

interface CdpStream : Closeable {
    val input: InputStream
    val output: OutputStream

    /**
     * Bounds a blocking read. The DevTools socket has no protocol-level
     * timeout, so the deadline has to come from the socket itself; when it
     * fires the caller closes the stream, which is what cancels the request.
     */
    fun setReadTimeout(ms: Int)
}
