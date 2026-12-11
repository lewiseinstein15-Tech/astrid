package ai.astrid.app

import android.content.Context
import android.content.pm.ApplicationInfo
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.xmlpull.v1.XmlPullParser
import uniffi.astrid_ffi.Bridge

/**
 * Provider keys and the LLM session key live in the SQLite kv table, in
 * plaintext, because the core needs them at runtime. That makes the backup
 * policy a security control, not a convenience: with Android's default the
 * whole database — keys included — is uploaded to the user's Google Drive.
 *
 * The policy: no cloud backup at all, device-to-device transfer kept (moving
 * your data to your own new phone is the point of a transfer).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BackupPolicyTest {
    private val context: Context = ApplicationProvider.getApplicationContext()

    @Test
    fun cloudBackupIsOff() {
        val info = context.applicationInfo
        assertFalse(
            "allowBackup must stay false: the kv table holds provider keys",
            info.flags and ApplicationInfo.FLAG_ALLOW_BACKUP != 0
        )
    }

    /**
     * ApplicationInfo does not expose the attribute (the platform parses it
     * privately), so the merged manifest AGP produced is what gets checked.
     */
    @Test
    fun theMergedManifestDeclaresThePolicy() {
        val manifest = listOf(
            java.io.File("build/intermediates/merged_manifests"),
            java.io.File("app/build/intermediates/merged_manifests"),
        ).filter { it.isDirectory }
            .asSequence()
            .flatMap { it.walkTopDown().filter { f -> f.name == "AndroidManifest.xml" } }
            .map { it.readText() }
            .firstOrNull { it.contains("allowBackup") }
        assertNotNull("a merged manifest must exist (scanned the build dir)", manifest)
        assertTrue(
            "cloud backup must be off",
            manifest!!.contains("android:allowBackup=\"false\"")
        )
        assertTrue(
            "Android 12+ must get the extraction rules",
            manifest.contains("android:dataExtractionRules=\"@xml/data_extraction_rules\"")
        )
        assertTrue(
            "Android 11 and older must get the legacy rules",
            manifest.contains("android:fullBackupContent=\"@xml/backup_rules\"")
        )
    }

    @Test
    fun theRulesAndroid12UsesExcludeEveryDomainFromTheCloud() {
        val parser = context.resources.getXml(R.xml.data_extraction_rules)
        val cloud = mutableSetOf<String>()
        val transfer = mutableSetOf<String>()
        var section = ""
        while (parser.next() != XmlPullParser.END_DOCUMENT) {
            if (parser.eventType != XmlPullParser.START_TAG) continue
            when (parser.name) {
                "cloud-backup", "device-transfer" -> section = parser.name
                "exclude" -> if (section == "cloud-backup") {
                    cloud += parser.getAttributeValue(null, "domain")
                }
                "include" -> if (section == "device-transfer") {
                    transfer += parser.getAttributeValue(null, "domain")
                }
            }
        }
        assertEquals(
            "every domain must be excluded from cloud backup",
            setOf("root", "file", "database", "sharedpref", "external"),
            cloud
        )
        assertEquals(
            "a device-to-device transfer must still carry the data",
            setOf("root", "file", "database", "sharedpref"),
            transfer
        )
    }

    @Test
    fun theLegacyRulesSayTheSameThing() {
        val parser = context.resources.getXml(R.xml.backup_rules)
        val excluded = mutableSetOf<String>()
        while (parser.next() != XmlPullParser.END_DOCUMENT) {
            if (parser.eventType == XmlPullParser.START_TAG && parser.name == "exclude") {
                excluded += parser.getAttributeValue(null, "domain")
            }
        }
        assertEquals(
            "Android 11 and older must not back anything up either",
            setOf("root", "file", "database", "sharedpref", "external"),
            excluded
        )
    }

    /**
     * The canary. If this ever fails, secrets moved out of the plaintext
     * database and this test can be deleted — but until then it is the proof
     * that the exclusion above is load-bearing rather than decorative.
     */
    @Test
    fun theProviderKeyReallyIsInTheDatabaseFile() {
        val bridge = Bridge.withCore(
            dbPath = context.filesDir.resolve("canary.db").absolutePath,
            dataDir = context.filesDir.resolve("canary-core").absolutePath,
        )
        val secret = "sk-canary-0123456789abcdef"
        bridge.setProvider(
            name = "canary",
            baseUrl = "https://example.invalid/v1",
            apiKey = secret,
            model = "canary-model",
        )
        // WAL mode: the row may still be in the sidecar, not the main file.
        val text = listOf("canary.db", "canary.db-wal", "canary.db-shm")
            .map { context.filesDir.resolve(it) }
            .filter { it.exists() }
            .joinToString("") { String(it.readBytes(), Charsets.ISO_8859_1) }
        assertTrue(
            "the key is stored in plaintext under filesDir — the domain the rules exclude",
            text.contains(secret)
        )
    }
}
