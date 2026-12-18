package org.harmion.sdk

import android.content.Context
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONObject

/** Entry point. */
object Harmion {
    /** Binds to the node app and returns a session bound to it. */
    suspend fun connect(context: Context): HarmionSession {
        val node = NodeClient.bind(context)
        return HarmionSession(context.applicationContext, node, TokenStore(context.applicationContext))
    }

    /**
     * Restores the last complete snapshot for the stored authorization without
     * contacting the node. Returns null when no snapshot was ever stored for
     * that principal and condition; an empty result is a real saved snapshot.
     * Reads the cache file, so call this off the main thread.
     */
    fun loadSaved(context: Context, condition: JSONObject): SavedSubscription? {
        val application = context.applicationContext
        val stored = TokenStore(application).load() ?: return null
        val identity = stored.authorizationIdentity()
        var handle = 0L
        return try {
            val reply =
                nativeReply(
                    HarmionNative.cacheOpen(
                        application.noBackupFilesDir.absolutePath,
                        identity.scopeJson(),
                        condition.toString(),
                    ),
                ) { it }
            handle = reply.optLong("cache", 0L)
            if (reply.optString("state") == "unavailable") {
                null
            } else {
                SavedSubscription(
                    identity = identity,
                    items = jsonContents(reply.optJSONObject("items")),
                    savedAtMicros =
                        if (reply.has("saved_at_micros") && !reply.isNull("saved_at_micros")) {
                            reply.getLong("saved_at_micros")
                        } else {
                            0L
                        },
                )
            }
        } catch (_: HarmionException) {
            null
        } finally {
            if (handle != 0L) {
                runCatching { nativeReply(HarmionNative.cacheClose(0L, handle)) { it } }
            }
        }
    }
}
