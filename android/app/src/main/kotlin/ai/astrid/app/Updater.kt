package ai.astrid.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/** What the release page offers this app. */
data class ReleaseInfo(
    val tag: String,
    val apkUrl: String,
    val apkName: String,
    val sha256: String?,
    val notes: String,
)

/** The About screen's one mutable thing. */
sealed interface UpdateState {
    data object Idle : UpdateState
    data object Checking : UpdateState
    data object UpToDate : UpdateState
    data class Available(val release: ReleaseInfo) : UpdateState
    data class Downloading(val done: Long, val total: Long) : UpdateState
    data class Ready(val apk: File) : UpdateState
    data class Failed(val reason: String) : UpdateState
}

/**
 * Checks the public release page, downloads the APK, and hands it to the
 * system installer. Nothing here installs silently: Android asks, the user
 * decides, and an APK whose published sha256 does not match is never offered.
 */
object Updater {
    const val REPO = "lewiseinstein15-Tech/astrid"
    const val API = "https://api.github.com/repos/$REPO/releases/latest"
    private const val AUTHORITY = "ai.astrid.app.fileprovider"
    private const val TIMEOUT_MS = 15_000

    /** Numeric components only: `0.3.0` and `v0.3.0-rc1` both parse. */
    fun versionParts(v: String): List<Int> =
        v.trim().removePrefix("v").removePrefix("V")
            .split('.', '-', '+', '_')
            .mapNotNull { part -> part.takeWhile(Char::isDigit).toIntOrNull() }

    /** Standard compare: negative when [a] precedes [b]. */
    fun compare(a: String, b: String): Int {
        val left = versionParts(a)
        val right = versionParts(b)
        for (i in 0 until maxOf(left.size, right.size)) {
            val l = left.getOrElse(i) { 0 }
            val r = right.getOrElse(i) { 0 }
            if (l != r) return l.compareTo(r)
        }
        return 0
    }

    fun isNewer(latest: String, current: String): Boolean = compare(latest, current) > 0

    /**
     * The APK asset and its published hash, or null when the page carries no
     * installable APK (draft, prerelease, or an asset-less tag).
     */
    fun parseLatestRelease(json: String): ReleaseInfo? {
        val root = JSONObject(json)
        if (root.optBoolean("draft", false) || root.optBoolean("prerelease", false)) return null
        val tag = root.optString("tag_name")
        if (tag.isBlank()) return null
        val assets = root.optJSONArray("assets") ?: return null
        var apkUrl: String? = null
        var apkName: String? = null
        for (i in 0 until assets.length()) {
            val asset = assets.optJSONObject(i) ?: continue
            val name = asset.optString("name")
            if (name.endsWith(".apk", ignoreCase = true)) {
                apkUrl = asset.optString("browser_download_url")
                apkName = name
                break
            }
        }
        if (apkUrl.isNullOrBlank() || apkName.isNullOrBlank()) return null
        val body = root.optString("body")
        val sha = Regex("(?i)sha256[:\\s=]+([0-9a-f]{64})").find(body)?.groupValues?.get(1)
        return ReleaseInfo(tag, apkUrl, apkName, sha?.lowercase(), body.take(2_000))
    }

    /** The release to offer, or null when this build is already current. */
    fun check(current: String, fetch: (String) -> String = ::httpGet): ReleaseInfo? {
        val release = parseLatestRelease(fetch(API)) ?: return null
        return if (isNewer(release.tag, current)) release else null
    }

    fun download(url: String, dest: File, onProgress: (Long, Long) -> Unit = { _, _ -> }): File {
        dest.parentFile?.mkdirs()
        val conn = open(url)
        try {
            val total = conn.contentLengthLong
            var done = 0L
            conn.inputStream.use { input ->
                dest.outputStream().use { output ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        output.write(buf, 0, n)
                        done += n
                        onProgress(done, total)
                    }
                }
            }
            return dest
        } finally {
            conn.disconnect()
        }
    }

    /**
     * Whether `apk` is signed by the same key as the installed app. Android
     * refuses an update whose signature differs, and the failure surfaces as
     * the installer silently killing the app — the "stuck on the old
     * version" symptom. Asking first turns that into a sentence the user can
     * act on.
     */
    fun sameSigner(context: android.content.Context, apk: File): Boolean {
        fun signers(info: android.content.pm.PackageInfo?): Set<String> {
            val sigs = info?.signingInfo?.apkContentsSigners ?: return emptySet()
            return sigs.map { sig ->
                java.security.MessageDigest.getInstance("SHA-256")
                    .digest(sig.toByteArray())
                    .joinToString("") { "%02x".format(it) }
            }.toSet()
        }
        val pm = context.packageManager
        val flag = android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES
        val installed = runCatching { pm.getPackageInfo(context.packageName, flag) }.getOrNull()
        val candidate = runCatching { pm.getPackageArchiveInfo(apk.absolutePath, flag) }.getOrNull()
        return sameSignerSet(signers(installed), signers(candidate))
    }

    /**
     * Empty means "could not read the certificate", which is not evidence of
     * compatibility — unknown must never be reported as a match.
     */
    fun sameSignerSet(installed: Set<String>, candidate: Set<String>): Boolean =
        installed.isNotEmpty() && installed == candidate

    fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    fun updatesDir(context: Context): File = File(context.cacheDir, "updates")

    /**
     * Ask the system installer to install [apk]. Returns the intent it could
     * not launch (unknown-sources permission), or null when the prompt is up.
     */
    fun installIntent(context: Context, apk: File): Intent? {
        val uri: Uri = FileProvider.getUriForFile(context, AUTHORITY, apk)
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(intent)
            null
        } catch (e: android.content.ActivityNotFoundException) {
            Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, uri).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
        }
    }

    private fun open(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = TIMEOUT_MS
            readTimeout = TIMEOUT_MS
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("User-Agent", "astrid-updater")
        }

    /** The repo exists but publishes no release yet — not an error. */
    class NoRelease : IOException("no published release")

    private fun httpGet(url: String): String {
        val conn = open(url)
        try {
            val code = conn.responseCode
            if (code == 404) throw NoRelease()
            if (code != 200) throw IOException("HTTP $code from $url")
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }
}
