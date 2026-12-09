package ai.astrid.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.file.Files

/**
 * The updater's decisions are pure: which release to offer, whether it is
 * newer, and whether the bytes on disk are the ones the release published.
 * The network and the installer are the only parts a device can prove.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class UpdaterTest {

    private fun release(
        tag: String = "v0.3.0",
        assets: String = """[{"name":"astrid-0.3.0.apk","browser_download_url":"https://example.test/a.apk"}]""",
        body: String = "",
        draft: Boolean = false,
        prerelease: Boolean = false,
    ) = """{"tag_name":"$tag","assets":$assets,"body":"${body.replace("\"", "\\\"")}",
        "draft":$draft,"prerelease":$prerelease}"""

    @Test
    fun anUnreadableCertificateIsNeverReportedAsCompatible() {
        assertTrue(Updater.sameSignerSet(setOf("aa"), setOf("aa")))
        assertFalse(Updater.sameSignerSet(setOf("aa"), setOf("bb")))
        assertFalse("unknown must not look like a match", Updater.sameSignerSet(emptySet(), emptySet()))
        assertFalse(Updater.sameSignerSet(setOf("aa"), emptySet()))
    }

    @Test
    fun aNewerTagIsOffered() {
        val info = Updater.parseLatestRelease(release())!!
        assertEquals("v0.3.0", info.tag)
        assertEquals("astrid-0.3.0.apk", info.apkName)
        assertEquals("https://example.test/a.apk", info.apkUrl)
        assertNull("no hash published, no hash claimed", info.sha256)
    }

    @Test
    fun thePublishedHashIsReadFromTheNotes() {
        val hash = "a".repeat(64)
        val info = Updater.parseLatestRelease(release(body = "Build 3.\nsha256: $hash"))!!
        assertEquals(hash, info.sha256)
    }

    @Test
    fun draftsAndPrereleasesAreNeverOffered() {
        assertNull(Updater.parseLatestRelease(release(draft = true)))
        assertNull(Updater.parseLatestRelease(release(prerelease = true)))
    }

    @Test
    fun aReleaseWithoutAnApkIsNotInstallable() {
        assertNull(Updater.parseLatestRelease(release(assets = "[]")))
        assertNull(
            Updater.parseLatestRelease(
                release(assets = """[{"name":"notes.txt","browser_download_url":"https://example.test/n.txt"}]""")
            )
        )
    }

    @Test
    fun versionsCompareNumericallyNotAsStrings() {
        assertTrue(Updater.isNewer("v0.3.0", "0.2.9"))
        assertTrue(Updater.isNewer("0.10.0", "0.9.9"))
        assertFalse(Updater.isNewer("0.2.9", "0.2.9"))
        assertFalse(Updater.isNewer("0.2.8", "0.2.9"))
        assertEquals(0, Updater.compare("v0.3.0", "0.3.0"))
        assertEquals(0, Updater.compare("0.3.0", "0.3.0.0"))
    }

    @Test
    fun checkOffersOnlyAStrictlyNewerRelease() {
        val page = release(tag = "v0.3.0")
        assertEquals("v0.3.0", Updater.check("0.2.9") { page }!!.tag)
        assertNull(Updater.check("0.3.0") { page })
    }

    @Test
    fun sha256MatchesTheKnownDigestOfTheSameBytes() {
        val file = Files.createTempFile("astrid-update", ".bin").toFile()
        try {
            file.writeText("astrid")
            // sha256("astrid"), as openssl prints it.
            assertEquals(
                "9c804f2550e31d8f98ac9b460cfe7fbfc676c5e4452a261a2899a1ea168c0a50",
                Updater.sha256(file),
            )
        } finally {
            file.delete()
        }
    }
}
