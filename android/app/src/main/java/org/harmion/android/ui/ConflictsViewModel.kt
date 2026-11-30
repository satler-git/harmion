package org.harmion.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.harmion.android.core.NodeRuntimeController
import org.harmion.sdk.HarmionAdminClient
import org.harmion.sdk.HarmionException
import org.json.JSONArray
import org.json.JSONObject

internal sealed interface ConflictRoute {
    data object All : ConflictRoute

    data class Detail(val contentId: String) : ConflictRoute
}

internal data class ConflictListState(
    val items: List<ConflictSummary> = emptyList(),
    val loading: Boolean = false,
    val error: String? = null,
    val truncated: Boolean = false,
)

internal data class ConflictDetailState(
    val contentId: String,
    val loading: Boolean = true,
    val detail: ConflictDetail? = null,
    val error: String? = null,
    val busy: Boolean = false,
    val selected: Map<String, Int> = emptyMap(),
    val feedback: String? = null,
)

internal data class MergeState(
    val contentId: String,
    val token: String,
    val group: FieldGroup,
    val left: Int = 0,
    val right: Int = 1,
    val text: String = "",
    val editing: Boolean = false,
    val manual: Boolean = false,
    val loading: Boolean = false,
    val baseOptions: List<String> = emptyList(),
    val hasConflicts: Boolean = false,
    val error: String? = null,
    val feedback: String? = null,
)

internal data class DiffState(
    val group: FieldGroup,
    val left: Int = 0,
    val right: Int = 1,
)

/**
 * Holds the conflict resolution flow across configuration changes. Native
 * clients are opened per operation so nothing outlives the runtime.
 */
internal class ConflictsViewModel(
    private val controller: NodeRuntimeController,
) : ViewModel() {
    var route: ConflictRoute? by mutableStateOf(null)
        private set
    var list: ConflictListState by mutableStateOf(ConflictListState())
        private set
    var detail: ConflictDetailState? by mutableStateOf(null)
        private set
    var merge: MergeState? by mutableStateOf(null)
        private set
    var diff: DiffState? by mutableStateOf(null)
        private set

    private var listJob: Job? = null
    private var detailJob: Job? = null
    private var mergeJob: Job? = null

    fun open(contentId: String?) {
        if (contentId.isNullOrBlank()) openList() else openDetail(contentId)
    }

    fun openList() {
        route = ConflictRoute.All
        detail = null
        detailJob?.cancel()
        mergeJob?.cancel()
        merge = null
        diff = null
        refreshList()
    }

    fun openDetail(contentId: String) {
        route = ConflictRoute.Detail(contentId)
        mergeJob?.cancel()
        merge = null
        diff = null
        loadDetail(contentId)
    }

    fun back() {
        when {
            diff != null -> diff = null
            merge != null -> closeMerge()
            route is ConflictRoute.Detail -> openList()
            else -> close()
        }
    }

    fun close() {
        route = null
        detail = null
        merge = null
        diff = null
        listJob?.cancel()
        detailJob?.cancel()
        mergeJob?.cancel()
    }

    fun refreshList() {
        listJob?.cancel()
        listJob =
            viewModelScope.launch {
                list = list.copy(loading = true, error = null)
                val result =
                    runCatching {
                        withAdmin { admin -> loadAllConflicts(admin) }
                    }
                result
                    .onSuccess { (items, truncated) ->
                        list = ConflictListState(items = items, truncated = truncated)
                    }
                    .onFailure { error ->
                        list = list.copy(loading = false, error = error.conflictMessage())
                    }
            }
    }

    fun selectCandidate(fieldKey: String, index: Int) {
        val state = detail ?: return
        if (state.busy) return
        detail = state.copy(selected = state.selected + (fieldKey to index), error = null)
    }

    fun saveSelections() {
        val state = detail ?: return
        val parsed = state.detail ?: return
        if (state.busy || state.selected.isEmpty()) return
        detail = state.copy(busy = true, error = null, feedback = null)
        viewModelScope.launch {
            val result =
                runCatching {
                    withAdmin { admin ->
                        val selections = JSONArray()
                        for ((fieldKey, index) in state.selected) {
                            val group =
                                parsed.groups.firstOrNull { it.field.key == fieldKey }
                                    ?: continue
                            val candidate = group.candidates.getOrNull(index) ?: continue
                            val replaces = JSONArray()
                            group.candidates.flatMap { it.versions }.forEach(replaces::put)
                            selections.put(
                                JSONObject()
                                    .put("field", group.field.specJson())
                                    .put("version", candidate.versions.first())
                                    .put("replaces", replaces),
                            )
                        }
                        check(selections.length() > 0)
                        admin.select(parsed.contentId, parsed.token, selections)
                    }
                }
            result
                .onSuccess {
                    loadDetail(parsed.contentId, message = "解決しました", closeIfResolved = true)
                }
                .onFailure { error -> handleWriteFailure(error, parsed.contentId) }
        }
    }

    fun openMerge(manual: Boolean) {
        val parsed = detail?.detail ?: return
        if (parsed.deleted) return
        val group = parsed.bodyGroup ?: return
        if (group.candidates.size < 2) return
        val right = if (group.candidates.size > 1) 1 else 0
        merge =
            MergeState(
                contentId = parsed.contentId,
                token = parsed.token,
                group = group,
                left = 0,
                right = right,
                text = if (manual) parsed.current.body else "",
                editing = manual,
                manual = manual,
            )
        if (!manual) generateMerge()
    }

    fun closeMerge() {
        mergeJob?.cancel()
        merge = null
    }

    fun setMergeLeft(index: Int) {
        val state = merge ?: return
        mergeJob?.cancel()
        merge =
            state.copy(
                left = index,
                text = "",
                editing = false,
                hasConflicts = false,
                baseOptions = emptyList(),
                error = null,
                feedback = null,
            )
    }

    fun setMergeRight(index: Int) {
        val state = merge ?: return
        mergeJob?.cancel()
        merge =
            state.copy(
                right = index,
                text = "",
                editing = false,
                hasConflicts = false,
                baseOptions = emptyList(),
                error = null,
                feedback = null,
            )
    }

    fun generateMerge(base: String? = null) {
        val state = merge ?: return
        if (state.left == state.right) {
            merge = state.copy(error = "異なる2つの候補を選んでください。")
            return
        }
        val left = state.group.candidates.getOrNull(state.left) ?: return
        val right = state.group.candidates.getOrNull(state.right) ?: return
        merge = state.copy(loading = true, error = null, feedback = null)
        mergeJob?.cancel()
        mergeJob = viewModelScope.launch {
            val result =
                runCatching {
                    withAdmin { admin ->
                        admin.mergePlan(
                            state.contentId,
                            state.token,
                            left.versions.first(),
                            right.versions.first(),
                            base.orEmpty(),
                        )
                    }
                }
            val active = merge ?: return@launch
            if (active.contentId != state.contentId ||
                active.token != state.token ||
                active.left != state.left ||
                active.right != state.right
            ) {
                return@launch
            }
            result
                .onSuccess { plan ->
                    merge =
                        when (plan.optString("status")) {
                            "proposed" ->
                                active.copy(
                                    loading = false,
                                    text = plan.optString("text"),
                                    editing = true,
                                    manual = false,
                                    hasConflicts = plan.optBoolean("has_conflicts"),
                                    baseOptions = emptyList(),
                                )
                            "choose_base" ->
                                active.copy(
                                    loading = false,
                                    baseOptions = plan.optJSONArray("versions").toStringList(),
                                    text = "",
                                    editing = false,
                                    hasConflicts = false,
                                )
                            "no_base" ->
                                active.copy(
                                    loading = false,
                                    text = left.display,
                                    editing = true,
                                    manual = false,
                                    hasConflicts = false,
                                    feedback = "共通祖先がありません。手動で編集してください。",
                                )
                            else ->
                                active.copy(
                                    loading = false,
                                    error = "マージ案を作成できませんでした。",
                                )
                        }
                }
                .onFailure { error ->
                    merge = active.copy(loading = false, error = error.conflictMessage())
                }
        }
    }

    fun updateMergeText(text: String) {
        val state = merge ?: return
        merge = state.copy(text = text, error = null)
    }

    fun saveMerge() {
        val state = merge ?: return
        if (state.loading) return
        if (state.text.isBlank()) {
            merge = state.copy(error = "本文を入力してください。")
            return
        }
        if (containsConflictMarkers(state.text)) {
            merge = state.copy(error = "競合マーカーを解消してください。")
            return
        }
        val left = state.group.candidates.getOrNull(state.left) ?: return
        val right = state.group.candidates.getOrNull(state.right) ?: return
        val replaces =
            if (state.manual) {
                state.group.candidates.flatMap { it.versions }
            } else {
                (left.versions + right.versions).distinct()
            }
        merge = state.copy(loading = true, error = null)
        viewModelScope.launch {
            val result =
                runCatching {
                    withAdmin { admin ->
                        admin.resolve(
                            state.contentId,
                            state.token,
                            JSONArray().put(bodyChange(state.text, replaces)),
                        )
                    }
                }
            result
                .onSuccess {
                    merge = null
                    loadDetail(state.contentId, message = "解決しました", closeIfResolved = true)
                }
                .onFailure { error ->
                    merge = state.copy(loading = false, error = error.conflictMessage())
                }
        }
    }

    fun openDiff() {
        val parsed = detail?.detail ?: return
        val group = parsed.bodyGroup ?: return
        if (group.candidates.size < 2) return
        diff = DiffState(group, left = 0, right = 1)
    }

    fun closeDiff() {
        diff = null
    }

    fun setDiffLeft(index: Int) {
        diff = diff?.copy(left = index)
    }

    fun setDiffRight(index: Int) {
        diff = diff?.copy(right = index)
    }

    fun saveAttribute(group: FieldGroup, value: Any?, absent: Boolean) {
        if (detail?.busy == true) return
        val parsed = detail?.detail ?: return
        val change = group.field.specJson()
        if (absent) change.put("absent", true) else change.put("value", value)
        change.put("replaces", jsonVersions(group))
        writeChange(parsed, change)
    }

    fun saveKind(group: FieldGroup, member: Boolean) {
        if (detail?.busy == true) return
        val parsed = detail?.detail ?: return
        val change =
            JSONObject()
                .put("field", "kind")
                .put("name", (group.field as ConflictField.Kind).name)
                .put("member", member)
                .put("replaces", jsonVersions(group))
        writeChange(parsed, change)
    }

    fun keepContent() {
        if (detail?.busy == true) return
        val parsed = detail?.detail ?: return
        writeDeleteLike(parsed) { admin -> admin.keep(parsed.contentId, parsed.token) }
    }

    fun deleteContent() {
        if (detail?.busy == true) return
        val parsed = detail?.detail ?: return
        writeDeleteLike(parsed, closeList = true) { admin -> admin.delete(parsed.contentId, parsed.token) }
    }

    fun restoreContent() {
        if (detail?.busy == true) return
        val parsed = detail?.detail ?: return
        detail = detail?.copy(busy = true, error = null, feedback = null)
        viewModelScope.launch {
            val result =
                runCatching {
                    withAdmin { admin ->
                        val fields = JSONArray()
                        fields.put(JSONObject().put("field", "body").put("text", parsed.current.body))
                        parsed.current.attributes.forEach { (field, value) ->
                            fields.put(field.specJson().put("value", value))
                        }
                        parsed.current.kinds.forEach { kind ->
                            fields.put(
                                JSONObject()
                                    .put("field", "kind")
                                    .put("name", kind)
                                    .put("member", true),
                            )
                        }
                        admin.restore(parsed.contentId, parsed.token, fields)
                    }
                }
            result
                .onSuccess { openList() }
                .onFailure { error -> handleWriteFailure(error, parsed.contentId) }
        }
    }

    private fun writeChange(parsed: ConflictDetail, change: JSONObject) {
        detail = detail?.copy(busy = true, error = null, feedback = null)
        viewModelScope.launch {
            val result =
                runCatching {
                    withAdmin { admin ->
                        admin.resolve(parsed.contentId, parsed.token, JSONArray().put(change))
                    }
                }
            result
                .onSuccess {
                    loadDetail(parsed.contentId, message = "解決しました", closeIfResolved = true)
                }
                .onFailure { error -> handleWriteFailure(error, parsed.contentId) }
        }
    }

    private fun writeDeleteLike(
        parsed: ConflictDetail,
        closeList: Boolean = false,
        operation: (HarmionAdminClient) -> JSONObject,
    ) {
        detail = detail?.copy(busy = true, error = null, feedback = null)
        viewModelScope.launch {
            val result = runCatching { withAdmin(operation) }
            result
                .onSuccess {
                    if (closeList) openList() else loadDetail(parsed.contentId, closeIfResolved = true)
                }
                .onFailure { error -> handleWriteFailure(error, parsed.contentId) }
        }
    }

    private fun loadDetail(
        contentId: String,
        message: String? = null,
        closeIfResolved: Boolean = false,
    ) {
        detailJob?.cancel()
        val previous = detail?.takeIf { it.contentId == contentId }
        detail =
            (previous ?: ConflictDetailState(contentId))
                .copy(
                    contentId = contentId,
                    loading = true,
                    error = null,
                    busy = false,
                    selected = emptyMap(),
                    feedback = message,
                )
        detailJob =
            viewModelScope.launch {
                val result = runCatching { withAdmin { admin -> admin.inspect(contentId) } }
                result
                    .onSuccess { json ->
                        val parsed = runCatching { ConflictDetail.parse(json) }
                        parsed
                            .onSuccess { value ->
                                detail =
                                    ConflictDetailState(
                                        contentId = contentId,
                                        loading = false,
                                        detail = value,
                                        feedback = message,
                                    )
                                if (closeIfResolved && !value.hasOpenConflicts) openList()
                            }
                            .onFailure { error ->
                                detail =
                                    detail?.copy(loading = false, error = error.conflictMessage())
                            }
                    }
                    .onFailure { error ->
                        detail =
                            detail?.copy(loading = false, error = error.conflictMessage())
                    }
            }
    }

    private fun handleWriteFailure(error: Throwable, contentId: String) {
        val code = (error as? HarmionException)?.code
        val stale = code in setOf("http_410", "token_expired", "expired")
        val message = error.conflictMessage()
        detail = detail?.copy(busy = false, selected = emptyMap(), error = message)
        if (stale) loadDetail(contentId, message = message)
    }

    private fun loadAllConflicts(admin: HarmionAdminClient): Pair<List<ConflictSummary>, Boolean> {
        val items = mutableListOf<ConflictSummary>()
        val seenCursors = mutableSetOf<String>()
        var page = admin.query(CONFLICTED, PAGE)
        var pages = 1
        items += page.items()
        var cursor = page.nextCursor()
        while (cursor != null && pages < MAX_PAGES && seenCursors.add(cursor)) {
            page = admin.queryNext(cursor, PAGE)
            items += page.items()
            cursor = page.nextCursor()
            pages++
        }
        return items.distinctBy { it.contentId } to (cursor != null)
    }

    private suspend fun <T> withAdmin(block: (HarmionAdminClient) -> T): T =
        withContext(Dispatchers.IO) {
            val admin = controller.adminClient()
            try {
                block(admin)
            } finally {
                admin.close()
            }
        }

    companion object {
        private const val CONFLICTED = """{"type":"conflicted"}"""
        private const val PAGE = 32
        private const val MAX_PAGES = 16

        fun factory(controller: NodeRuntimeController): ViewModelProvider.Factory =
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : ViewModel> create(modelClass: Class<T>): T =
                    ConflictsViewModel(controller) as T
            }
    }
}

private fun JSONObject.items(): List<ConflictSummary> {
    val array = optJSONArray("items") ?: JSONArray()
    return buildList {
        for (index in 0 until array.length()) {
            ConflictSummary.parse(array.optJSONObject(index) ?: continue)?.let(::add)
        }
    }
}

private fun JSONObject.nextCursor(): String? =
    (opt("next") as? String)?.takeIf { it.isNotBlank() }

private fun JSONArray?.toStringList(): List<String> {
    if (this == null) return emptyList()
    return buildList {
        for (index in 0 until length()) {
            optString(index).takeIf { it.isNotBlank() }?.let(::add)
        }
    }
}

private fun jsonVersions(group: FieldGroup): JSONArray {
    val versions = JSONArray()
    group.candidates.flatMap { it.versions }.forEach(versions::put)
    return versions
}

private fun bodyChange(text: String, versions: List<String>): JSONObject {
    val replaces = JSONArray()
    versions.forEach(replaces::put)
    return JSONObject().put("field", "body").put("text", text).put("replaces", replaces)
}
