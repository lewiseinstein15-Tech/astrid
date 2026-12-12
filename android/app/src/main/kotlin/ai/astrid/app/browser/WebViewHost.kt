package ai.astrid.app.browser

import android.app.Presentation
import android.content.Context
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.os.Build
import android.webkit.WebSettings
import android.webkit.WebView
import android.widget.FrameLayout
import java.io.Closeable

/**
 * The private display a page lives on (docs/browser-sandbox §2, mechanism 1).
 *
 * A WebView that is never attached to a window still loads, but timers,
 * animation frames and lazy-loading are throttled and `Page.captureScreenshot`
 * has nothing to read. A private [VirtualDisplay] plus a [Presentation] gives
 * the page a real, visible surface that is not on the user's screen, at 1 CSS
 * pixel per pixel.
 *
 * Everything here must run on the main thread; [BrowserRuntime] posts to it.
 */
class WebViewHost(
    private val context: Context,
    private val widthPx: Int = WIDTH,
    private val heightPx: Int = HEIGHT,
    private val densityDpi: Int = DPI,
) : Closeable {
    private var display: VirtualDisplay? = null
    private var presentation: Presentation? = null
    private var reader: ImageReader? = null
    var webView: WebView? = null
        private set

    /** True when the page has a real surface; false when it is detached. */
    var attached: Boolean = false
        private set

    var note: String = ""
        private set

    fun start(): WebView {
        if (webView != null) return webView!!
        // The debug socket exists only after this call. It is enabled here, for
        // the life of the browser session, and disabled by close().
        WebView.setWebContentsDebuggingEnabled(true)
        val view = WebView(context)
        configure(view.settings)
        webView = view
        val container = FrameLayout(context).apply { addView(view) }
        val dm = context.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
        reader = ImageReader.newInstance(widthPx, heightPx, PixelFormat.RGBA_8888, 2)
        display = dm.createVirtualDisplay(
            "astrid-browser",
            widthPx,
            heightPx,
            densityDpi,
            reader!!.surface,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY,
        )
        val target = display?.display
        if (target != null) {
            attached = runCatching {
                val p = Presentation(context, target)
                p.setContentView(container)
                p.show()
                presentation = p
                true
            }.getOrElse {
                // No window token (application context, or a ROM that refuses
                // a presentation on a private display). The page still loads;
                // screenshots may be blank, and the note says so.
                note = "presentation refused (${it.javaClass.simpleName}: ${it.message}); page is detached"
                false
            }
        } else {
            note = "no virtual display; page is detached"
        }
        if (!attached) {
            // Detached fallback: the view still needs a window to run a
            // compositor, so attach it to the display's own context.
            runCatching {
                val displayContext = context.createDisplayContext(target ?: return@runCatching)
                val wm = displayContext.getSystemService(Context.WINDOW_SERVICE) as android.view.WindowManager
                wm.addView(container, android.view.WindowManager.LayoutParams().apply {
                    width = widthPx
                    height = heightPx
                    type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        android.view.WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
                    } else {
                        @Suppress("DEPRECATION")
                        android.view.WindowManager.LayoutParams.TYPE_PHONE
                    }
                })
                attached = true
                note = "attached through the display's window manager"
            }.onFailure { note = "$note; window manager refused too: ${it.message}" }
        }
        view.loadUrl("about:blank")
        return view
    }

    private fun configure(settings: WebSettings) {
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.databaseEnabled = true
        settings.loadsImagesAutomatically = true
        settings.useWideViewPort = true
        settings.loadWithOverviewMode = true
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        settings.mediaPlaybackRequiresUserGesture = true
        settings.javaScriptCanOpenWindowsAutomatically = false
        settings.setSupportMultipleWindows(false)
        settings.allowFileAccess = false
        settings.allowContentAccess = false
        settings.setGeolocationEnabled(false)
    }

    /**
     * Drop what the session accumulated: cookies, web storage, cache, history,
     * and the page itself. The engine survives; the next open starts clean.
     */
    fun clear() {
        runCatching {
            android.webkit.CookieManager.getInstance().removeAllCookies(null)
            android.webkit.CookieManager.getInstance().flush()
        }
        runCatching { android.webkit.WebStorage.getInstance().deleteAllData() }
        runCatching {
            webView?.clearCache(true)
            webView?.clearHistory()
            webView?.clearFormData()
            webView?.loadUrl("about:blank")
        }
    }

    override fun close() {
        runCatching { presentation?.dismiss() }
        presentation = null
        runCatching { webView?.stopLoading() }
        runCatching { webView?.destroy() }
        webView = null
        runCatching { display?.release() }
        display = null
        runCatching { reader?.close() }
        reader = null
        WebView.setWebContentsDebuggingEnabled(false)
    }

    companion object {
        const val WIDTH = 1280
        const val HEIGHT = 900
        const val DPI = 160
    }
}
