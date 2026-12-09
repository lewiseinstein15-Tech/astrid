package ai.astrid.app.github

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import org.json.JSONObject
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Seals and opens strings. Separated from storage so the storage logic is testable. */
interface SecretBox {
    fun seal(plain: String): String
    fun open(sealed: String): String
}

/**
 * AES-GCM with a key that lives in the Android Keystore and never leaves it.
 * The ciphertext is useless off this device, which is the point: a token in a
 * shared-prefs file is a token someone can copy.
 */
class KeystoreBox : SecretBox {
    private companion object {
        const val ALIAS = "astrid.github.v1"
        const val TRANSFORM = "AES/GCM/NoPadding"
        const val TAG_BITS = 128
    }

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return gen.generateKey()
    }

    override fun seal(plain: String): String {
        val cipher = Cipher.getInstance(TRANSFORM).apply { init(Cipher.ENCRYPT_MODE, key()) }
        val out = cipher.iv + cipher.doFinal(plain.toByteArray())
        return Base64.getEncoder().encodeToString(out)
    }

    override fun open(sealed: String): String {
        val raw = Base64.getDecoder().decode(sealed)
        val iv = raw.copyOfRange(0, 12)
        val body = raw.copyOfRange(12, raw.size)
        val cipher = Cipher.getInstance(TRANSFORM).apply {
            init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, iv))
        }
        return String(cipher.doFinal(body))
    }
}

/** The two operations the store needs, so its logic can be tested without Android. */
interface Kv {
    fun get(key: String): String?
    fun put(key: String, value: String?)
}

class PrefsKv(context: Context) : Kv {
    private val prefs = context.applicationContext.getSharedPreferences("astrid.github", Context.MODE_PRIVATE)
    override fun get(key: String): String? = prefs.getString(key, null)
    override fun put(key: String, value: String?) {
        prefs.edit().apply { if (value == null) remove(key) else putString(key, value) }.apply()
    }
}

/**
 * Where the connection lives: the token (sealed) and what we know about it.
 * Nothing here is written to the Rust store or to logs.
 */
class GithubStore(private val kv: Kv, private val box: SecretBox = KeystoreBox()) {
    constructor(context: Context) : this(PrefsKv(context))

    data class Connection(
        val login: String,
        val account: String,
        val accountType: String,
        val installationId: Long,
        val repoCount: Int,
        val connectedAt: Long,
    )

    fun saveToken(token: String) {
        kv.put(KEY_TOKEN, box.seal(token))
    }

    fun token(): String? = kv.get(KEY_TOKEN)?.let { sealed ->
        runCatching { box.open(sealed) }.getOrNull()
    }

    fun saveConnection(connection: Connection) {
        val json = JSONObject().apply {
            put("login", connection.login)
            put("account", connection.account)
            put("accountType", connection.accountType)
            put("installationId", connection.installationId)
            put("repoCount", connection.repoCount)
            put("connectedAt", connection.connectedAt)
        }
        kv.put(KEY_CONNECTION, box.seal(json.toString()))
    }

    fun connection(): Connection? {
        val sealed = kv.get(KEY_CONNECTION) ?: return null
        val json = runCatching { JSONObject(box.open(sealed)) }.getOrNull() ?: return null
        return Connection(
            login = json.optString("login"),
            account = json.optString("account"),
            accountType = json.optString("accountType", "User"),
            installationId = json.optLong("installationId"),
            repoCount = json.optInt("repoCount"),
            connectedAt = json.optLong("connectedAt"),
        )
    }

    fun clear() {
        kv.put(KEY_TOKEN, null)
        kv.put(KEY_CONNECTION, null)
    }

    private companion object {
        const val KEY_TOKEN = "token"
        const val KEY_CONNECTION = "connection"
    }
}
