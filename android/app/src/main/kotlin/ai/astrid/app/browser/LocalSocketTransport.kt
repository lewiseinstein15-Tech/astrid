package ai.astrid.app.browser

import android.net.LocalSocket
import android.net.LocalSocketAddress
import java.io.InputStream
import java.io.OutputStream

/**
 * The DevTools endpoint of this process's WebView: an abstract unix socket
 * named `webview_devtools_remote_<pid>`. It exists only while WebView
 * debugging is enabled, which is why the runtime enables it for the life of a
 * browser session and not at app start.
 */
class LocalSocketTransport : CdpTransport {
    override fun open(endpoint: String): CdpStream {
        val socket = LocalSocket()
        try {
            socket.connect(LocalSocketAddress(endpoint, LocalSocketAddress.Namespace.ABSTRACT))
        } catch (e: Exception) {
            runCatching { socket.close() }
            throw e
        }
        return object : CdpStream {
            override val input: InputStream = socket.inputStream
            override val output: OutputStream = socket.outputStream

            override fun setReadTimeout(ms: Int) {
                socket.soTimeout = ms
            }

            override fun close() {
                // Shut the halves down first: a thread blocked in read() has to
                // return before close() can complete, and that is exactly how a
                // timed-out call is cancelled.
                runCatching { socket.shutdownInput() }
                runCatching { socket.shutdownOutput() }
                runCatching { socket.close() }
            }
        }
    }

    companion object {
        /** The endpoint name for this process's WebView. */
        fun endpointFor(pid: Int = android.os.Process.myPid()): String =
            "webview_devtools_remote_$pid"
    }
}
