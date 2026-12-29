package org.harmion.sdk

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.json.JSONObject

/** Tokens plus the node they belong to. */
internal data class StoredCredentials(
    val nodeId: String,
    val clusterId: String,
    val clientId: String,
    val accessToken: String,
    val refreshToken: String,
    val expiresAtMillis: Long,
    val scope: String,
)

/** In-flight approval that can be resumed after process death. */
internal data class PendingApproval(
    val connectionId: String,
    val requestSecret: String,
    val nodeId: String,
    val clusterId: String,
    val createdAtMillis: Long,
)

/** Small persistence seam so the token cache can be tested without Android. */
internal interface TokenStorage {
    fun get(key: String): String?

    /** Writes synchronously; returns whether the write completed successfully. */
    fun put(key: String, value: String): Boolean

    fun remove(key: String): Boolean
}

/**
 * App-private SharedPreferences storage. Every write commits synchronously on an
 * IO thread: a refresh-token rotation must survive a process kill immediately
 * instead of living only in an in-memory `apply()` queue.
 */
private class SharedPreferencesTokenStorage(context: Context) : TokenStorage {
    private val application = context.applicationContext ?: context
    private val preferences =
        application.getSharedPreferences("org.harmion.sdk.tokens", Context.MODE_PRIVATE)

    override fun get(key: String): String? = preferences.getString(key, null)

    override fun put(key: String, value: String): Boolean =
        runBlocking(Dispatchers.IO) {
            preferences.edit().putString(key, value).commit()
        }

    override fun remove(key: String): Boolean =
        runBlocking(Dispatchers.IO) {
            preferences.edit().remove(key).commit()
        }
}

/**
 * App-private token storage.
 *
 * The access and refresh tokens are encrypted with a non-exportable Android
 * Keystore key. No backup copies them: a new device must re-connect through the
 * approval flow instead of silently reusing an old authorization.
 */
internal class TokenStore internal constructor(
    private val storage: TokenStorage,
    private val encryptPlain: (String) -> String,
    private val decryptPlain: (String) -> String,
) : CredentialStore {
    constructor(context: Context) : this(
        SharedPreferencesTokenStorage(context),
        { plain -> KeystoreTokenCipher.encrypt(plain) },
        { encoded -> KeystoreTokenCipher.decrypt(encoded) },
    )

    private val cacheLock = Any()
    private var cachedLoaded = false
    private var cachedEncrypted: String? = null
    private var cachedCredentials: StoredCredentials? = null

    override fun load(): StoredCredentials? {
        val encrypted = storage.get(KEY_TOKENS)
        synchronized(cacheLock) {
            if (cachedLoaded && cachedEncrypted == encrypted) return cachedCredentials
        }
        if (encrypted == null) {
            // A concurrent save may have written credentials after the first
            // read observed null. Re-read under the cache lock and decode the
            // value we actually observe instead of returning null.
            val observed =
                synchronized(cacheLock) {
                    val latest = storage.get(KEY_TOKENS)
                    if (latest == null) {
                        cachedLoaded = true
                        cachedEncrypted = null
                        cachedCredentials = null
                        return null
                    }
                    if (cachedLoaded && cachedEncrypted == latest) return cachedCredentials
                    latest
                }
            return decodeCredentials(observed)
        }
        return decodeCredentials(encrypted)
    }

    private fun decodeCredentials(encrypted: String): StoredCredentials? {
        val loaded =
            try {
                decodeStored(encrypted)
            } catch (_: Exception) {
                // A rotated or invalidated Keystore key makes stored tokens unusable.
                clear()
                return null
            }
        synchronized(cacheLock) {
            val current = storage.get(KEY_TOKENS)
            if (current == encrypted) {
                cachedLoaded = true
                cachedEncrypted = encrypted
                cachedCredentials = loaded
                return loaded
            }
            if (current == null) {
                cachedLoaded = true
                cachedEncrypted = null
                cachedCredentials = null
                return null
            }
        }
        // Another save won while this decrypt was running; return its value.
        return load()
    }

    private fun decodeStored(encrypted: String): StoredCredentials {
        val json = JSONObject(decryptPlain(encrypted))
        return StoredCredentials(
            nodeId = json.getString("node_id"),
            clusterId = json.getString("cluster_id"),
            clientId = json.getString("client_id"),
            accessToken = json.getString("access_token"),
            refreshToken = json.getString("refresh_token"),
            expiresAtMillis = json.getLong("expires_at"),
            scope = json.optString("scope"),
        )
    }

    override fun save(credentials: StoredCredentials) {
        val encoded = encryptPlain(credentials.toJsonString())
        storage.put(KEY_TOKENS, encoded)
        synchronized(cacheLock) {
            cachedLoaded = true
            cachedEncrypted = encoded
            cachedCredentials = credentials
        }
    }

    override fun clear() {
        storage.remove(KEY_TOKENS)
        synchronized(cacheLock) {
            cachedLoaded = true
            cachedEncrypted = null
            cachedCredentials = null
        }
    }

    override fun loadPendingApproval(): PendingApproval? {
        val encrypted = storage.get(KEY_PENDING) ?: return null
        return try {
            val json = JSONObject(decryptPlain(encrypted))
            PendingApproval(
                connectionId = json.getString("connection_id"),
                requestSecret = json.getString("request_secret"),
                nodeId = json.getString("node_id"),
                clusterId = json.getString("cluster_id"),
                createdAtMillis = json.getLong("created_at"),
            )
        } catch (error: Exception) {
            clearPendingApproval()
            null
        }
    }

    override fun savePendingApproval(pending: PendingApproval) {
        val json =
            JSONObject()
                .put("connection_id", pending.connectionId)
                .put("request_secret", pending.requestSecret)
                .put("node_id", pending.nodeId)
                .put("cluster_id", pending.clusterId)
                .put("created_at", pending.createdAtMillis)
                .toString()
        storage.put(KEY_PENDING, encryptPlain(json))
    }

    override fun clearPendingApproval() {
        storage.remove(KEY_PENDING)
    }

    private fun StoredCredentials.toJsonString(): String =
        JSONObject()
            .put("node_id", nodeId)
            .put("cluster_id", clusterId)
            .put("client_id", clientId)
            .put("access_token", accessToken)
            .put("refresh_token", refreshToken)
            .put("expires_at", expiresAtMillis)
            .put("scope", scope)
            .toString()

    private companion object {
        const val KEY_TOKENS = "credentials"
        const val KEY_PENDING = "pending_approval"
    }
}

private object KeystoreTokenCipher {
    private const val KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "org.harmion.sdk.tokens"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val IV_BYTES = 12

    fun encrypt(plain: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.iv + cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
        return Base64.encodeToString(sealed, Base64.NO_WRAP)
    }

    fun decrypt(encoded: String): String {
        val sealed = Base64.decode(encoded, Base64.NO_WRAP)
        val iv = sealed.copyOfRange(0, IV_BYTES)
        val body = sealed.copyOfRange(IV_BYTES, sealed.size)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, iv))
        return String(cipher.doFinal(body), Charsets.UTF_8)
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (store.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }
}
