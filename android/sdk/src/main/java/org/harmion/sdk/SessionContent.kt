package org.harmion.sdk

import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONArray
import org.json.JSONObject

internal suspend fun HarmionSession.supportsSaveBatchFor(
    expected: AuthorizationIdentity,
): Boolean = authed(expected) { handle ->
    nativeReply(HarmionNative.callRaw(handle, "capabilities", "")) {
        it.getJSONObject("response").optBoolean("save_batch_v1")
    }
}

/** The first request supplies the batch ID. Persist the returned bytes for explicit replay. */
internal fun encodeBatchRequests(requests: List<String>): String =
    nativeReply(HarmionNative.encodeBatch(JSONArray(requests).toString())) { it.getString("hex") }

internal suspend fun HarmionSession.saveBatchRequest(
    encoded: String,
    count: Int,
    expected: AuthorizationIdentity,
): List<SaveResult> =
    authed(expected) { handle ->
        nativeReply(HarmionNative.callRaw(handle, "save-batch", encoded)) {
            val reply = it.getJSONObject("response")
            val items = reply.getJSONArray("results")
            if (!reply.optBoolean("saved") || items.length() != count) throw HarmionException("invalid_response", "invalid batch receipt")
            List(count) { index ->
                saveResultFrom(items.getJSONObject(index)).also { item ->
                    if (item.editToken.isEmpty()) throw HarmionException("invalid_response", "missing batch edit token")
                }
            }
        }
    }

internal suspend fun HarmionSession.saveContent(
    requestJson: String,
    expected: AuthorizationIdentity?,
): SaveResult =
    authed(expected) { handle ->
        val response =
            nativeReply(HarmionNative.save(handle, requestJson)) {
                it.getJSONObject("response")
            }
        saveResultFrom(response)
    }

internal suspend fun HarmionSession.createContentRequest(
    body: String,
    attributes: Map<String, Any?>,
    userAttributes: Map<String, String>,
    kinds: List<String>,
    contentId: String,
    requestId: String,
    namespace: String,
): SaveResult {
    val fields = mutableListOf(Requests.body(body))
    attributes.forEach { (key, value) -> fields += Requests.attribute(namespace, key, value) }
    userAttributes.forEach { (key, value) -> fields += Requests.attribute("user", key, value) }
    kinds.forEach { fields += Requests.kind(it) }
    return saveContent(Requests.create(contentId, fields, requestId), null)
}

internal suspend fun HarmionSession.editContentRequest(
    contentId: String,
    token: String,
    body: String?,
    attributes: Map<String, Any?>,
    kinds: List<String>,
    requestId: String,
    namespace: String,
): SaveResult {
    val fields = mutableListOf<JSONObject>()
    body?.let { fields += Requests.body(it) }
    attributes.forEach { (key, value) -> fields += Requests.attribute(namespace, key, value) }
    kinds.forEach { fields += Requests.kind(it) }
    require(fields.isNotEmpty()) { "edit needs at least one changed field" }
    return saveContent(Requests.edit(contentId, token, fields, requestId), null)
}

internal suspend fun HarmionSession.deleteContentRequest(
    contentId: String,
    token: String,
    requestId: String,
): SaveResult = saveContent(Requests.delete(contentId, token, requestId), null)

internal suspend fun HarmionSession.setKindRequest(
    contentId: String,
    token: String,
    kind: String,
    member: Boolean,
    requestId: String,
): SaveResult =
    saveContent(
        Requests.edit(
            contentId,
            token,
            listOf(Requests.kind(kind, member)),
            requestId,
        ),
        null,
    )

internal suspend fun HarmionSession.clearAttributeRequest(
    contentId: String,
    token: String,
    namespace: String,
    key: String,
    requestId: String,
): SaveResult =
    saveContent(
        Requests.edit(
            contentId,
            token,
            listOf(Requests.unsetAttribute(namespace, key)),
            requestId,
        ),
        null,
    )

internal suspend fun HarmionSession.saveOriginalsRequest(
    request: String,
    descriptors: List<String>,
    expected: AuthorizationIdentity,
): SaveResult =
    authed(expected) { handle -> nativeReply(HarmionNative.saveOriginals(handle, request, descriptors.joinToString(","))) { saveResultFrom(it.getJSONObject("response")) } }

internal suspend fun HarmionSession.prepareOriginalRequest(
    id: String,
    name: String,
    media: String,
    data: ByteArray,
    expected: AuthorizationIdentity,
): String =
    authed(expected) { handle -> nativeReply(HarmionNative.prepareOriginal(handle, id, name, media, data)) { it.getJSONObject("response").getString("descriptor") } }

internal suspend fun HarmionSession.readOriginalBytes(
    id: String,
    size: Int,
    expected: AuthorizationIdentity?,
): ByteArray {
    require(size in 0..10 * 1024 * 1024)
    return authed(expected) { handle ->
        val bytes = ByteArray(size)
        nativeReply(HarmionNative.readOriginal(handle, id, bytes)) { bytes }
    }
}

internal suspend fun HarmionSession.getContent(
    contentId: String,
    expected: AuthorizationIdentity?,
): JSONObject =
    authed(expected) { handle ->
        nativeReply(HarmionNative.get(handle, contentId)) { it.getJSONObject("response") }
    }
