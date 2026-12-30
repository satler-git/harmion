package org.harmion.sdk.core

import org.harmion.sdk.HarmionException
import org.json.JSONObject

/**
 * JNI bridge to `libharmion_sdk_native.so`.
 *
 * Every call is JSON in/out. The Kotlin side builds requests with
 * [org.harmion.sdk.Requests] and never hand-encodes HRQ/HQU bodies: the native
 * client shares the core's canonical encoders.
 */
internal object HarmionNative {
    init {
        System.loadLibrary("harmion_sdk_native")
    }

    external fun connect(connection: String, credential: String): String

    external fun connectWithClient(connection: String, credential: String, clientId: String): String

    external fun anonymous(connection: String): String

    external fun close(handle: Long): String

    external fun callRaw(handle: Long, operation: String, bodyHex: String): String

    external fun encodeBatch(requests: String): String

    external fun encodeSaveRequest(request: String): String

    external fun encodeQueryRequest(condition: String, limit: Int): String

    external fun encodeQueryNextRequest(cursor: String, limit: Int): String

    external fun save(handle: Long, request: String): String

    external fun get(handle: Long, content: String): String
    external fun saveOriginals(handle: Long, request: String, descriptors: String): String
    external fun prepareOriginal(handle: Long, id: String, name: String, media: String, data: ByteArray): String
    external fun readOriginal(handle: Long, id: String, output: ByteArray): String

    external fun query(handle: Long, condition: String, limit: Int): String

    external fun queryNext(handle: Long, cursor: String, limit: Int): String

    external fun search(
        handle: Long,
        text: String,
        fields: String,
        condition: String,
        limit: Int,
    ): String

    external fun searchNext(handle: Long, cursor: String, limit: Int): String

    external fun subscribe(handle: Long, condition: String): String

    external fun subscriptionNext(handle: Long, subscription: Long): String

    external fun unsubscribe(handle: Long, subscription: Long): String

    external fun cacheOpen(directory: String, principal: String, condition: String): String

    external fun cacheSubscribe(handle: Long, cache: Long): String

    external fun cacheNext(handle: Long, cache: Long): String

    external fun cacheClose(handle: Long, cache: Long): String

    external fun connectStart(handle: Long, offer: String): String

    external fun connectStatus(handle: Long, request: String): String

    external fun connectComplete(handle: Long, request: String): String




    external fun tokenExchange(
        connection: String,
        clientId: String,
        code: String,
    ): String

    external fun tokenRefresh(
        connection: String,
        clientId: String,
        refreshToken: String,
    ): String

    external fun randomHex(count: Int): String


    external fun conflicts(handle: Long, content: String): String

    external fun inspect(handle: Long, content: String): String

    external fun mergeInput(
        handle: Long,
        content: String,
        token: String,
        left: String,
        right: String,
        base: String,
    ): String

    external fun mergePlan(
        handle: Long,
        content: String,
        token: String,
        left: String,
        right: String,
        base: String,
    ): String


}

internal inline fun <T> nativeReply(raw: String, parse: (JSONObject) -> T): T {
    val json =
        try {
            JSONObject(raw)
        } catch (error: Exception) {
            throw HarmionException("bridge", "malformed native reply: ${error.message}", error)
        }
    if (!json.optBoolean("ok")) {
        val error = json.optJSONObject("error")
        throw HarmionException(
            error?.optString("code").orEmpty().ifEmpty { "unknown" },
            error?.optString("message").orEmpty(),
            apiCode = error?.stringOrNull("api_code"),
            httpStatus = error?.intOrNull("http_status"),
        )
    }
    return parse(json)
}

private fun JSONObject.stringOrNull(name: String): String? =
    if (has(name) && !isNull(name)) optString(name).takeIf { it.isNotEmpty() } else null

private fun JSONObject.intOrNull(name: String): Int? =
    if (has(name) && !isNull(name)) optInt(name) else null

internal fun bridgeErrorCode(error: HarmionException): String = error.code
