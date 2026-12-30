package org.harmion.sdk

import java.security.SecureRandom
import org.json.JSONArray
import org.json.JSONObject

/** Grant filters requested by an app. */
sealed interface Filter {
    data object All : Filter

    data class Kinds(val kinds: List<String>) : Filter

    fun toJson(): JSONObject =
        when (this) {
            All -> JSONObject().put("type", "all")
            is Kinds -> JSONObject().put("type", "kinds").put("kinds", JSONArray(kinds))
        }
}

/** What the app asks the owner to approve. */
data class AuthorizationRequest(
    val read: Filter? = Filter.All,
    val write: Filter? = Filter.All,
    val providePatterns: List<String> = emptyList(),
    val callPatterns: List<String> = emptyList(),
    val providers: List<JSONObject> = emptyList(),
    val providerReplace: Boolean = false,
) {
    init {
        require(
            read != null ||
                write != null ||
                providePatterns.isNotEmpty() ||
                callPatterns.isNotEmpty(),
        ) {
            "request at least one grant"
        }
        Patterns.validatePatterns(providePatterns)
        Patterns.validatePatterns(callPatterns)
        require(providers.size <= MAX_OFFER_PROVIDERS) {
            "at most $MAX_OFFER_PROVIDERS provider manifests per offer"
        }
        val names = providers.map { it.optString("name") }
        require(names.size == names.toSet().size) { "duplicate provider manifest name" }
        providers.forEach { provider ->
            val name = provider.optString("name")
            require(Patterns.matches(providePatterns, name)) {
                "provider manifest $name must match provide_patterns"
            }
        }
    }

    internal fun toOfferJson(appName: String): JSONObject {
        val grants =
            JSONObject().apply {
                read?.let { put("read", it.toJson()) }
                write?.let { put("write", it.toJson()) }
                put("provide_patterns", JSONArray(providePatterns))
                put("call_patterns", JSONArray(callPatterns))
            }
        return JSONObject()
            .put("version", CONNECTION_VERSION)
            .put("name", appName)
            .put("grants", grants)
            .put("providers", JSONArray(providers))
            .put("provider_replace", providerReplace)
    }

    private companion object {
        const val CONNECTION_VERSION = 3
        const val MAX_OFFER_PROVIDERS = 16
    }
}

/** Helpers that build the JSON specs understood by the native bridge. */
object Requests {
    private val random = SecureRandom()

    fun randomIdHex(bytes: Int = 32): String =
        ByteArray(bytes).also(random::nextBytes).toHex()

    fun body(text: String): JSONObject = JSONObject().put("field", "body").put("text", text)

    /** A body field for the Search API's requested `fields` list. */
    fun searchBody(): JSONObject = JSONObject().put("type", "body")

    /** An attribute field for the Search API's requested `fields` list. */
    fun searchAttribute(namespace: String, key: String): JSONObject =
        JSONObject().put("type", "attribute").put("namespace", namespace).put("key", key)

    fun attribute(namespace: String, key: String, value: Any?): JSONObject =
        JSONObject()
            .put("field", "attribute")
            .put("namespace", namespace)
            .put("key", key)
            .put("value", value ?: JSONObject.NULL)

    fun unsetAttribute(namespace: String, key: String): JSONObject =
        JSONObject()
            .put("field", "attribute")
            .put("namespace", namespace)
            .put("key", key)
            .put("absent", true)

    fun kind(name: String, member: Boolean = true): JSONObject =
        JSONObject().put("field", "kind").put("name", name).put("member", member)

    fun create(
        contentId: String,
        fields: List<JSONObject>,
        requestId: String = randomIdHex(),
    ): String = saveJson(requestId, contentId, "create", null, fields)

    fun edit(
        contentId: String,
        token: String,
        fields: List<JSONObject>,
        requestId: String = randomIdHex(),
    ): String = saveJson(requestId, contentId, "edit", token, fields)

    fun delete(
        contentId: String,
        token: String,
        requestId: String = randomIdHex(),
    ): String = saveJson(requestId, contentId, "delete", token, emptyList())

    fun restore(
        contentId: String,
        token: String,
        fields: List<JSONObject>,
        requestId: String = randomIdHex(),
    ): String = saveJson(requestId, contentId, "restore", token, fields)

    private fun saveJson(
        requestId: String,
        contentId: String,
        type: String,
        token: String?,
        fields: List<JSONObject>,
    ): String =
        JSONObject()
            .put("request_id", requestId)
            .put("content_id", contentId)
            .put(
                "command",
                JSONObject().apply {
                    put("type", type)
                    token?.let { put("token", it) }
                    if (type != "delete") put("fields", JSONArray(fields))
                },
            )
            .toString()

    fun and(vararg conditions: JSONObject): JSONObject =
        JSONObject().put("type", "and").put("conditions", JSONArray(conditions.toList()))

    fun or(vararg conditions: JSONObject): JSONObject =
        JSONObject().put("type", "or").put("conditions", JSONArray(conditions.toList()))

    fun not(condition: JSONObject): JSONObject = JSONObject().put("type", "not").put("condition", condition)

    fun kindIs(kind: String): JSONObject = JSONObject().put("type", "kind").put("kind", kind)

    fun attributeExists(namespace: String, key: String): JSONObject =
        attribute(namespace, key, JSONObject().put("type", "exists"))

    fun attributeEquals(namespace: String, key: String, value: Any?): JSONObject =
        attribute(
            namespace,
            key,
            JSONObject().put("type", "eq").put("value", value ?: JSONObject.NULL),
        )

    fun attributeCompare(
        namespace: String,
        key: String,
        operator: String,
        value: Any,
    ): JSONObject =
        attribute(
            namespace,
            key,
            JSONObject().put("type", "compare").put("operator", operator).put("value", value),
        )

    fun lastEditedAfter(utcMicros: Long): JSONObject =
        JSONObject()
            .put("type", "last_edited_at")
            .put("operator", "greater")
            .put("utc_micros", utcMicros)

    private fun attribute(namespace: String, key: String, predicate: JSONObject): JSONObject =
        JSONObject()
            .put("type", "attribute")
            .put("namespace", namespace)
            .put("key", key)
            .put("predicate", predicate)
}
