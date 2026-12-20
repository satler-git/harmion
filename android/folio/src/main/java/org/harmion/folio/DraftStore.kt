package org.harmion.folio

import android.content.Context
import android.util.Log
import org.harmion.sdk.Requests
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption

data class PendingDocumentBatch(
    val encoded: String,
    val target: String,
    val principal: String,
    /** Host body the batch would store; used to verify a committed batch. */
    val hostBody: String = "",
    /** Embedded page body the batch was prepared against. */
    val targetBase: String = "",
    /** JSON field objects for the embedded page update. */
    val childFields: List<String> = emptyList(),
    /** Whether the frozen [encoded] request was already attempted. */
    val attempted: Boolean = false,
) {
    override fun toString() = "PendingDocumentBatch(redacted)"
}

/** One unpublished edit, kept on disk so a process death cannot lose it. */
data class Draft(
    val pageId: String,
    val body: String,
    val token: String,
    val base: String = "",
    /// Kept across retries so the node can return the first receipt instead of
    /// appending a second update from the same basis.
    val requestId: String = Requests.randomIdHex(),
    /** Larger wins; an older write that lands late must not replace a newer body. */
    val seq: Long = 0L,
    val images: List<StagedImage> = emptyList(),
    val batch: PendingDocumentBatch? = null,
)

/**
 * The last edit per page that the node has not acknowledged. One file per page:
 * editing another page must not overwrite a draft that is still unresolved.
 *
 * Writes are serialized and go through a temporary file. A draft with a lower
 * [Draft.seq] than the file already on disk is ignored, so a slow write cannot
 * resurrect an older body.
 */
class DraftStore internal constructor(
    private val directory: File,
    private val legacy: File?,
) {
    /**
     * Set once [loadAll] has read the directory. Until then [save] must not
     * replace a draft that is already on disk: after a failed read the in-memory
     * map is empty, and an empty basis would otherwise overwrite the real draft.
     */
    private var loaded = false

    constructor(context: Context) : this(
        directory = File(context.filesDir, "drafts"),
        legacy = File(context.filesDir, "draft.json"),
    )

    /** Every usable draft, keyed by page ID. Unreadable files are skipped. */
    @Synchronized
    fun loadAll(): Map<String, Draft> {
        val drafts = LinkedHashMap<String, Draft>()
        directory.listFiles()?.forEach { file ->
            if (!file.isFile || !file.name.endsWith(".json")) return@forEach
            val draft = draftOf(file) ?: return@forEach
            val current = drafts[draft.pageId]
            if (current == null || draft.seq >= current.seq) drafts[draft.pageId] = draft
        }
        // The pre-per-page store kept one file. Read it once so an upgrade does
        // not drop the draft a user already had.
        val old = legacy?.takeIf { it.isFile }?.let { file -> draftOf(file) }
        if (old != null) {
            val current = drafts[old.pageId]
            if (current == null || old.seq > current.seq) drafts[old.pageId] = old
        }
        loaded = true
        return drafts
    }

    @Synchronized
    fun save(draft: Draft): Boolean {
        var temp: File? = null
        try {
            directory.mkdirs()
            val target = fileFor(draft.pageId)
            // A draft we have not read may hold the user's only copy; never
            // replace it with the body this process happens to have. The caller
            // surfaces the refused save, so this stays silent.
            if (!loaded && (target.isFile || legacy?.isFile == true)) return false
            if (draftOf(target)?.let { it.seq > draft.seq } == true) return false
            val file = File(directory, "${target.name}.${System.nanoTime()}.tmp")
            temp = file
            val bytes = draftJson(draft).toByteArray(Charsets.UTF_8)
            FileOutputStream(file).use { out ->
                out.write(bytes)
                out.fd.sync()
            }
            moveReplacing(file, target)
            // Only retire the legacy slot when it belongs to the page just saved;
            // another page's draft may still be living there.
            if (legacy != null && draftOf(legacy)?.pageId == draft.pageId) legacy.delete()
            return true
        } catch (failure: Exception) {
            temp?.delete()
            Log.w("Folio", "cannot save draft for ${draft.pageId}", failure)
            return false
        }
    }

    /**
     * Clears the draft for [pageId] up to [seq]. A draft written after the save
     * that clears this one (a keystroke that landed while the response arrived)
     * must survive.
     */
    @Synchronized
    fun clear(pageId: String, seq: Long = Long.MAX_VALUE) {
        try {
            directory.listFiles()?.forEach { file ->
                val draft = draftOf(file)
                if (draft != null && draft.pageId == pageId && draft.seq <= seq) file.delete()
            }
            val old = legacy?.let { file -> draftOf(file) }
            if (old != null && old.pageId == pageId && old.seq <= seq) legacy?.delete()
        } catch (failure: Exception) {
            Log.w("Folio", "cannot clear draft for $pageId", failure)
        }
    }

    private fun fileFor(pageId: String): File {
        // Content IDs are hex. Encode anything else so a title-like ID can never
        // escape the directory or collide through path separators.
        val safe =
            if (pageId.all { it.isLetterOrDigit() || it == '-' || it == '_' }) {
                pageId
            } else {
                pageId.toByteArray(Charsets.UTF_8).joinToString("") { "%02x".format(it) }
            }
        return File(directory, "$safe.json")
    }

    private fun draftJson(draft: Draft): String =
        JSONObject()
            .put("pageId", draft.pageId)
            .put("body", draft.body)
            .put("token", draft.token)
            .put("base", draft.base)
            .put("requestId", draft.requestId)
            .put("seq", draft.seq)
            .apply {
                draft.batch?.let {
                    put(
                        "batch",
                        JSONObject()
                            .put("encoded", it.encoded)
                            .put("target", it.target)
                            .put("principal", it.principal)
                            .put("hostBody", it.hostBody)
                            .put("targetBase", it.targetBase)
                            .put("childFields", JSONArray(it.childFields))
                            .put("attempted", it.attempted),
                    )
                }
            }
            .put("images", JSONArray().apply {
                draft.images.forEach { put(JSONObject().put("scope", it.scope).put("page", it.page).put("id", it.id)) }
            })
            .toString()

    private fun draftOf(file: File): Draft? =
        runCatching {
            if (!file.isFile) return@runCatching null
            val json = JSONObject(file.readText())
            Draft(
                pageId = json.getString("pageId"),
                body = json.getString("body"),
                token = json.getString("token"),
                base = json.optString("base", json.optString("body", "")),
                requestId = json.optString("requestId").ifEmpty { Requests.randomIdHex() },
                seq = json.optLong("seq", 0L),
                batch = json.optJSONObject("batch")?.let {
                    PendingDocumentBatch(
                        encoded = it.getString("encoded"),
                        target = it.getString("target"),
                        principal = it.getString("principal"),
                        hostBody = it.optString("hostBody"),
                        targetBase = it.optString("targetBase"),
                        childFields =
                            it.optJSONArray("childFields")?.let { fields ->
                                List(fields.length()) { index -> fields.getString(index) }
                            }.orEmpty(),
                        attempted = it.optBoolean("attempted", false),
                    )
                },
                images = json.optJSONArray("images")?.let { refs ->
                    List(refs.length()) { index ->
                        val ref = refs.getJSONObject(index)
                        StagedImage(ref.getString("scope"), ref.getString("page"), ref.getString("id"))
                    }
                }.orEmpty(),
            )
        }.getOrNull()

    private fun moveReplacing(source: File, target: File) {
        try {
            Files.move(
                source.toPath(),
                target.toPath(),
                StandardCopyOption.ATOMIC_MOVE,
                StandardCopyOption.REPLACE_EXISTING,
            )
        } catch (_: Exception) {
            Files.move(source.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }
}
